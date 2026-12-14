//! Fingerprint maps: what the pictures under each tag look like to an
//! image encoder, averaged by tag and by quality tier, to steer image
//! generation (an IP-Adapter takes the average as if it were a picture).
//!
//! An outside builder does the looking (the ComfyUI node in
//! `integrations/comfyui-hyrust`, on whatever GPU it has); the library
//! keeps the lists and does the sums:
//!
//! 1. A map is made from a search. Only pictures count, and those whose
//!    short side is under the size floor are left out.
//! 2. Pass one (`scoring`): for each picture the builder sends a quality
//!    score and the encoder's small vector. They are kept in `scores.bin`.
//! 3. When every picture is scored, the pictures are ranked by score and
//!    split into tiers by percentile (high, mid, low: 20/50/30 by
//!    default), and each tag's small vectors are averaged, over all its
//!    pictures and per tier where the tier has enough of them. That is
//!    `pooled.safetensors`, usable at once.
//! 4. Pass two (`detailing`): for the most used tags the builder sends
//!    each of their pictures' detailed vectors (the encoder's last hidden
//!    states, what a "Plus" IP-Adapter reads). They are summed in memory
//!    into the same groups and written as `detailed.safetensors`. Each
//!    picture is sent once however many of the groups it is in. A
//!    restart during pass two starts pass two again.
//!
//! The builder also sends the encoder's detailed vectors of a blank
//! picture (`uncond.bin`): an IP-Adapter's negative side. With it, making
//! pictures needs no image encoder loaded at all, which on a 12 GB card
//! is the difference between seconds and minutes a step.
//!
//! An average of many vectors is shorter than any of them (they point in
//! different directions), and an IP-Adapter reads a short vector as a
//! faint, washed-out picture. So each group also keeps its members'
//! average length, token by token (`norm/<tier>/<tag>`), and the
//! fingerprint can be asked for `rescale`d: the average's direction at
//! the length of a real picture's.
//!
//! A map lives in its own folder, `fingerprints/<id>/` under the library
//! root, beside the database and not in it. Its tensors are 16-bit floats
//! named `<tier>/<tag>`, tier one of `all`, `high`, `mid` and `low`; a tag
//! has `all` always and a tier only when the tier has `min_group`
//! pictures. Asking for a tier a tag does not have gives its `all`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use hyrust_api_types::{
    FingerprintBody, FingerprintFile, FingerprintInfo, FingerprintNext, FingerprintScores,
    FingerprintSettings, FingerprintTag,
};
use hyrust_core::{FileId, now_ms};
use roaring::RoaringBitmap;
use serde::{Deserialize, Serialize};

use crate::{Library, LibraryError, Result};

/// The tiers, best first, after `all`.
pub const TIERS: [&str; 4] = ["all", "high", "mid", "low"];
const SCORING: &str = "scoring";
const DETAILING: &str = "detailing";
const DONE: &str = "done";
/// The most pictures one `next` hands out.
const MOST_AT_ONCE: usize = 256;
/// A vector's longest side: 4096 numbers in a small vector, 1024 tokens
/// of 4096 in a detailed one (ViT-H's is 257 of 1280).
const LONGEST: u32 = 4096;
const MOST_TOKENS: u32 = 1024;

/// A map as kept in `map.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Stored {
    id: u64,
    name: String,
    terms: Vec<String>,
    settings: FingerprintSettings,
    encoder: String,
    scorer: String,
    created_ms: u64,
    stage: String,
    /// The map's pictures, after the size floor.
    files: Vec<u32>,
    skipped: Vec<u32>,
    /// Numbers in a small vector, once the first is in.
    dim: Option<u32>,
    detail_files: u64,
    detailed: u64,
    high_from: Option<f32>,
    mid_from: Option<f32>,
    tags: u64,
    detailed_tags: u64,
    /// (tokens, width) of the blank picture's detailed vectors.
    #[serde(default)]
    uncond: Option<(u32, u32)>,
}

/// Pass two's groups and who is in them, kept in `detail-plan.json` so a
/// restart sums into the same groups.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Plan {
    /// (tier, tag)
    groups: Vec<(String, String)>,
    /// A picture and the groups it is summed into.
    members: Vec<(u32, Vec<u32>)>,
}

/// Pass two in memory: the sums so far.
struct Detail {
    plan: Plan,
    groups_of: HashMap<u32, usize>,
    received: RoaringBitmap,
    /// (tokens, width) of the vectors, once the first is in.
    shape: Option<(u32, u32)>,
    sums: Vec<Vec<f32>>,
    /// Each token's length, summed.
    lengths: Vec<Vec<f32>>,
    counts: Vec<u32>,
}

/// What is kept in memory for a map being built.
#[derive(Default)]
struct Live {
    /// Pictures pass one has, read from `scores.bin` once.
    scored: Option<RoaringBitmap>,
    detail: Option<Detail>,
}

#[derive(Default)]
struct State {
    live: HashMap<u64, Live>,
    /// Safetensors headers read, by path, with the file's length then.
    headers: HashMap<PathBuf, (u64, Arc<Header>)>,
}

/// One lock for every map: builds are rare and a call is short.
fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn invalid(what: impl Into<String>) -> LibraryError {
    LibraryError::Invalid(what.into())
}

impl Library {
    fn fingerprint_root(&self) -> PathBuf {
        self.root().join("fingerprints")
    }

    fn fingerprint_dir(&self, id: u64) -> PathBuf {
        self.fingerprint_root().join(id.to_string())
    }

    fn load_map(&self, id: u64) -> Result<Stored> {
        let path = self.fingerprint_dir(id).join("map.json");
        let text = fs::read_to_string(&path).map_err(|_| invalid(format!("no fingerprint map {id}")))?;
        serde_json::from_str(&text).map_err(|e| invalid(format!("fingerprint map {id}: {e}")))
    }

    fn save_map(&self, map: &Stored) -> Result<()> {
        let dir = self.fingerprint_dir(map.id);
        write_atomic(&dir.join("map.json"), serde_json::to_string_pretty(map).map_err(|e| invalid(e.to_string()))?.as_bytes())
    }

    fn info_of(&self, map: &Stored, live: Option<&Live>) -> FingerprintInfo {
        let scored = live.and_then(|l| l.scored.as_ref()).map(|s| s.len());
        let detailed = live.and_then(|l| l.detail.as_ref()).map_or(map.detailed, |d| d.received.len());
        FingerprintInfo {
            id: map.id,
            name: map.name.clone(),
            terms: map.terms.clone(),
            settings: map.settings.clone(),
            encoder: map.encoder.clone(),
            scorer: map.scorer.clone(),
            created_ms: map.created_ms,
            stage: map.stage.clone(),
            files: map.files.len() as u64,
            scored: scored.unwrap_or_else(|| if map.stage == SCORING { 0 } else { map.files.len().saturating_sub(map.skipped.len()) as u64 }),
            skipped: map.skipped.len() as u64,
            detail_files: map.detail_files,
            detailed,
            high_from: map.high_from,
            mid_from: map.mid_from,
            tags: map.tags,
            detailed_tags: map.detailed_tags,
        }
    }

    /// Every map, newest first.
    pub fn fingerprint_maps(&self) -> Result<Vec<FingerprintInfo>> {
        let st = state();
        let mut out = Vec::new();
        let Ok(dirs) = fs::read_dir(self.fingerprint_root()) else {
            return Ok(out);
        };
        for d in dirs.flatten() {
            if let Some(id) = d.file_name().to_str().and_then(|n| n.parse::<u64>().ok())
                && let Ok(map) = self.load_map(id)
            {
                out.push(self.info_of(&map, st.live.get(&id)));
            }
        }
        out.sort_by_key(|m| std::cmp::Reverse(m.id));
        Ok(out)
    }

    pub fn fingerprint_map(&self, id: u64) -> Result<FingerprintInfo> {
        let mut st = state();
        let map = self.load_map(id)?;
        self.ensure_scored(&mut st, &map)?;
        Ok(self.info_of(&map, st.live.get(&id)))
    }

    /// Make a map from a search, leaving out `hidden` (the caller's content
    /// rules). A map with the same name is replaced.
    pub fn fingerprint_create(&self, body: &FingerprintBody, hidden: Option<&RoaringBitmap>) -> Result<FingerprintInfo> {
        let name = body.name.trim();
        if name.is_empty() {
            return Err(invalid("a fingerprint map needs a name"));
        }
        let terms: Vec<String> = body.terms.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        if terms.is_empty() {
            return Err(invalid("a fingerprint map needs at least one search term"));
        }
        let s = &body.settings;
        if !(0.0..=100.0).contains(&s.high_percent) || !(0.0..=100.0).contains(&s.low_percent) || s.high_percent + s.low_percent > 100.0 {
            return Err(invalid("the high and low tiers must be percentages that add up to 100 or less"));
        }
        let mut found = self.search_bitmap(&terms, None, None)?;
        if let Some(h) = hidden {
            found -= h;
        }
        let read = self.store.read()?;
        let mut files = Vec::new();
        for id in &found {
            let Some(rec) = read.file(FileId::new(id))? else { continue };
            let m = &rec.meta;
            let short = m.width.unwrap_or(0).min(m.height.unwrap_or(0));
            if m.mime.is_image() && short >= s.min_short_side {
                files.push(id);
            }
        }
        drop(read);
        let mut st = state();
        let replaced = self.fingerprint_maps_locked()?.into_iter().find(|m| m.name == name);
        let id = self.fingerprint_maps_locked()?.iter().map(|m| m.id).max().unwrap_or(0) + 1;
        let map = Stored {
            id,
            name: name.to_string(),
            terms,
            settings: s.clone(),
            encoder: body.encoder.trim().to_string(),
            scorer: body.scorer.trim().to_string(),
            created_ms: now_ms(),
            stage: SCORING.into(),
            files,
            ..Stored::default()
        };
        fs::create_dir_all(self.fingerprint_dir(id))?;
        self.save_map(&map)?;
        if let Some(old) = replaced {
            self.remove_map(&mut st, old.id)?;
        }
        st.live.insert(id, Live { scored: Some(RoaringBitmap::new()), detail: None });
        Ok(self.info_of(&map, st.live.get(&id)))
    }

    /// The maps' ids and names without taking the lock again.
    fn fingerprint_maps_locked(&self) -> Result<Vec<FingerprintInfo>> {
        let mut out = Vec::new();
        if let Ok(dirs) = fs::read_dir(self.fingerprint_root()) {
            for d in dirs.flatten() {
                if let Some(id) = d.file_name().to_str().and_then(|n| n.parse::<u64>().ok())
                    && let Ok(map) = self.load_map(id)
                {
                    out.push(self.info_of(&map, None));
                }
            }
        }
        Ok(out)
    }

    pub fn fingerprint_delete(&self, id: u64) -> Result<()> {
        let mut st = state();
        self.load_map(id)?;
        self.remove_map(&mut st, id)
    }

    fn remove_map(&self, st: &mut State, id: u64) -> Result<()> {
        st.live.remove(&id);
        let dir = self.fingerprint_dir(id);
        st.headers.retain(|p, _| !p.starts_with(&dir));
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// Read which pictures pass one has, once.
    fn ensure_scored(&self, st: &mut State, map: &Stored) -> Result<()> {
        let live = st.live.entry(map.id).or_default();
        if live.scored.is_none() {
            let mut scored = RoaringBitmap::new();
            if let Some(dim) = map.dim {
                for (id, _, _) in read_scores(&self.fingerprint_dir(map.id).join("scores.bin"), dim)? {
                    scored.insert(id);
                }
            }
            live.scored = Some(scored);
        }
        Ok(())
    }

    /// The next pictures to do, moving on to the next pass when one is
    /// finished.
    pub fn fingerprint_next(&self, id: u64, limit: usize) -> Result<FingerprintNext> {
        let limit = limit.clamp(1, MOST_AT_ONCE);
        let mut st = state();
        let mut map = self.load_map(id)?;
        self.ensure_scored(&mut st, &map)?;
        if map.stage == SCORING {
            let live = st.live.get(&id).expect("loaded above");
            let mut todo: RoaringBitmap = map.files.iter().copied().collect();
            todo -= live.scored.as_ref().expect("loaded above");
            for s in &map.skipped {
                todo.remove(*s);
            }
            if !todo.is_empty() {
                return self.hand_out(SCORING, &todo, limit);
            }
            self.plan(&mut st, &mut map)?;
        }
        if map.stage == DETAILING {
            self.ensure_detail(&mut st, &map)?;
            let detail = st.live.get(&id).and_then(|l| l.detail.as_ref()).expect("loaded above");
            let mut todo: RoaringBitmap = detail.plan.members.iter().map(|(f, _)| *f).collect();
            todo -= &detail.received;
            if !todo.is_empty() {
                return self.hand_out(DETAILING, &todo, limit);
            }
            self.finish(&mut st, &mut map)?;
        }
        Ok(FingerprintNext { stage: map.stage, files: Vec::new(), left: 0 })
    }

    fn hand_out(&self, stage: &str, todo: &RoaringBitmap, limit: usize) -> Result<FingerprintNext> {
        let read = self.store.read()?;
        let mut files = Vec::new();
        for id in todo.iter().take(limit) {
            if let Some(rec) = read.file(FileId::new(id))? {
                files.push(FingerprintFile { id, sha256: rec.meta.sha256.to_hex() });
            }
        }
        Ok(FingerprintNext { stage: stage.into(), files, left: todo.len() })
    }

    /// Pass one's results for some pictures.
    pub fn fingerprint_scores(&self, id: u64, body: &FingerprintScores) -> Result<FingerprintInfo> {
        let mut st = state();
        let mut map = self.load_map(id)?;
        if map.stage != SCORING {
            return Err(invalid(format!("fingerprint map {id} is past scoring ({})", map.stage)));
        }
        self.ensure_scored(&mut st, &map)?;
        let members: HashSet<u32> = map.files.iter().copied().collect();
        let mut records = Vec::new();
        let mut dim = map.dim;
        for item in &body.items {
            if !members.contains(&item.id) {
                return Err(invalid(format!("file {} is not in fingerprint map {id}", item.id)));
            }
            if !item.score.is_finite() {
                return Err(invalid(format!("file {}: the score is not a number", item.id)));
            }
            let bytes = base64_decode(&item.vector).ok_or_else(|| invalid(format!("file {}: the vector is not base64", item.id)))?;
            if bytes.is_empty() || bytes.len() % 2 != 0 || bytes.len() / 2 > LONGEST as usize {
                return Err(invalid(format!("file {}: a vector of {} bytes", item.id, bytes.len())));
            }
            let n = (bytes.len() / 2) as u32;
            match dim {
                None => dim = Some(n),
                Some(d) if d != n => return Err(invalid(format!("file {}: {n} numbers where the map's vectors have {d}", item.id))),
                Some(_) => {}
            }
            records.push((item.id, item.score, bytes));
        }
        let mut skipped: HashSet<u32> = map.skipped.iter().copied().collect();
        skipped.extend(body.skipped.iter().copied().filter(|f| members.contains(f)));
        if dim != map.dim || skipped.len() != map.skipped.len() {
            map.dim = dim;
            map.skipped = {
                let mut v: Vec<u32> = skipped.into_iter().collect();
                v.sort_unstable();
                v
            };
            self.save_map(&map)?;
        }
        if !records.is_empty() {
            let path = self.fingerprint_dir(id).join("scores.bin");
            let mut out = fs::OpenOptions::new().create(true).append(true).open(&path)?;
            let mut buf = Vec::with_capacity(records.len() * (8 + records[0].2.len()));
            for (f, score, bytes) in &records {
                buf.extend_from_slice(&f.to_le_bytes());
                buf.extend_from_slice(&score.to_le_bytes());
                buf.extend_from_slice(bytes);
            }
            out.write_all(&buf)?;
            out.sync_data()?;
        }
        let live = st.live.get_mut(&id).expect("loaded above");
        let scored = live.scored.as_mut().expect("loaded above");
        for (f, _, _) in &records {
            scored.insert(*f);
        }
        Ok(self.info_of(&map, st.live.get(&id)))
    }

    /// Every picture's tags as shown, over every tag domain.
    fn fingerprint_tags_of(&self, files: impl Iterator<Item = u32>) -> Result<HashMap<u32, Vec<String>>> {
        let read = self.store.read()?;
        let domains: Vec<_> = read.services()?.into_iter().filter(|s| s.kind.is_tag_domain()).map(|s| s.id).collect();
        let mut out = HashMap::new();
        for f in files {
            let mut tags = std::collections::BTreeSet::new();
            for d in &domains {
                tags.extend(self.display_names(&read, *d, FileId::new(f))?);
            }
            out.insert(f, tags.into_iter().collect());
        }
        Ok(out)
    }

    /// Pass one is over: rank, split into tiers, average the small vectors
    /// and plan pass two.
    fn plan(&self, st: &mut State, map: &mut Stored) -> Result<()> {
        let dir = self.fingerprint_dir(map.id);
        let skipped: HashSet<u32> = map.skipped.iter().copied().collect();
        let members: HashSet<u32> = map.files.iter().copied().collect();
        let mut scores: BTreeMap<u32, (f32, Vec<u8>)> = BTreeMap::new();
        if let Some(dim) = map.dim {
            for (f, score, bytes) in read_scores(&dir.join("scores.bin"), dim)? {
                if members.contains(&f) && !skipped.contains(&f) {
                    scores.insert(f, (score, bytes));
                }
            }
        }
        // ranked best first; ties keep the files' order
        let mut ranked: Vec<(u32, f32)> = scores.iter().map(|(f, (s, _))| (*f, *s)).collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let n = ranked.len();
        let high_n = ((n as f64) * f64::from(map.settings.high_percent) / 100.0).round() as usize;
        let low_n = (((n as f64) * f64::from(map.settings.low_percent) / 100.0).round() as usize).min(n - high_n.min(n));
        let mid_end = n - low_n;
        let mut tier_of: HashMap<u32, usize> = HashMap::new();
        for (rank, (f, _)) in ranked.iter().enumerate() {
            tier_of.insert(*f, if rank < high_n { 1 } else if rank < mid_end { 2 } else { 3 });
        }
        map.high_from = (high_n > 0).then(|| ranked[high_n - 1].1);
        map.mid_from = (mid_end > high_n).then(|| ranked[mid_end - 1].1);

        let tags_of = self.fingerprint_tags_of(scores.keys().copied())?;
        // pictures in each tag, and in each of its tiers
        let mut counts: BTreeMap<&str, [u32; 4]> = BTreeMap::new();
        for (f, tags) in &tags_of {
            let tier = tier_of[f];
            for t in tags {
                let c = counts.entry(t.as_str()).or_default();
                c[0] += 1;
                c[tier] += 1;
            }
        }
        let min_group = map.settings.min_group.max(1);
        let has = |c: &[u32; 4], tier: usize| tier == 0 || c[tier] >= min_group;
        // the small vectors, summed into every group that is kept
        let mut index: HashMap<(usize, &str), usize> = HashMap::new();
        let mut names: Vec<(usize, &str)> = Vec::new();
        for (t, c) in &counts {
            for tier in 0..4 {
                if has(c, tier) {
                    index.insert((tier, t), names.len());
                    names.push((tier, t));
                }
            }
        }
        let dim = map.dim.unwrap_or(0) as usize;
        let mut sums = vec![0f32; names.len() * dim];
        let mut sizes = vec![0u32; names.len()];
        let mut lengths = vec![0f32; names.len()];
        let mut vector = vec![0f32; dim];
        for (f, (_, bytes)) in &scores {
            for (i, v) in vector.iter_mut().enumerate() {
                *v = f32_of(u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]));
            }
            let length = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
            let tier = tier_of[f];
            for t in &tags_of[f] {
                for k in [0, tier] {
                    if let Some(&g) = index.get(&(k, t.as_str())) {
                        sizes[g] += 1;
                        lengths[g] += length;
                        for (s, v) in sums[g * dim..(g + 1) * dim].iter_mut().zip(&vector) {
                            *s += v;
                        }
                    }
                }
            }
        }
        let mut tensors = Vec::with_capacity(names.len());
        for (g, (tier, t)) in names.iter().enumerate() {
            let size = sizes[g].max(1) as f32;
            let data: Vec<u8> = sums[g * dim..(g + 1) * dim].iter().flat_map(|s| f16_bits(s / size).to_le_bytes()).collect();
            tensors.push((format!("{}/{t}", TIERS[*tier]), vec![1, dim as u64], data));
            tensors.push((format!("norm/{}/{t}", TIERS[*tier]), vec![1], f16_bits(lengths[g] / size).to_le_bytes().to_vec()));
        }
        write_safetensors(&dir.join("pooled.safetensors"), &tensors, &self.metadata(map, "pooled"))?;

        // the most used tags get the detailed fingerprint in pass two
        let mut by_use: Vec<(&str, &[u32; 4])> = counts.iter().map(|(t, c)| (*t, c)).collect();
        by_use.sort_by(|a, b| b.1[0].cmp(&a.1[0]).then(a.0.cmp(b.0)));
        let top: Vec<&str> = by_use.iter().take(map.settings.detailed_tags as usize).map(|(t, _)| *t).collect();
        let top_set: HashSet<&str> = top.iter().copied().collect();
        let mut plan = Plan::default();
        let mut group_index: HashMap<(usize, &str), u32> = HashMap::new();
        for t in &top {
            for tier in 0..4 {
                if has(&counts[t], tier) {
                    group_index.insert((tier, t), plan.groups.len() as u32);
                    plan.groups.push((TIERS[tier].to_string(), t.to_string()));
                }
            }
        }
        for (f, tags) in &tags_of {
            let tier = tier_of[f];
            let mut gs = Vec::new();
            for t in tags.iter().filter(|t| top_set.contains(t.as_str())) {
                for k in [0, tier] {
                    if let Some(&g) = group_index.get(&(k, t.as_str())) {
                        gs.push(g);
                    }
                }
            }
            if !gs.is_empty() {
                plan.members.push((*f, gs));
            }
        }
        plan.members.sort_by_key(|(f, _)| *f);

        let mut listed: Vec<FingerprintTag> = counts
            .iter()
            .map(|(t, c)| FingerprintTag {
                tag: t.to_string(),
                count: c[0],
                high: c[1],
                mid: c[2],
                low: c[3],
                tiers: (1..4).filter(|k| has(c, *k)).map(|k| TIERS[k].to_string()).collect(),
                detailed: top_set.contains(t),
            })
            .collect();
        listed.sort_by(|a, b| b.count.cmp(&a.count).then(a.tag.cmp(&b.tag)));
        write_atomic(&dir.join("tags.json"), serde_json::to_string(&listed).map_err(|e| invalid(e.to_string()))?.as_bytes())?;

        map.tags = counts.len() as u64;
        map.detailed_tags = top.len() as u64;
        map.detail_files = plan.members.len() as u64;
        map.detailed = 0;
        map.stage = if plan.members.is_empty() { DONE.into() } else { DETAILING.into() };
        write_atomic(&dir.join("detail-plan.json"), serde_json::to_string(&plan).map_err(|e| invalid(e.to_string()))?.as_bytes())?;
        self.save_map(map)?;
        st.headers.retain(|p, _| !p.starts_with(&dir));
        if let Some(live) = st.live.get_mut(&map.id) {
            live.detail = None;
        }
        Ok(())
    }

    fn metadata(&self, map: &Stored, kind: &str) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("hyrust_map".to_string(), map.name.clone()),
            ("kind".to_string(), kind.to_string()),
            ("terms".to_string(), map.terms.join(", ")),
            ("encoder".to_string(), map.encoder.clone()),
            ("scorer".to_string(), map.scorer.clone()),
            ("high_from".to_string(), map.high_from.map_or(String::new(), |v| v.to_string())),
            ("mid_from".to_string(), map.mid_from.map_or(String::new(), |v| v.to_string())),
        ])
    }

    /// Pass two's sums in memory: read its plan after a restart.
    fn ensure_detail(&self, st: &mut State, map: &Stored) -> Result<()> {
        let live = st.live.entry(map.id).or_default();
        if live.detail.is_none() {
            let text = fs::read_to_string(self.fingerprint_dir(map.id).join("detail-plan.json"))?;
            let plan: Plan = serde_json::from_str(&text).map_err(|e| invalid(e.to_string()))?;
            let groups_of = plan.members.iter().enumerate().map(|(i, (f, _))| (*f, i)).collect();
            let n = plan.groups.len();
            live.detail = Some(Detail { plan, groups_of, received: RoaringBitmap::new(), shape: None, sums: vec![Vec::new(); n], lengths: vec![Vec::new(); n], counts: vec![0; n] });
        }
        Ok(())
    }

    /// One picture's detailed vector (`tokens` × `width` 16-bit floats).
    pub fn fingerprint_detail(&self, id: u64, file: u32, tokens: u32, width: u32, bytes: &[u8]) -> Result<FingerprintInfo> {
        let mut st = state();
        let map = self.load_map(id)?;
        if map.stage != DETAILING {
            return Err(invalid(format!("fingerprint map {id} is not taking detailed vectors ({})", map.stage)));
        }
        if tokens == 0 || width == 0 || tokens > MOST_TOKENS || width > LONGEST || bytes.len() != (tokens * width * 2) as usize {
            return Err(invalid(format!("file {file}: {} bytes is not {tokens} × {width} 16-bit floats", bytes.len())));
        }
        self.ensure_detail(&mut st, &map)?;
        let detail = st.live.get_mut(&id).and_then(|l| l.detail.as_mut()).expect("loaded above");
        let Some(&at) = detail.groups_of.get(&file) else {
            return Err(invalid(format!("file {file} is not wanted in pass two of fingerprint map {id}")));
        };
        match detail.shape {
            None => detail.shape = Some((tokens, width)),
            Some(s) if s != (tokens, width) => return Err(invalid(format!("file {file}: {tokens} × {width} where the map's are {} × {}", s.0, s.1))),
            Some(_) => {}
        }
        if detail.received.insert(file) {
            let n = (tokens * width) as usize;
            let vector: Vec<f32> = bytes.chunks_exact(2).map(|b| f32_of(u16::from_le_bytes([b[0], b[1]]))).collect();
            let token_lengths: Vec<f32> = vector.chunks_exact(width as usize).map(|t| t.iter().map(|v| v * v).sum::<f32>().sqrt()).collect();
            for &g in &detail.plan.members[at].1 {
                let g = g as usize;
                let sum = &mut detail.sums[g];
                if sum.is_empty() {
                    sum.resize(n, 0.0);
                    detail.lengths[g].resize(tokens as usize, 0.0);
                }
                for (s, v) in sum.iter_mut().zip(&vector) {
                    *s += v;
                }
                for (s, v) in detail.lengths[g].iter_mut().zip(&token_lengths) {
                    *s += v;
                }
                detail.counts[g] += 1;
            }
        }
        Ok(self.info_of(&map, st.live.get(&id)))
    }

    /// Pass two is over: write the detailed averages.
    fn finish(&self, st: &mut State, map: &mut Stored) -> Result<()> {
        let dir = self.fingerprint_dir(map.id);
        let Some(detail) = st.live.get_mut(&map.id).and_then(|l| l.detail.take()) else {
            return Ok(());
        };
        if let Some((tokens, width)) = detail.shape {
            let mut tensors = Vec::new();
            for (g, (tier, tag)) in detail.plan.groups.iter().enumerate() {
                if detail.counts[g] == 0 {
                    continue;
                }
                let size = detail.counts[g] as f32;
                let data: Vec<u8> = detail.sums[g].iter().flat_map(|s| f16_bits(s / size).to_le_bytes()).collect();
                tensors.push((format!("{tier}/{tag}"), vec![1, u64::from(tokens), u64::from(width)], data));
                let lengths: Vec<u8> = detail.lengths[g].iter().flat_map(|s| f16_bits(s / size).to_le_bytes()).collect();
                tensors.push((format!("norm/{tier}/{tag}"), vec![1, u64::from(tokens)], lengths));
            }
            write_safetensors(&dir.join("detailed.safetensors"), &tensors, &self.metadata(map, "detailed"))?;
        }
        map.detailed = detail.received.len();
        map.stage = DONE.into();
        self.save_map(map)?;
        st.headers.retain(|p, _| !p.starts_with(&dir));
        Ok(())
    }

    /// The encoder's detailed vectors of a blank picture (any stage).
    pub fn fingerprint_uncond_put(&self, id: u64, tokens: u32, width: u32, bytes: &[u8]) -> Result<()> {
        let _st = state();
        let mut map = self.load_map(id)?;
        if tokens == 0 || width == 0 || tokens > MOST_TOKENS || width > LONGEST || bytes.len() != (tokens * width * 2) as usize {
            return Err(invalid(format!("{} bytes is not {tokens} × {width} 16-bit floats", bytes.len())));
        }
        write_atomic(&self.fingerprint_dir(id).join("uncond.bin"), bytes)?;
        if map.uncond != Some((tokens, width)) {
            map.uncond = Some((tokens, width));
            self.save_map(&map)?;
        }
        Ok(())
    }

    /// The negative side for the map's fingerprints: the blank picture's
    /// detailed vectors, or zeros the size of a small vector (what a plain
    /// IP-Adapter uses).
    pub fn fingerprint_uncond(&self, id: u64, detailed: bool) -> Result<Embed> {
        let _st = state();
        let map = self.load_map(id)?;
        if !detailed {
            let dim = map.dim.ok_or_else(|| invalid(format!("fingerprint map {id} has no vectors yet")))?;
            return Ok(Embed { shape: vec![1, u64::from(dim)], data: vec![0; dim as usize * 2], used: vec!["zeros".into()], missing: Vec::new() });
        }
        let (tokens, width) = map.uncond.ok_or_else(|| invalid(format!("fingerprint map {id} has no blank picture's vectors: run its builder again")))?;
        let data = fs::read(self.fingerprint_dir(id).join("uncond.bin"))?;
        Ok(Embed { shape: vec![1, u64::from(tokens), u64::from(width)], data, used: vec!["blank picture".into()], missing: Vec::new() })
    }

    /// A finished map's tags, most used first.
    pub fn fingerprint_tags(&self, id: u64) -> Result<Vec<FingerprintTag>> {
        let _st = state();
        let map = self.load_map(id)?;
        let Ok(text) = fs::read_to_string(self.fingerprint_dir(id).join("tags.json")) else {
            return Err(invalid(format!("fingerprint map {id} is still scoring ({} pictures)", map.files.len())));
        };
        serde_json::from_str(&text).map_err(|e| invalid(e.to_string()))
    }

    /// The fingerprint of some tags at a tier: each tag's own (its `all`
    /// when it has none at that tier), averaged. `detailed` asks for the
    /// detailed vectors, which only the top tags have. Gives the shape,
    /// the 16-bit floats, the tensors used and the tags not in the map.
    ///
    /// `rescale` sets each token of each tag's average, and of the result,
    /// to its members' average length (when the map kept it).
    pub fn fingerprint_embed(&self, id: u64, tags: &[String], tier: &str, detailed: bool, rescale: bool) -> Result<Embed> {
        if !TIERS.contains(&tier) {
            return Err(invalid(format!("no tier {tier:?}: all, high, mid or low")));
        }
        let mut st = state();
        let map = self.load_map(id)?;
        let path = self.fingerprint_dir(id).join(if detailed { "detailed.safetensors" } else { "pooled.safetensors" });
        if !path.exists() {
            return Err(invalid(if detailed {
                format!("fingerprint map {id} has no detailed fingerprints yet ({})", map.stage)
            } else {
                format!("fingerprint map {id} is still scoring")
            }));
        }
        let header = header_of(&mut st, &path)?;
        drop(st);
        let mut file = fs::File::open(&path)?;
        let mut sum: Vec<f32> = Vec::new();
        let mut target: Vec<f32> = Vec::new();
        let mut shape = Vec::new();
        let (mut used, mut missing) = (Vec::new(), Vec::new());
        let read = |file: &mut fs::File, t: &Tensor| -> Result<Vec<f32>> {
            let mut bytes = vec![0u8; (t.end - t.start) as usize];
            file.seek(SeekFrom::Start(header.data_start + t.start))?;
            file.read_exact(&mut bytes)?;
            Ok(bytes.chunks_exact(2).map(|b| f32_of(u16::from_le_bytes([b[0], b[1]]))).collect())
        };
        for tag in tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
            let name = [format!("{tier}/{tag}"), format!("all/{tag}")].into_iter().find(|n| header.tensors.contains_key(n));
            let Some(name) = name else {
                missing.push(tag.to_string());
                continue;
            };
            let t = &header.tensors[&name];
            if !shape.is_empty() && shape != t.shape {
                return Err(invalid(format!("{name} is {:?}, the others {shape:?}", t.shape)));
            }
            shape.clone_from(&t.shape);
            let mut values = read(&mut file, t)?;
            let lengths = match header.tensors.get(&format!("norm/{name}")) {
                Some(n) if rescale => Some(read(&mut file, n)?),
                _ => None,
            };
            if let Some(lengths) = &lengths {
                set_lengths(&mut values, lengths);
                if target.is_empty() {
                    target.resize(lengths.len(), 0.0);
                }
                for (s, l) in target.iter_mut().zip(lengths) {
                    *s += l;
                }
            }
            if sum.is_empty() {
                sum.resize(values.len(), 0.0);
            }
            for (s, v) in sum.iter_mut().zip(&values) {
                *s += v;
            }
            used.push(if lengths.is_some() { format!("{name} (rescaled)") } else { name });
        }
        if used.is_empty() {
            return Err(invalid(format!(
                "none of the tags have a {} fingerprint in map {:?}: {}",
                if detailed { "detailed" } else { "small" },
                map.name,
                missing.join(", ")
            )));
        }
        let n = used.len() as f32;
        let mut mean: Vec<f32> = sum.iter().map(|s| s / n).collect();
        if !target.is_empty() {
            let rescaled = used.iter().filter(|u| u.ends_with("(rescaled)")).count() as f32;
            let target: Vec<f32> = target.iter().map(|t| t / rescaled).collect();
            set_lengths(&mut mean, &target);
        }
        let data = mean.iter().flat_map(|v| f16_bits(*v).to_le_bytes()).collect();
        Ok(Embed { shape, data, used, missing })
    }

    /// The map named, or with this number.
    pub fn fingerprint_find(&self, name_or_id: &str) -> Result<u64> {
        let want = name_or_id.trim();
        let maps = self.fingerprint_maps()?;
        maps.iter()
            .find(|m| m.name == want)
            .or_else(|| want.parse::<u64>().ok().and_then(|id| maps.iter().find(|m| m.id == id)))
            .map(|m| m.id)
            .ok_or_else(|| invalid(format!("no fingerprint map {want:?}")))
    }

    /// A finished file of the map, to download: `pooled` or `detailed`.
    pub fn fingerprint_file(&self, id: u64, kind: &str) -> Result<PathBuf> {
        let name = match kind {
            "pooled" => "pooled.safetensors",
            "detailed" => "detailed.safetensors",
            _ => return Err(invalid(format!("no {kind:?} file: pooled or detailed"))),
        };
        self.load_map(id)?;
        let path = self.fingerprint_dir(id).join(name);
        if path.exists() { Ok(path) } else { Err(invalid(format!("fingerprint map {id} has no {kind} file yet"))) }
    }
}

/// Set each token of `values` (as many tokens as `lengths` has) to its
/// length, keeping its direction.
fn set_lengths(values: &mut [f32], lengths: &[f32]) {
    if lengths.is_empty() || values.len() % lengths.len() != 0 {
        return;
    }
    let width = values.len() / lengths.len();
    for (token, want) in values.chunks_exact_mut(width).zip(lengths) {
        let have = token.iter().map(|v| v * v).sum::<f32>().sqrt();
        if have > 1e-12 {
            let k = want / have;
            token.iter_mut().for_each(|v| *v *= k);
        }
    }
}

/// An averaged fingerprint: its shape and 16-bit floats.
#[derive(Clone, Debug)]
pub struct Embed {
    pub shape: Vec<u64>,
    pub data: Vec<u8>,
    pub used: Vec<String>,
    pub missing: Vec<String>,
}

/// `scores.bin`: records of file id, score and `dim` 16-bit floats, the
/// last one for a file winning. A torn record at the end (a crash while
/// writing) is left out.
fn read_scores(path: &Path, dim: u32) -> Result<Vec<(u32, f32, Vec<u8>)>> {
    let Ok(bytes) = fs::read(path) else {
        return Ok(Vec::new());
    };
    let size = 8 + 2 * dim as usize;
    let mut last: HashMap<u32, usize> = HashMap::new();
    let mut out = Vec::new();
    for r in bytes.chunks_exact(size) {
        let id = u32::from_le_bytes([r[0], r[1], r[2], r[3]]);
        let score = f32::from_le_bytes([r[4], r[5], r[6], r[7]]);
        let item = (id, score, r[8..].to_vec());
        match last.get(&id) {
            Some(&at) => out[at] = item,
            None => {
                last.insert(id, out.len());
                out.push(item);
            }
        }
    }
    Ok(out)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// A safetensors file: its header's length, the header (JSON, padded to 8
/// bytes) and the tensors' bytes one after another.
fn write_safetensors(path: &Path, tensors: &[(String, Vec<u64>, Vec<u8>)], metadata: &BTreeMap<String, String>) -> Result<()> {
    let mut header = serde_json::Map::new();
    header.insert("__metadata__".into(), serde_json::to_value(metadata).map_err(|e| invalid(e.to_string()))?);
    let mut at = 0u64;
    for (name, shape, data) in tensors {
        let end = at + data.len() as u64;
        header.insert(name.clone(), serde_json::json!({ "dtype": "F16", "shape": shape, "data_offsets": [at, end] }));
        at = end;
    }
    let mut text = serde_json::to_vec(&header).map_err(|e| invalid(e.to_string()))?;
    while text.len() % 8 != 0 {
        text.push(b' ');
    }
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::io::BufWriter::new(fs::File::create(&tmp)?);
        f.write_all(&(text.len() as u64).to_le_bytes())?;
        f.write_all(&text)?;
        for (_, _, data) in tensors {
            f.write_all(data)?;
        }
        f.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

#[derive(Debug)]
struct Header {
    data_start: u64,
    tensors: HashMap<String, Tensor>,
}

#[derive(Debug)]
struct Tensor {
    shape: Vec<u64>,
    start: u64,
    end: u64,
}

/// A safetensors file's header, read once while the file is unchanged.
fn header_of(st: &mut State, path: &Path) -> Result<Arc<Header>> {
    let len = fs::metadata(path)?.len();
    if let Some((was, h)) = st.headers.get(path)
        && *was == len
    {
        return Ok(Arc::clone(h));
    }
    let mut f = fs::File::open(path)?;
    let mut n = [0u8; 8];
    f.read_exact(&mut n)?;
    let n = u64::from_le_bytes(n);
    if n > len.saturating_sub(8) || n > 512 << 20 {
        return Err(invalid(format!("{} is not a safetensors file", path.display())));
    }
    let mut text = vec![0u8; n as usize];
    f.read_exact(&mut text)?;
    let json: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(&text).map_err(|e| invalid(e.to_string()))?;
    let mut tensors = HashMap::new();
    for (name, v) in json {
        if name == "__metadata__" {
            continue;
        }
        let shape = v["shape"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).collect()).unwrap_or_default();
        let (Some(start), Some(end)) = (v["data_offsets"][0].as_u64(), v["data_offsets"][1].as_u64()) else { continue };
        if end < start || 8 + n + end > len {
            return Err(invalid(format!("{name} runs past the end of {}", path.display())));
        }
        tensors.insert(name, Tensor { shape, start, end });
    }
    let h = Arc::new(Header { data_start: 8 + n, tensors });
    st.headers.insert(path.to_path_buf(), (len, Arc::clone(&h)));
    Ok(h)
}

/// A 32-bit float as the nearest 16-bit one (ties to even).
pub fn f16_bits(x: f32) -> u16 {
    let b = x.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32;
    let man = b & 0x7f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if man != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 0x1f {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = man | 0x80_0000;
        let shift = (14 - e) as u32;
        let half = m >> shift;
        let rest = m & ((1 << shift) - 1);
        let mid = 1 << (shift - 1);
        let r = if rest > mid || (rest == mid && half & 1 == 1) { half + 1 } else { half };
        return sign | r as u16;
    }
    let half = ((e as u32) << 10) | (man >> 13);
    let rest = man & 0x1fff;
    // a carry out of the mantissa steps the exponent, as it should
    let r = if rest > 0x1000 || (rest == 0x1000 && half & 1 == 1) { half + 1 } else { half };
    sign | r as u16
}

/// A 16-bit float as a 32-bit one.
pub fn f32_of(h: u16) -> f32 {
    let negative = h & 0x8000 != 0;
    let exp = u32::from((h >> 10) & 0x1f);
    let man = u32::from(h & 0x3ff);
    let v = match exp {
        0 => man as f32 * f32::powi(2.0, -24),
        0x1f if man == 0 => f32::INFINITY,
        0x1f => f32::NAN,
        _ => f32::from_bits(((exp + 112) << 23) | (man << 13)),
    };
    if negative { -v } else { v }
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    fn value(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    }
    let clean: Vec<u8> = text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    if clean.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= value(*c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats_round_trip() {
        for x in [0.0f32, -0.0, 1.0, -2.5, 0.333_333, 65504.0, 6.1e-5, 5.96e-8, 1e-3, 123.456] {
            let back = f32_of(f16_bits(x));
            assert!((back - x).abs() <= x.abs() * 1e-3 + 6e-8, "{x} came back {back}");
        }
        assert_eq!(f16_bits(1.0), 0x3c00);
        assert_eq!(f16_bits(-2.0), 0xc000);
        assert_eq!(f16_bits(1e9), 0x7c00);
        assert!(f32_of(f16_bits(f32::NAN)).is_nan());
        // 1 + 2^-11 is halfway between 1 and the next half float: ties to even
        assert_eq!(f16_bits(1.0 + f32::powi(2.0, -11)), 0x3c00);
    }

    #[test]
    fn base64_reads_both_alphabets() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVsbG8").unwrap(), b"hello");
        assert_eq!(base64_decode("-_8=").unwrap(), [0xfb, 0xff]);
        assert!(base64_decode("a").is_none());
        assert!(base64_decode("a$==").is_none());
    }
}
