//! Search over the store.
//!
//! A query is evaluated as bitmap algebra: start from the file domain's
//! bitmap, then AND, OR and AND-NOT the per-tag bitmaps the predicates refer
//! to. Namespace and wildcard predicates expand through an FST over the tag
//! strings. Metadata predicates come from the store's mime, flag and range
//! indexes, so nothing scans file records.
//!
//! The tag domain is either one tag service or, with `None`, every tag
//! service at once ("all known tags"), which is what Hydrus searches by
//! default.

mod glob;
mod query;
mod rules;
mod tag_index;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use hyrust_core::{FileId, ServiceId, Tag, TagId};
use hyrust_store::tables::{FLAG_HAS_AUDIO, FLAG_NO_AUDIO};
use hyrust_store::{ReadTxn, Store, StoreError};
use parking_lot::RwLock;
use roaring::RoaringBitmap;
use thiserror::Error;

pub use query::{
    Predicate, Query, QueryError, SystemPredicate, mimes_from_names, parse_duration_ms, parse_size,
    parse_term, parse_terms,
};
pub use glob::tag_glob;
pub use rules::DisplayRules;
pub use tag_index::TagIndex;

#[derive(Debug, Error)]
pub enum IndexError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Query(#[from] QueryError),
    #[error("tag index build failed: {0}")]
    Fst(#[from] fst::Error),
}

pub type Result<T> = std::result::Result<T, IndexError>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutocompleteEntry {
    pub tag: Tag,
    pub id: TagId,
    pub count: u64,
}

pub struct Index {
    store: Arc<Store>,
    /// The store's generation when the caches were last cleared. A value
    /// read from a snapshot older than that may already be stale, so it is
    /// used but not kept (checked while holding the cache's lock, which
    /// `invalidate` holds while it clears and moves this on).
    invalidated_at: AtomicU64,
    bitmaps: RwLock<HashMap<(ServiceId, TagId), Arc<RoaringBitmap>>>,
    tags: RwLock<Option<Arc<TagIndex>>>,
    /// Display rules per set of tag services, built on demand.
    rules: RwLock<HashMap<Vec<ServiceId>, Arc<DisplayRules>>>,
}

impl Index {
    pub fn new(store: Arc<Store>) -> Self {
        let generation = store.generation();
        Self {
            store,
            invalidated_at: AtomicU64::new(generation),
            bitmaps: RwLock::new(HashMap::new()),
            tags: RwLock::new(None),
            rules: RwLock::new(HashMap::new()),
        }
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// Whether a value read in `read` may be kept: it was read from a
    /// settled snapshot no older than the last invalidation. Call while
    /// holding the lock of the cache it goes into.
    fn may_keep(&self, read: &ReadTxn) -> bool {
        read.settled_generation().is_some_and(|g| g >= self.invalidated_at.load(Ordering::Acquire))
    }

    /// Drop every cached bitmap and the FST. Call after any write.
    pub fn invalidate(&self) {
        let mut bitmaps = self.bitmaps.write();
        let mut tags = self.tags.write();
        let mut rules = self.rules.write();
        bitmaps.clear();
        *tags = None;
        rules.clear();
        self.invalidated_at.store(self.store.generation(), Ordering::Release);
    }

    /// Drop the resolved sibling and parent rules after they change.
    pub fn invalidate_rules(&self) {
        self.rules.write().clear();
    }

    /// The sibling and parent rules that apply when searching or showing
    /// tags in `services`: each service's own rule sources, merged.
    pub fn rules_for(&self, read: &ReadTxn, services: &[ServiceId]) -> Result<Arc<DisplayRules>> {
        let mut key = services.to_vec();
        key.sort();
        key.dedup();
        if let Some(r) = self.rules.read().get(&key) {
            return Ok(Arc::clone(r));
        }
        let mut sources: Vec<ServiceId> = Vec::new();
        for s in &key {
            match read.tag_rule_sources(*s)? {
                Some(list) => sources.extend(list),
                None => sources.push(*s),
            }
        }
        sources.sort();
        sources.dedup();
        let mut siblings = Vec::new();
        let mut parents = Vec::new();
        for s in &sources {
            siblings.extend(read.tag_siblings(*s)?);
            parents.extend(read.tag_parents(*s)?);
        }
        let built = Arc::new(DisplayRules::build(&siblings, &parents));
        let mut rules = self.rules.write();
        if self.may_keep(read) {
            rules.insert(key, Arc::clone(&built));
        }
        Ok(built)
    }

    /// What files with these storage tags display in `services`.
    pub fn display_tags(&self, services: &[ServiceId], storage: &[TagId]) -> Result<Vec<TagId>> {
        let read = self.store.read()?;
        let rules = self.rules_for(&read, services)?;
        Ok(rules.display(storage))
    }

    /// Cheaper than [`Index::invalidate`] when only mappings changed and no
    /// new tag strings were interned.
    pub fn invalidate_bitmaps(&self) {
        self.bitmaps.write().clear();
    }

    pub fn tag_index(&self) -> Result<Arc<TagIndex>> {
        if let Some(t) = self.tags.read().as_ref() {
            return Ok(Arc::clone(t));
        }
        let read = self.store.read()?;
        let built = Arc::new(TagIndex::build(read.all_tags()?)?);
        let mut tags = self.tags.write();
        if self.may_keep(&read) {
            *tags = Some(Arc::clone(&built));
        }
        Ok(built)
    }

    pub fn tag_bitmap(
        &self,
        read: &ReadTxn,
        service: ServiceId,
        tag: TagId,
    ) -> Result<Arc<RoaringBitmap>> {
        if let Some(bm) = self.bitmaps.read().get(&(service, tag)) {
            return Ok(Arc::clone(bm));
        }
        let bm = Arc::new(read.tag_bitmap(service, tag)?);
        let mut bitmaps = self.bitmaps.write();
        if self.may_keep(read) {
            bitmaps.insert((service, tag), Arc::clone(&bm));
        }
        Ok(bm)
    }

    /// The tag services a query covers: one, or all of them.
    fn tag_services(&self, read: &ReadTxn, domain: Option<ServiceId>) -> Result<Vec<ServiceId>> {
        Ok(match domain {
            Some(s) => vec![s],
            None => read
                .services()?
                .into_iter()
                .filter(|s| s.kind.is_tag_domain())
                .map(|s| s.id)
                .collect(),
        })
    }

    /// Files carrying `tag` in any of `services`.
    fn tag_bitmap_in(
        &self,
        read: &ReadTxn,
        services: &[ServiceId],
        tag: TagId,
    ) -> Result<RoaringBitmap> {
        if services.len() == 1 {
            return Ok((*self.tag_bitmap(read, services[0], tag)?).clone());
        }
        let mut bm = RoaringBitmap::new();
        for s in services {
            bm |= &*self.tag_bitmap(read, *s, tag)?;
        }
        Ok(bm)
    }

    pub fn search(&self, query: &Query) -> Result<RoaringBitmap> {
        let domain = self.store.read()?.domain_bitmap(query.file_domain)?;
        self.search_in(query, domain)
    }

    /// [`Self::search`] among these files instead of the query's file domain.
    pub fn search_in(&self, query: &Query, domain: RoaringBitmap) -> Result<RoaringBitmap> {
        let read = self.store.read()?;
        let services = self.tag_services(&read, query.tag_domain)?;
        let rules = self.rules_for(&read, &services)?;
        let mut result = domain.clone();
        for p in &query.predicates {
            if result.is_empty() {
                break;
            }
            match p {
                Predicate::Not(inner) => {
                    let excluded = self.eval(&read, &services, &rules, &domain, inner)?;
                    result -= &excluded;
                }
                other => {
                    let included = self.eval(&read, &services, &rules, &domain, other)?;
                    result &= &included;
                }
            }
        }
        Ok(result)
    }

    fn eval(
        &self,
        read: &ReadTxn,
        services: &[ServiceId],
        rules: &DisplayRules,
        domain: &RoaringBitmap,
        p: &Predicate,
    ) -> Result<RoaringBitmap> {
        Ok(match p {
            Predicate::Tag(tag) => {
                // Either spelling: `male_focus` and `male focus` are one tag
                // to whoever searches, whichever way it was stored.
                let mut ids = Vec::new();
                for t in spellings(tag) {
                    if let Some(id) = read.tag_id(&t)?
                        && !ids.contains(&id)
                    {
                        ids.push(id);
                    }
                }
                if ids.is_empty() {
                    RoaringBitmap::new()
                } else {
                    self.union_tags(read, services, rules, &ids)?
                }
            }
            Predicate::Namespace(ns) => {
                let ids = self.tag_index()?.with_namespace(ns);
                self.union_tags(read, services, rules, &ids)?
            }
            Predicate::Wildcard(pattern) => {
                let ids = self.tag_index()?.glob(pattern);
                self.union_tags(read, services, rules, &ids)?
            }
            Predicate::Not(inner) => {
                let mut bm = domain.clone();
                bm -= &self.eval(read, services, rules, domain, inner)?;
                bm
            }
            Predicate::And(parts) => {
                let mut bm = domain.clone();
                for part in parts {
                    bm &= &self.eval(read, services, rules, domain, part)?;
                    if bm.is_empty() {
                        break;
                    }
                }
                bm
            }
            Predicate::Or(parts) => {
                let mut bm = RoaringBitmap::new();
                for part in parts {
                    bm |= &self.eval(read, services, rules, domain, part)?;
                }
                bm
            }
            Predicate::System(sys) => {
                let mut bm = self.eval_system(read, domain, sys)?;
                bm &= domain;
                bm
            }
        })
    }

    /// Files carrying any of `ids` as displayed: each id widens to its
    /// sibling group and the groups of its descendants.
    fn union_tags(
        &self,
        read: &ReadTxn,
        services: &[ServiceId],
        rules: &DisplayRules,
        ids: &[TagId],
    ) -> Result<RoaringBitmap> {
        let mut bm = RoaringBitmap::new();
        let mut done: Vec<TagId> = Vec::new();
        for id in ids {
            let expanded = if rules.is_empty() { vec![*id] } else { rules.search_expansion(*id) };
            for e in expanded {
                if done.contains(&e) {
                    continue;
                }
                done.push(e);
                bm |= self.tag_bitmap_in(read, services, e)?;
            }
        }
        Ok(bm)
    }

    fn eval_system(
        &self,
        read: &ReadTxn,
        domain: &RoaringBitmap,
        sys: &SystemPredicate,
    ) -> Result<RoaringBitmap> {
        Ok(match sys {
            SystemPredicate::Mime(mimes) => {
                let mut bm = RoaringBitmap::new();
                for m in mimes {
                    bm |= read.mime_bitmap(*m)?;
                }
                bm
            }
            SystemPredicate::Inbox => read.inbox_bitmap()?,
            SystemPredicate::Archive => {
                let mut bm = domain.clone();
                bm -= read.inbox_bitmap()?;
                bm
            }
            SystemPredicate::HasAudio(true) => read.flag_bitmap(FLAG_HAS_AUDIO)?,
            SystemPredicate::HasAudio(false) => read.flag_bitmap(FLAG_NO_AUDIO)?,
            SystemPredicate::Range { field, min, max } => read.range_bitmap(*field, *min, *max)?,
            SystemPredicate::Everything => domain.clone(),
        })
    }

    /// Tags matching `prefix`, with counts in `service` (or across all tag
    /// services with `None`), most common first.
    pub fn autocomplete(
        &self,
        service: Option<ServiceId>,
        prefix: &str,
        limit: usize,
        display: bool,
    ) -> Result<Vec<AutocompleteEntry>> {
        self.autocomplete_excluding(service, prefix, limit, display, None, None)
    }

    /// Autocomplete whose counts leave out the files in `exclude` (a
    /// caller's hidden files); a tag only hidden files carry is not offered.
    /// With `within`, only those files count at all: a tag is not offered
    /// on the strength of files that are in no file domain (tags known for
    /// files that were never here, or are gone), which no rule can hide.
    pub fn autocomplete_excluding(
        &self,
        service: Option<ServiceId>,
        prefix: &str,
        limit: usize,
        display: bool,
        exclude: Option<&RoaringBitmap>,
        within: Option<&RoaringBitmap>,
    ) -> Result<Vec<AutocompleteEntry>> {
        let read = self.store.read()?;
        let services = self.tag_services(&read, service)?;
        let tags = self.tag_index()?;
        let rules = if display { Some(self.rules_for(&read, &services)?) } else { None };
        let visible_len = |bm: &RoaringBitmap| match (within, exclude) {
            (Some(w), Some(x)) => {
                let mut seen = bm & w;
                seen -= x;
                seen.len()
            }
            (Some(w), None) => bm.intersection_len(w),
            (None, Some(x)) => bm.len() - bm.intersection_len(x),
            (None, None) => bm.len(),
        };
        let mut entries = Vec::new();
        let mut seen: Vec<TagId> = Vec::new();
        for (name, id) in tags.autocomplete(prefix) {
            // Displayed: a sibling shows as its ideal, counted as the group.
            let (id, count) = match &rules {
                Some(r) if !r.is_empty() => {
                    let ideal = r.ideal_of(id);
                    if seen.contains(&ideal) {
                        continue;
                    }
                    seen.push(ideal);
                    (ideal, visible_len(&self.union_tags(&read, &services, r, &[ideal])?))
                }
                _ => (id, visible_len(&self.tag_bitmap_in(&read, &services, id)?)),
            };
            if count == 0 {
                continue;
            }
            let tag = match read.tag(id)? {
                Some(t) => t,
                None => Tag::parse(&name).map_err(StoreError::from)?,
            };
            entries.push(AutocompleteEntry { tag, id, count });
        }
        entries.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tag.cmp(&b.tag)));
        entries.truncate(limit);
        Ok(entries)
    }

    /// The tags carried by a set of files, with how many of those files carry
    /// each, most common first. This is the Hydrus client's left-hand tag
    /// list for a page or a selection.
    pub fn tag_summary(
        &self,
        service: Option<ServiceId>,
        files: &[FileId],
        limit: usize,
        display: bool,
    ) -> Result<Vec<AutocompleteEntry>> {
        let read = self.store.read()?;
        let services = self.tag_services(&read, service)?;
        let rules = if display { Some(self.rules_for(&read, &services)?) } else { None };
        let mut counts: HashMap<TagId, u64> = HashMap::new();
        for file in files {
            // A file counts once per tag even if several services carry it.
            let mut storage: Vec<TagId> = Vec::new();
            for s in &services {
                for t in read.file_tags(*s, *file)? {
                    if !storage.contains(&t) {
                        storage.push(t);
                    }
                }
            }
            let shown = match &rules {
                Some(r) if !r.is_empty() => r.display(&storage),
                _ => storage,
            };
            for t in shown {
                *counts.entry(t).or_default() += 1;
            }
        }
        let mut entries = Vec::with_capacity(counts.len());
        for (id, count) in counts {
            if let Some(tag) = read.tag(id)? {
                entries.push(AutocompleteEntry { tag, id, count });
            }
        }
        entries.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tag.cmp(&b.tag)));
        entries.truncate(limit);
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyrust_core::{FileMeta, MappingChange, MappingOp, Mime, Sha256, now_ms};

    fn meta(seed: u8, mime: Mime) -> FileMeta {
        FileMeta {
            sha256: Sha256([seed; 32]),
            md5: None,
            sha1: None,
            blake3: None,
            size: seed as u64 * 1000,
            mime,
            width: Some(100 * seed as u32),
            height: Some(100),
            duration_ms: if mime.is_video() { Some(7_000) } else { None },
            num_frames: None,
            has_audio: if mime.is_video() { Some(true) } else { None },
            import_time_ms: now_ms(),
            modified_time_ms: None,
        }
    }

    /// Three files; "my tags" (service 3) and "downloader tags" (service 4)
    /// each carry some tags, like a migrated Hydrus library.
    fn fixture() -> (
        Arc<Store>,
        ServiceId,
        ServiceId,
        ServiceId,
        tempfile::TempDir,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::create(dir.path().join("t.redb")).unwrap());
        let (files, mine, downloader) = {
            let r = store.read().unwrap();
            let s = r.services().unwrap();
            (s[0].id, s[2].id, s[3].id)
        };
        let mut w = store.write().unwrap();
        let f1 = w.add_file(meta(1, Mime::ImageJpeg)).unwrap().id();
        let f2 = w.add_file(meta(2, Mime::ImagePng)).unwrap().id();
        let f3 = w.add_file(meta(3, Mime::VideoMp4)).unwrap().id();
        w.set_domain_membership(files, &[(f1, 1), (f2, 1), (f3, 1)], true)
            .unwrap();
        w.set_inbox(&[f1, f2], true).unwrap();
        let mut changes = Vec::new();
        for (service, file, names) in [
            (mine, f1, vec!["species:cat", "red", "creator:alice"]),
            (mine, f2, vec!["red"]),
            (downloader, f2, vec!["species:dog", "red"]),
            (downloader, f3, vec!["species:cat", "blue"]),
        ] {
            for n in names {
                let tag = w.intern_tag(&Tag::parse(n).unwrap()).unwrap();
                changes.push(MappingChange {
                    service,
                    tag,
                    file,
                    op: MappingOp::Add,
                });
            }
        }
        w.apply_mappings(&changes, now_ms()).unwrap();
        w.commit().unwrap();
        (store, files, mine, downloader, dir)
    }

    fn run(index: &Index, files: ServiceId, tags: Option<ServiceId>, terms: &[&str]) -> Vec<u32> {
        let q = Query {
            file_domain: files,
            tag_domain: tags,
            predicates: parse_terms(terms).unwrap(),
        };
        index.search(&q).unwrap().iter().collect()
    }

    #[test]
    fn all_known_tags_unions_every_service() {
        let (store, files, mine, downloader, _dir) = fixture();
        let index = Index::new(store);
        assert_eq!(run(&index, files, None, &["species:cat"]), vec![1, 3]);
        assert_eq!(run(&index, files, Some(mine), &["species:cat"]), vec![1]);
        assert_eq!(
            run(&index, files, Some(downloader), &["species:cat"]),
            vec![3]
        );
        assert_eq!(run(&index, files, None, &["red"]), vec![1, 2]);
        assert_eq!(run(&index, files, None, &["-red"]), vec![3]);
        assert_eq!(run(&index, files, None, &["species:*"]), vec![1, 2, 3]);
        assert_eq!(run(&index, files, Some(mine), &["species:*"]), vec![1]);
        assert_eq!(run(&index, files, None, &["*at"]), vec![1, 3]);
        assert_eq!(
            run(&index, files, None, &["nonexistent"]),
            Vec::<u32>::new()
        );
    }

    #[test]
    fn system_predicates_use_indexes() {
        let (store, files, _mine, _downloader, _dir) = fixture();
        let index = Index::new(store);
        assert_eq!(
            run(&index, files, None, &["system:filetype=video"]),
            vec![3]
        );
        assert_eq!(
            run(&index, files, None, &["system:filetype=png,jpg", "red"]),
            vec![1, 2]
        );
        assert_eq!(run(&index, files, None, &["system:inbox"]), vec![1, 2]);
        assert_eq!(run(&index, files, None, &["system:archive"]), vec![3]);
        assert_eq!(run(&index, files, None, &["system:size>1500"]), vec![2, 3]);
        assert_eq!(run(&index, files, None, &["system:width<=200"]), vec![1, 2]);
        assert_eq!(run(&index, files, None, &["system:has audio"]), vec![3]);
        assert_eq!(run(&index, files, None, &["system:duration>5s"]), vec![3]);
        assert_eq!(
            run(&index, files, None, &["-system:inbox", "species:cat"]),
            vec![3]
        );
    }

    #[test]
    fn autocomplete_and_summary_count_files_not_mappings() {
        let (store, _files, mine, _downloader, _dir) = fixture();
        let index = Index::new(store);
        // "red" is on f1 and f2 (f2 in two services): 2 files, not 3 mappings.
        let ac = index.autocomplete(None, "re", 10, false).unwrap();
        assert_eq!(ac[0].tag.to_string(), "red");
        assert_eq!(ac[0].count, 2);
        let ac = index.autocomplete(Some(mine), "sp", 10, false).unwrap();
        assert_eq!(ac.len(), 1);
        assert_eq!(ac[0].tag.to_string(), "species:cat");
        // Bare prefix also matches subtags inside namespaces.
        let ac = index.autocomplete(None, "ca", 10, false).unwrap();
        assert_eq!(ac[0].tag.to_string(), "species:cat");
        assert_eq!(ac[0].count, 2);

        let summary = index
            .tag_summary(None, &[FileId::new(1), FileId::new(2), FileId::new(3)], 10, false)
            .unwrap();
        let names: Vec<(String, u64)> = summary
            .iter()
            .map(|e| (e.tag.to_string(), e.count))
            .collect();
        assert_eq!(names[0], ("red".to_string(), 2));
        assert_eq!(names[1], ("species:cat".to_string(), 2));
        assert_eq!(names.len(), 5);
        let only_mine = index
            .tag_summary(Some(mine), &[FileId::new(2)], 10, false)
            .unwrap();
        assert_eq!(only_mine.len(), 1);
    }
}

/// A tag as written, and with its underscores read as spaces or its spaces
/// as underscores, for an exact search that finds it whichever way it was
/// stored.
fn spellings(tag: &Tag) -> Vec<Tag> {
    let s = tag.to_string();
    let mut out = vec![tag.clone()];
    for alt in [s.replace('_', " "), s.replace(' ', "_")] {
        if alt != s
            && let Ok(t) = Tag::parse(&alt)
            && !out.contains(&t)
        {
            out.push(t);
        }
    }
    out
}
