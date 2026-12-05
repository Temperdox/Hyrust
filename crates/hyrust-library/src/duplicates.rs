//! The duplicate filter: pairs the perceptual hashes suggest, waiting for
//! a decision, and what the decisions make: duplicate groups with a king,
//! alternates groups, and pairs marked not related. Hydrus's model, with
//! file pairs where Hydrus relates its media ids.

use std::collections::HashSet;
use std::time::Instant;

use hyrust_api_types::{
    BatchDecision, BatchPass, BatchPolicy, BatchResult, Change, ChangedField, DuplicateDecision,
    DuplicateDecisionBody, DuplicatePairsResponse, DuplicateSearchResponse, DuplicateStats,
    FileRelationships, MergeTags, PotentialPairInfo, TagOrigins, VerdictWeights,
};
use hyrust_core::FileId;
use roaring::RoaringBitmap;

use crate::ops::TagEdit;
use crate::{Library, LibraryError, Result};

impl Library {
    /// Compare every perceptual hash with every other and record the pairs
    /// within `max_distance` that are not already decided.
    pub fn find_potential_pairs(&self, max_distance: u32) -> Result<DuplicateSearchResponse> {
        let started = Instant::now();
        let candidates = {
            let read = self.store.read()?;
            let current = self.current_files(&read)?;
            let all = read.all_phashes()?;
            let packed: Vec<(u64, u32)> = all
                .iter()
                .filter(|(id, _)| current.contains(id.raw()))
                .map(|(id, p)| (p.as_u64(), id.raw()))
                .collect();
            let mut pairs: Vec<(u32, u32, u32)> = Vec::new();
            for i in 0..packed.len() {
                let (a, ida) = packed[i];
                for &(b, idb) in &packed[i + 1..] {
                    if ida == idb {
                        continue;
                    }
                    let d = (a ^ b).count_ones();
                    if d <= max_distance {
                        pairs.push((ida.min(idb), ida.max(idb), d));
                    }
                }
            }
            pairs.sort_unstable();
            pairs.dedup_by(|x, y| x.0 == y.0 && x.1 == y.1);
            let mut out = Vec::with_capacity(pairs.len());
            for (a, b, d) in pairs {
                if !self.pair_is_decided(&read, a, b)? {
                    out.push((a, b, d));
                }
            }
            out
        };
        let mut w = self.store.write()?;
        let added = w.add_potential_pairs(&candidates)?;
        w.commit()?;
        if added > 0 {
            self.emit(Change::DuplicatesChanged);
        }
        Ok(DuplicateSearchResponse {
            candidates: candidates.len() as u64,
            added,
            elapsed_us: started.elapsed().as_micros() as u64,
        })
    }

    /// Already in one duplicate group, one alternates group, or marked not related.
    fn pair_is_decided(&self, read: &hyrust_store::ReadTxn, a: u32, b: u32) -> Result<bool> {
        let (fa, fb) = (FileId::new(a), FileId::new(b));
        if let (Some(ga), Some(gb)) = (read.duplicate_group_of(fa)?, read.duplicate_group_of(fb)?)
            && ga.id == gb.id
        {
            return Ok(true);
        }
        if read.alternates_of(fa)?.contains(&b) {
            return Ok(true);
        }
        Ok(read.is_false_positive(a, b)?)
    }

    /// Pending pairs nearest first, skipping any a decision has since
    /// settled and any the caller may not see.
    pub fn potential_pairs(
        &self,
        offset: usize,
        limit: usize,
        hidden: Option<&RoaringBitmap>,
    ) -> Result<DuplicatePairsResponse> {
        let live = self.live_pairs(hidden)?;
        let total = live.len() as u64;
        let mut out = Vec::new();
        for (a, b, d) in live.into_iter().skip(offset).take(limit.clamp(1, 200)) {
            if let Some(p) = self.pair_info(a, b, d)? {
                out.push(p);
            }
        }
        Ok(DuplicatePairsResponse {
            total,
            offset,
            pairs: out,
        })
    }

    /// Files in a local file domain other than the trash: the ones that are
    /// here to compare. Hydrus keeps hashes (and perceptual hashes) for files
    /// it has deleted, and those must not come up as pairs.
    fn current_files(&self, read: &hyrust_store::ReadTxn) -> Result<RoaringBitmap> {
        let mut current = RoaringBitmap::new();
        for s in read.services()? {
            if s.kind == hyrust_core::ServiceKind::LocalFiles {
                current |= read.domain_bitmap(s.id)?;
            }
        }
        Ok(current)
    }

    /// The pairs still waiting on a decision, closest first: both files
    /// present, neither hidden from the caller, not already in one group.
    fn live_pairs(&self, hidden: Option<&RoaringBitmap>) -> Result<Vec<(u32, u32, u32)>> {
        let read = self.store.read()?;
        let current = self.current_files(&read)?;
        let mut pairs = read.potential_pairs()?;
        pairs.sort_by_key(|p| (p.2, p.0, p.1));
        let mut live: Vec<(u32, u32, u32)> = Vec::new();
        for (a, b, d) in pairs {
            if hidden.is_some_and(|h| h.contains(a) || h.contains(b)) {
                continue;
            }
            if !current.contains(a) || !current.contains(b) {
                continue;
            }
            if self.pair_is_decided(&read, a, b)? {
                continue;
            }
            live.push((a, b, d));
        }
        Ok(live)
    }

    fn pair_info(&self, a: u32, b: u32, d: u32) -> Result<Option<PotentialPairInfo>> {
        let s = self.summaries(&[a, b])?;
        let (Some(sa), Some(sb)) = (
            s.iter().find(|x| x.id == a).cloned(),
            s.iter().find(|x| x.id == b).cloned(),
        ) else {
            return Ok(None);
        };
        let (oa, ob) = (
            self.tag_origins(FileId::new(a))?,
            self.tag_origins(FileId::new(b))?,
        );
        Ok(Some(PotentialPairInfo {
            a_tags: oa.manual + oa.organic + oa.ai,
            b_tags: ob.manual + ob.organic + ob.ai,
            a_origins: oa,
            b_origins: ob,
            a: sa,
            b: sb,
            distance: d,
        }))
    }

    /// Tags by origin: AI ones are whatever an agent applied (any service),
    /// organic ones the rest on the downloader tags service, manual the rest.
    pub fn tag_origins(&self, file: FileId) -> Result<TagOrigins> {
        let read = self.store.read()?;
        let mut o = TagOrigins::default();
        for s in read.services()? {
            if !s.kind.is_tag_domain() {
                continue;
            }
            let total = read.file_tags(s.id, file)?.len() as u64;
            let ai = read
                .mapping_actors(s.id, file)?
                .iter()
                .filter(|(_, who)| who.starts_with("ai"))
                .count() as u64;
            o.ai += ai;
            if s.name
                .eq_ignore_ascii_case(hyrust_store::defaults::DOWNLOADER_TAGS)
            {
                o.organic += total.saturating_sub(ai);
            } else {
                o.manual += total.saturating_sub(ai);
            }
        }
        Ok(o)
    }

    /// Settle a pair. `same` merges duplicate groups under the king and,
    /// when asked, copies the other copy's tags and urls onto it and sends
    /// the other copy to the trash.
    pub fn decide_pair(&self, body: &DuplicateDecisionBody) -> Result<()> {
        if body.a == body.b {
            return Err(LibraryError::Invalid(
                "a pair needs two different files".into(),
            ));
        }
        let (a, b) = (FileId::new(body.a), FileId::new(body.b));
        {
            let read = self.store.read()?;
            if read.file(a)?.is_none() || read.file(b)?.is_none() {
                return Err(LibraryError::Invalid("no such file".into()));
            }
        }
        match body.decision {
            DuplicateDecision::Same => {
                let king = body.king.map(FileId::new).unwrap_or(a);
                if king != a && king != b {
                    return Err(LibraryError::Invalid(
                        "the king must be one of the pair".into(),
                    ));
                }
                let other = if king == a { b } else { a };
                let tags = body.merge_tags.unwrap_or(if body.merge_content {
                    MergeTags::All
                } else {
                    MergeTags::None
                });
                let urls = body.merge_urls.unwrap_or(body.merge_content);
                self.copy_content(other, king, tags, urls)?;
                let mut w = self.store.write()?;
                w.merge_duplicate_groups(king, &[a, b])?;
                w.remove_potential_pair(body.a, body.b)?;
                w.commit()?;
                if body.delete_other {
                    self.trash(&[other], Some("duplicate of a better copy"))?;
                }
            }
            DuplicateDecision::Alternates => {
                let mut w = self.store.write()?;
                w.merge_alternates(&[a, b])?;
                w.remove_potential_pair(body.a, body.b)?;
                w.commit()?;
            }
            DuplicateDecision::FalsePositive => {
                let mut w = self.store.write()?;
                w.set_false_positive(body.a, body.b)?;
                w.remove_potential_pair(body.a, body.b)?;
                w.commit()?;
            }
        }
        self.emit(Change::DuplicatesChanged);
        self.emit_files_changed(&[a, b], ChangedField::Domain);
        Ok(())
    }

    /// Tags (per local tag service, optionally leaving out an AI's) and
    /// urls from one file onto another.
    fn copy_content(&self, from: FileId, to: FileId, tags: MergeTags, urls: bool) -> Result<()> {
        let (tag_edits, url_list) = {
            let read = self.store.read()?;
            let mut edits = Vec::new();
            if tags != MergeTags::None {
                for s in read.services()? {
                    if s.kind == hyrust_core::ServiceKind::LocalTags {
                        let ai: Vec<hyrust_core::TagId> = if tags == MergeTags::NonAi {
                            read.mapping_actors(s.id, from)?
                                .into_iter()
                                .filter(|(_, who)| who.starts_with("ai"))
                                .map(|(t, _)| t)
                                .collect()
                        } else {
                            Vec::new()
                        };
                        let mut add = Vec::new();
                        for id in read.file_tags(s.id, from)? {
                            if ai.contains(&id) {
                                continue;
                            }
                            if let Some(t) = read.tag(id)? {
                                add.push(t);
                            }
                        }
                        if !add.is_empty() {
                            edits.push((s.id, add));
                        }
                    }
                }
            }
            (
                edits,
                if urls {
                    read.file_urls(from)?
                } else {
                    Vec::new()
                },
            )
        };
        for (service, add) in tag_edits {
            self.edit_tags(
                to,
                service,
                &TagEdit {
                    add,
                    remove: Vec::new(),
                },
            )?;
        }
        if !url_list.is_empty() {
            self.add_file_urls(to, &url_list)?;
        }
        Ok(())
    }

    /// Settle pending pairs by the weights alone, one pass per distance
    /// from the closest asked for to the farthest: a pass re-reads the
    /// waiting list, so pairs the exact pass folded into one group do not
    /// come up again at distance one. Hidden files are left out.
    pub fn batch_decide(
        &self,
        policy: &BatchPolicy,
        hidden: Option<&RoaringBitmap>,
    ) -> Result<BatchResult> {
        let started = Instant::now();
        let (lo, hi) = (
            policy.min_distance.min(policy.max_distance),
            policy.max_distance.max(policy.min_distance),
        );
        let mut r = BatchResult {
            dry_run: policy.dry_run,
            ..Default::default()
        };
        // Outside the range: counted once, from the first look.
        r.skipped_far = self
            .live_pairs(hidden)?
            .iter()
            .filter(|(_, _, d)| *d < lo || *d > hi)
            .count() as u64;
        r.considered = r.skipped_far;
        // A dry run decides nothing, so a pair must not be counted twice
        // across passes; for real, a decided pair leaves the waiting list.
        let mut seen: HashSet<(u32, u32)> = HashSet::new();
        'passes: for distance in lo..=hi {
            let mut pass = BatchPass {
                distance,
                ..Default::default()
            };
            for (a, b, d) in self.live_pairs(hidden)? {
                if d != distance || !seen.insert((a, b)) {
                    continue;
                }
                if r.decided as usize >= policy.limit {
                    r.passes.push(pass);
                    break 'passes;
                }
                pass.considered += 1;
                r.considered += 1;
                let Some(p) = self.pair_info(a, b, d)? else {
                    continue;
                };
                let Some((keep, other, confidence, reasons)) = verdict(&p, &policy.weights) else {
                    pass.skipped_even += 1;
                    r.skipped_even += 1;
                    continue;
                };
                if confidence < policy.min_confidence {
                    pass.skipped_unsure += 1;
                    r.skipped_unsure += 1;
                    continue;
                }
                if r.sample.len() < 50 {
                    r.sample.push(BatchDecision {
                        keep,
                        other,
                        distance: p.distance,
                        confidence,
                        reasons: reasons.clone(),
                    });
                }
                if !policy.dry_run {
                    self.decide_pair(&DuplicateDecisionBody {
                        a: p.a.id,
                        b: p.b.id,
                        decision: DuplicateDecision::Same,
                        king: Some(keep),
                        merge_content: policy.merge_tags != MergeTags::None || policy.merge_urls,
                        merge_tags: Some(policy.merge_tags),
                        merge_urls: Some(policy.merge_urls),
                        delete_other: policy.delete_other,
                    })?;
                }
                pass.decided += 1;
                r.decided += 1;
            }
            r.passes.push(pass);
        }
        r.elapsed_us = started.elapsed().as_micros() as u64;
        Ok(r)
    }

    /// Add a pair by hand (the compatible API's "set as potential").
    pub fn add_potential_pair(&self, a: u32, b: u32) -> Result<bool> {
        let mut w = self.store.write()?;
        let n = w.add_potential_pairs(&[(a, b, 0)])?;
        w.commit()?;
        if n > 0 {
            self.emit(Change::DuplicatesChanged);
        }
        Ok(n > 0)
    }

    /// Make a file the king of its duplicate group.
    pub fn set_king(&self, file: FileId) -> Result<bool> {
        let members = match self.store.read()?.duplicate_group_of(file)? {
            Some(g) => g.members,
            None => return Ok(false),
        };
        let mut w = self.store.write()?;
        w.merge_duplicate_groups(file, &members)?;
        w.commit()?;
        self.emit(Change::DuplicatesChanged);
        Ok(true)
    }

    pub fn duplicate_stats(&self) -> Result<DuplicateStats> {
        let pending_pairs = self.live_pairs(None)?.len() as u64;
        let read = self.store.read()?;
        Ok(DuplicateStats {
            pending_pairs,
            duplicate_groups: read.duplicate_group_count()?,
            alternate_groups: read.alternate_group_count()?,
            false_positives: read.false_positive_count()?,
            files_with_phash: read.phash_count()?,
        })
    }

    pub fn relationships(&self, file: FileId) -> Result<FileRelationships> {
        let read = self.store.read()?;
        let (king, duplicates) = match read.duplicate_group_of(file)? {
            Some(g) => (
                g.king.raw(),
                g.members
                    .iter()
                    .map(|m| m.raw())
                    .filter(|m| *m != file.raw())
                    .collect(),
            ),
            None => (file.raw(), Vec::new()),
        };
        let f = file.raw();
        let potentials: Vec<u32> = read
            .potential_pairs()?
            .into_iter()
            .filter_map(|(a, b, _)| {
                if a == f {
                    Some(b)
                } else if b == f {
                    Some(a)
                } else {
                    None
                }
            })
            .collect::<HashSet<u32>>()
            .into_iter()
            .collect();
        Ok(FileRelationships {
            id: f,
            king,
            duplicates,
            alternates: read.alternates_of(file)?,
            false_positives: read.false_positives_of(file)?,
            potentials,
        })
    }
}

/// A copy must have this much more to win on pixels or bytes.
pub const RESOLUTION_MARGIN_PCT: u64 = 1;
pub const SIZE_MARGIN_PCT: u64 = 5;

/// The weighted comparison the duplicates page shows: which copy to keep,
/// how sure (the lead as a share of the weights in play) and why. None
/// when the sides tie.
pub fn verdict(p: &PotentialPairInfo, w: &VerdictWeights) -> Option<(u32, u32, f64, Vec<String>)> {
    let px = |f: &hyrust_api_types::FileSummary| {
        f.width.unwrap_or(0) as u64 * f.height.unwrap_or(0) as u64
    };
    // (label, weight, a, b, margin in percent): a side wins only when it
    // beats the other by more than the margin, so a copy a few bytes
    // larger or a pixel wider is a tie, not a winner.
    let factors: [(&str, u32, u64, u64, u64); 6] = [
        (
            "resolution",
            w.resolution,
            px(&p.a),
            px(&p.b),
            RESOLUTION_MARGIN_PCT,
        ),
        (
            "tags by hand",
            w.manual_tags,
            p.a_origins.manual,
            p.b_origins.manual,
            0,
        ),
        (
            "downloader tags",
            w.organic_tags,
            p.a_origins.organic,
            p.b_origins.organic,
            0,
        ),
        ("file size", w.size, p.a.size, p.b.size, SIZE_MARGIN_PCT),
        ("AI tags", w.ai_tags, p.a_origins.ai, p.b_origins.ai, 0),
        (
            "older import",
            w.older,
            u64::MAX - p.a.import_time_ms,
            u64::MAX - p.b.import_time_ms,
            0,
        ),
    ];
    let (mut a, mut b, mut total) = (0u32, 0u32, 0u32);
    let (mut for_a, mut for_b) = (Vec::new(), Vec::new());
    for (label, weight, va, vb, margin) in factors {
        if weight == 0 {
            continue;
        }
        total += weight;
        let beats = |x: u64, y: u64| (x as u128) * 100 > (y as u128) * (100 + margin as u128);
        let reason = |x: u64, y: u64| {
            if margin > 0 && y > 0 {
                format!("{label} +{}%", ((x - y) as u128 * 100 / y as u128).min(999))
            } else {
                label.to_string()
            }
        };
        if beats(va, vb) {
            a += weight;
            for_a.push(reason(va, vb));
        } else if beats(vb, va) {
            b += weight;
            for_b.push(reason(vb, va));
        }
    }
    if a == b || total == 0 {
        return None;
    }
    let confidence = (a.abs_diff(b)) as f64 / total as f64;
    Some(if a > b {
        (p.a.id, p.b.id, confidence, for_a)
    } else {
        (p.b.id, p.a.id, confidence, for_b)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use hyrust_api_types::FileSummary;

    fn summary(id: u32, w: u32, h: u32, size: u64) -> FileSummary {
        FileSummary {
            id,
            sha256: String::new(),
            mime: "image/png".into(),
            mime_name: "png".into(),
            extension: "png".into(),
            size,
            width: Some(w),
            height: Some(h),
            duration_ms: None,
            num_frames: None,
            has_audio: Some(false),
            import_time_ms: 1_000,
            inbox: true,
            has_thumbnail: true,
            creators: Vec::new(),
        }
    }

    fn pair(a: FileSummary, b: FileSummary) -> PotentialPairInfo {
        PotentialPairInfo {
            a,
            b,
            distance: 0,
            a_tags: 0,
            b_tags: 0,
            a_origins: TagOrigins::default(),
            b_origins: TagOrigins::default(),
        }
    }

    /// A few bytes or a pixel more is a tie; a real lead wins and says by how much.
    #[test]
    fn verdict_needs_a_margin() {
        let w = VerdictWeights {
            older: 0,
            ..VerdictWeights::default()
        };
        let close = pair(
            summary(1, 2532, 2723, 6_100_000),
            summary(2, 2532, 2723, 6_050_000),
        );
        assert!(
            verdict(&close, &w).is_none(),
            "2% more bytes at the same resolution is even"
        );
        let wide = pair(
            summary(1, 2532, 2723, 6_100_000),
            summary(2, 2532, 2700, 6_100_000),
        );
        assert!(verdict(&wide, &w).is_none(), "under 1% more pixels is even");
        let bigger = pair(
            summary(1, 2532, 2723, 7_000_000),
            summary(2, 2532, 2723, 6_100_000),
        );
        let (keep, other, confidence, reasons) = verdict(&bigger, &w).unwrap();
        assert_eq!((keep, other), (1, 2));
        assert_eq!(reasons, vec!["file size +14%".to_string()]);
        assert!((confidence - 2.0 / 13.0).abs() < 1e-9, "{confidence}");
    }
}
