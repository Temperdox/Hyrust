//! The single write transaction.
//!
//! Every mutation keeps the derived bitmaps in step with the canonical tables,
//! so a committed transaction always leaves the index consistent.

use std::collections::{BTreeMap, BTreeSet};

use hyrust_core::{
    AccessKeyRecord, DeletedFileRecord, InviteRecord, SessionRecord, UserRecord, DuplicateGroup, FileId, FileMeta, JobItemRecord, JobItemStatus, JobKind, JobLogLine, JobRecord, JobState, MappingChange, MappingEvent, MappingOp, PageRecord, Permission, Phash, RatingValue, ServiceId, ServiceKind, ServiceRecord, Sha256, Tag, TagId,
};
use redb::{ReadableTable, ReadableTableMetadata, WriteTransaction};
use roaring::RoaringBitmap;

use crate::meta_index::index_file_meta;
use crate::tables::{decode_json, encode_json};
use crate::tables::{self, INBOX_KEY, decode, decode_bitmap, encode, encode_bitmap};
use crate::{Result, modify_bitmap, modify_id_list};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddFileOutcome {
    Added(FileId),
    /// A file with this SHA256 is already known.
    Exists(FileId),
}

impl AddFileOutcome {
    pub fn id(self) -> FileId {
        match self {
            AddFileOutcome::Added(id) | AddFileOutcome::Exists(id) => id,
        }
    }

    pub fn is_new(self) -> bool {
        matches!(self, AddFileOutcome::Added(_))
    }
}

pub struct WriteTxn {
    txn: WriteTransaction,
    generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl WriteTxn {
    pub(crate) fn new(txn: WriteTransaction, generation: std::sync::Arc<std::sync::atomic::AtomicU64>) -> Result<Self> {
        Ok(Self { txn, generation })
    }

    pub fn commit(self) -> Result<()> {
        use std::sync::atomic::Ordering::SeqCst;
        // Odd while the commit is made, even again after (there is one
        // writer at a time): see `Store::generation`.
        self.generation.fetch_add(1, SeqCst);
        let done = self.txn.commit();
        self.generation.fetch_add(1, SeqCst);
        done?;
        Ok(())
    }

    pub fn abort(self) -> Result<()> {
        self.txn.abort()?;
        Ok(())
    }

    /// Allocate `count` consecutive ids from a meta counter, returning the first.
    fn allocate(&self, key: &str, count: u64) -> Result<u64> {
        let mut meta = self.txn.open_table(tables::META)?;
        let current = meta.get(key)?.map(|g| g.value()).unwrap_or(1);
        meta.insert(key, current + count)?;
        Ok(current)
    }

    // Files

    pub fn file_id_by_sha256(&self, hash: &Sha256) -> Result<Option<FileId>> {
        let t = self.txn.open_table(tables::SHA256_INDEX)?;
        Ok(t.get(&hash.0)?.map(|g| FileId::new(g.value())))
    }

    pub fn file_meta(&self, id: FileId) -> Result<Option<FileMeta>> {
        let t = self.txn.open_table(tables::FILES)?;
        match t.get(id.raw())? {
            Some(g) => Ok(Some(decode(g.value())?)),
            None => Ok(None),
        }
    }

    pub fn add_file(&mut self, meta: FileMeta) -> Result<AddFileOutcome> {
        if let Some(existing) = self.file_id_by_sha256(&meta.sha256)? {
            return Ok(AddFileOutcome::Exists(existing));
        }
        let id = FileId::new(self.allocate(tables::META_NEXT_FILE_ID, 1)? as u32);
        {
            let mut files = self.txn.open_table(tables::FILES)?;
            files.insert(id.raw(), encode(&meta)?.as_slice())?;
        }
        {
            let mut idx = self.txn.open_table(tables::SHA256_INDEX)?;
            idx.insert(&meta.sha256.0, id.raw())?;
        }
        if let Some(md5) = &meta.md5 {
            let mut idx = self.txn.open_table(tables::MD5_INDEX)?;
            idx.insert(&md5.0, id.raw())?;
        }
        if let Some(sha1) = &meta.sha1 {
            let mut idx = self.txn.open_table(tables::SHA1_INDEX)?;
            idx.insert(&sha1.0, id.raw())?;
        }
        if let Some(b3) = &meta.blake3 {
            let mut idx = self.txn.open_table(tables::BLAKE3_INDEX)?;
            idx.insert(&b3.0, id.raw())?;
        }
        index_file_meta(&self.txn, id, &meta, true)?;
        Ok(AddFileOutcome::Added(id))
    }

    /// Replace a file's metadata. Hash indexes are not touched; hashes are immutable.
    pub fn update_file_meta(&mut self, id: FileId, meta: &FileMeta) -> Result<()> {
        if let Some(old) = self.file_meta(id)? {
            index_file_meta(&self.txn, id, &old, false)?;
        }
        {
            let mut files = self.txn.open_table(tables::FILES)?;
            files.insert(id.raw(), encode(meta)?.as_slice())?;
        }
        index_file_meta(&self.txn, id, meta, true)
    }

    /// Change a file's import time (arranging), keeping the range index in step.
    pub fn set_import_time(&mut self, id: FileId, import_time_ms: u64) -> Result<bool> {
        let Some(mut meta) = self.file_meta(id)? else {
            return Ok(false);
        };
        if meta.import_time_ms == import_time_ms {
            return Ok(true);
        }
        meta.import_time_ms = import_time_ms;
        self.update_file_meta(id, &meta)?;
        Ok(true)
    }

    /// Keep a file's colour signature (`hyrust_core::colour`).
    pub fn set_colour(&mut self, id: FileId, sig: &[u8]) -> Result<()> {
        self.txn.open_table(tables::COLOURS)?.insert(id.raw(), sig)?;
        Ok(())
    }

    pub fn set_phashes(&mut self, id: FileId, phashes: &[Phash]) -> Result<()> {
        let mut t = self.txn.open_table(tables::PHASHES)?;
        if phashes.is_empty() {
            t.remove(id.raw())?;
        } else {
            let raw: Vec<[u8; 8]> = phashes.iter().map(|p| p.0).collect();
            t.insert(id.raw(), encode(&raw)?.as_slice())?;
        }
        Ok(())
    }

    // Inbox

    pub fn set_inbox(&mut self, files: &[FileId], in_inbox: bool) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let mut t = self.txn.open_table(tables::INBOX)?;
        modify_bitmap!(t, INBOX_KEY, |bm| {
            for f in files {
                if in_inbox {
                    bm.insert(f.raw());
                } else {
                    bm.remove(f.raw());
                }
            }
        });
        Ok(())
    }

    // Tags

    pub fn tag_id(&self, tag: &Tag) -> Result<Option<TagId>> {
        let t = self.txn.open_table(tables::TAGS_BY_NAME)?;
        let name = tag.to_string();
        Ok(t.get(name.as_str())?.map(|g| TagId::new(g.value())))
    }

    /// Return the id for a tag, creating it if needed.
    pub fn intern_tag(&mut self, tag: &Tag) -> Result<TagId> {
        if let Some(id) = self.tag_id(tag)? {
            return Ok(id);
        }
        let id = TagId::new(self.allocate(tables::META_NEXT_TAG_ID, 1)? as u32);
        let name = tag.to_string();
        {
            let mut tags = self.txn.open_table(tables::TAGS)?;
            tags.insert(id.raw(), name.as_str())?;
        }
        {
            let mut by_name = self.txn.open_table(tables::TAGS_BY_NAME)?;
            by_name.insert(name.as_str(), id.raw())?;
        }
        Ok(id)
    }

    // Services

    pub fn add_service(&mut self, kind: ServiceKind, name: &str) -> Result<ServiceId> {
        self.add_service_with_key(kind, name, rand::random())
    }

    /// Create a service with a known key, for example one carried over from
    /// Hydrus so Client API clients keep working.
    pub fn add_service_with_key(
        &mut self,
        kind: ServiceKind,
        name: &str,
        key: [u8; 32],
    ) -> Result<ServiceId> {
        let id = ServiceId::new(self.allocate(tables::META_NEXT_SERVICE_ID, 1)? as u16);
        let record = ServiceRecord {
            id,
            kind,
            name: name.trim().to_string(),
            key,
        };
        let mut t = self.txn.open_table(tables::SERVICES)?;
        t.insert(id.raw(), encode(&record)?.as_slice())?;
        Ok(id)
    }

    pub fn update_service(&mut self, record: &ServiceRecord) -> Result<()> {
        let mut t = self.txn.open_table(tables::SERVICES)?;
        t.insert(record.id.raw(), encode(record)?.as_slice())?;
        Ok(())
    }

    // File domains

    /// Add or remove files from a file domain, updating its bitmap.
    pub fn set_domain_membership(
        &mut self,
        service: ServiceId,
        files: &[(FileId, u64)],
        present: bool,
    ) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let mut bitmap = {
            let t = self.txn.open_table(tables::DOMAIN_BITMAPS)?;
            match t.get(service.raw())? {
                Some(g) => decode_bitmap(g.value())?,
                None => RoaringBitmap::new(),
            }
        };
        {
            let mut t = self.txn.open_table(tables::FILE_DOMAIN)?;
            for &(file, ts) in files {
                if present {
                    t.insert(&(service.raw(), file.raw()), ts)?;
                    bitmap.insert(file.raw());
                } else {
                    t.remove(&(service.raw(), file.raw()))?;
                    bitmap.remove(file.raw());
                }
            }
        }
        let mut t = self.txn.open_table(tables::DOMAIN_BITMAPS)?;
        t.insert(service.raw(), encode_bitmap(&bitmap)?.as_slice())?;
        if present {
            // a discarded file that comes back keeps what it has
            let mut d = self.txn.open_table(tables::DISCARDED)?;
            for &(file, _) in files {
                d.remove(file.raw())?;
            }
        }
        Ok(())
    }

    /// Remember that a file left a domain.
    pub fn record_deletion(
        &mut self,
        service: ServiceId,
        file: FileId,
        rec: &DeletedFileRecord,
    ) -> Result<()> {
        let mut t = self.txn.open_table(tables::DELETED_FILES)?;
        t.insert(&(service.raw(), file.raw()), encode(rec)?.as_slice())?;
        Ok(())
    }

    /// Forget a deletion, for example when a file is restored or re-imported on purpose.
    pub fn clear_deletion(&mut self, service: ServiceId, file: FileId) -> Result<()> {
        let mut t = self.txn.open_table(tables::DELETED_FILES)?;
        t.remove(&(service.raw(), file.raw()))?;
        Ok(())
    }

    /// When a file entered a file domain, if it is a member.
    pub fn domain_membership(&self, service: ServiceId, file: FileId) -> Result<Option<u64>> {
        let t = self.txn.open_table(tables::FILE_DOMAIN)?;
        Ok(t.get(&(service.raw(), file.raw()))?.map(|g| g.value()))
    }

    pub fn deletion_record(
        &self,
        service: ServiceId,
        file: FileId,
    ) -> Result<Option<DeletedFileRecord>> {
        let t = self.txn.open_table(tables::DELETED_FILES)?;
        match t.get(&(service.raw(), file.raw()))? {
            Some(g) => Ok(Some(decode(g.value())?)),
            None => Ok(None),
        }
    }

    /// Move files between two file domains in one step, recording the departure.
    pub fn move_files(
        &mut self,
        from: ServiceId,
        to: ServiceId,
        files: &[FileId],
        timestamp_ms: u64,
        reason: Option<&str>,
    ) -> Result<()> {
        let stamped: Vec<(FileId, u64)> = files.iter().map(|f| (*f, timestamp_ms)).collect();
        let mut original: Vec<Option<u64>> = Vec::with_capacity(files.len());
        {
            let t = self.txn.open_table(tables::FILE_DOMAIN)?;
            for f in files {
                original.push(t.get(&(from.raw(), f.raw()))?.map(|g| g.value()));
            }
        }
        self.set_domain_membership(from, &stamped, false)?;
        self.set_domain_membership(to, &stamped, true)?;
        for (f, orig) in files.iter().zip(original) {
            self.record_deletion(
                from,
                *f,
                &DeletedFileRecord {
                    deleted_at_ms: timestamp_ms,
                    original_import_ms: orig,
                    reason: reason.map(str::to_string),
                },
            )?;
            self.clear_deletion(to, *f)?;
        }
        Ok(())
    }

    // URLs

    pub fn url_id(&self, url: &str) -> Result<Option<u32>> {
        let t = self.txn.open_table(tables::URL_IDS)?;
        Ok(t.get(url)?.map(|g| g.value()))
    }

    pub fn intern_url(&mut self, url: &str) -> Result<u32> {
        if let Some(id) = self.url_id(url)? {
            return Ok(id);
        }
        let id = self.allocate(tables::META_NEXT_URL_ID, 1)? as u32;
        {
            let mut t = self.txn.open_table(tables::URL_IDS)?;
            t.insert(url, id)?;
        }
        {
            let mut t = self.txn.open_table(tables::URL_STRINGS)?;
            t.insert(id, url)?;
        }
        Ok(id)
    }

    pub fn file_url_ids(&self, file: FileId) -> Result<Vec<u32>> {
        let t = self.txn.open_table(tables::FILE_URLS)?;
        Ok(match t.get(file.raw())? {
            Some(g) => decode(g.value())?,
            None => Vec::new(),
        })
    }

    /// Associate URLs with a file (additive).
    pub fn add_file_urls(&mut self, file: FileId, urls: &[u32]) -> Result<()> {
        if urls.is_empty() {
            return Ok(());
        }
        {
            let mut t = self.txn.open_table(tables::FILE_URLS)?;
            modify_id_list!(t, file.raw(), |set| {
                set.extend(urls.iter().copied());
            });
        }
        let mut t = self.txn.open_table(tables::URL_FILES)?;
        for u in urls {
            modify_id_list!(t, *u, |set| {
                set.insert(file.raw());
            });
        }
        Ok(())
    }

    /// Drop URL associations from a file (the reverse of `add_file_urls`).
    pub fn remove_file_urls(&mut self, file: FileId, urls: &[u32]) -> Result<()> {
        if urls.is_empty() {
            return Ok(());
        }
        {
            let mut t = self.txn.open_table(tables::FILE_URLS)?;
            modify_id_list!(t, file.raw(), |set| {
                for u in urls {
                    set.remove(u);
                }
            });
        }
        let mut t = self.txn.open_table(tables::URL_FILES)?;
        for u in urls {
            modify_id_list!(t, *u, |set| {
                set.remove(&file.raw());
            });
        }
        Ok(())
    }

    // Notes

    /// Replace a file's notes. Names are unique per file.
    pub fn set_notes(&mut self, file: FileId, notes: &[(String, String)]) -> Result<()> {
        let mut t = self.txn.open_table(tables::NOTES)?;
        if notes.is_empty() {
            t.remove(file.raw())?;
            return Ok(());
        }
        let mut sorted: Vec<(String, String)> = notes.to_vec();
        sorted.sort();
        sorted.dedup_by(|a, b| a.0 == b.0);
        t.insert(file.raw(), encode(&sorted)?.as_slice())?;
        Ok(())
    }

    // Ratings

    pub fn set_rating(
        &mut self,
        service: ServiceId,
        file: FileId,
        rating: Option<RatingValue>,
    ) -> Result<()> {
        let mut t = self.txn.open_table(tables::RATINGS)?;
        match rating {
            Some(r) => {
                t.insert(&(service.raw(), file.raw()), encode(&r)?.as_slice())?;
            }
            None => {
                t.remove(&(service.raw(), file.raw()))?;
            }
        }
        Ok(())
    }

    // Duplicates

    /// Create a duplicate group. Members already in another group are moved.
    pub fn set_duplicate_group(&mut self, king: FileId, members: &[FileId]) -> Result<u32> {
        let id = self.allocate(tables::META_NEXT_GROUP_ID, 1)? as u32;
        let mut all: BTreeSet<FileId> = members.iter().copied().collect();
        all.insert(king);
        let mut old_groups: Vec<u32> = Vec::new();
        {
            let t = self.txn.open_table(tables::FILE_DUP_GROUP)?;
            for f in &all {
                if let Some(g) = t.get(f.raw())? {
                    old_groups.push(g.value());
                }
            }
        }
        old_groups.sort_unstable();
        old_groups.dedup();
        if !old_groups.is_empty() {
            let mut groups = self.txn.open_table(tables::DUP_GROUPS)?;
            for gid in old_groups {
                let raw = groups.get(gid)?.map(|g| g.value().to_vec());
                if let Some(raw) = raw {
                    let mut prev: DuplicateGroup = decode(&raw)?;
                    prev.members.retain(|m| !all.contains(m));
                    if prev.members.is_empty() {
                        groups.remove(gid)?;
                    } else {
                        if !prev.members.contains(&prev.king) {
                            prev.king = prev.members[0];
                        }
                        groups.insert(gid, encode(&prev)?.as_slice())?;
                    }
                }
            }
        }
        let group = DuplicateGroup {
            id,
            king,
            members: all.iter().copied().collect(),
        };
        {
            let mut t = self.txn.open_table(tables::DUP_GROUPS)?;
            t.insert(id, encode(&group)?.as_slice())?;
        }
        let mut t = self.txn.open_table(tables::FILE_DUP_GROUP)?;
        for f in &all {
            t.insert(f.raw(), id)?;
        }
        Ok(id)
    }

    /// Note files as discarded at `ms`; [`WriteTxn::forget_discarded`]
    /// clears what they leave behind once they have been gone long enough.
    pub fn mark_discarded(&mut self, ids: &[FileId], ms: u64) -> Result<()> {
        let mut t = self.txn.open_table(tables::DISCARDED)?;
        for id in ids {
            t.insert(id.raw(), ms)?;
        }
        Ok(())
    }

    /// Drop files' discard entries (they came back).
    pub fn unmark_discarded(&mut self, ids: &[FileId]) -> Result<()> {
        let mut t = self.txn.open_table(tables::DISCARDED)?;
        for id in ids {
            t.remove(id.raw())?;
        }
        Ok(())
    }

    /// Files discarded before `cutoff_ms`, and when.
    pub fn discarded_before(&self, cutoff_ms: u64) -> Result<Vec<(FileId, u64)>> {
        let t = self.txn.open_table(tables::DISCARDED)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            if v.value() < cutoff_ms {
                out.push((FileId::new(k.value()), v.value()));
            }
        }
        Ok(out)
    }

    /// Whether the file is in any local file domain ("my files", the
    /// trash, another local file service).
    pub fn in_any_file_domain(&self, id: FileId) -> Result<bool> {
        let services: Vec<u16> = {
            let t = self.txn.open_table(tables::SERVICES)?;
            let mut out = Vec::new();
            for entry in t.iter()? {
                let (_, v) = entry?;
                let rec: ServiceRecord = decode(v.value())?;
                if rec.kind.is_file_domain() {
                    out.push(rec.id.raw());
                }
            }
            out
        };
        let t = self.txn.open_table(tables::FILE_DOMAIN)?;
        for svc in services {
            if t.get(&(svc, id.raw()))?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Clear what discarded files left behind, so the database does not
    /// fill with it: their tags in local tag services (taken off through
    /// the mappings log, so the tables derived from it and a rebuild
    /// agree; a tag repository's tags are the repository's and stay),
    /// their notes, every kind of rating, perceptual hashes, colours,
    /// quality, and their place in duplicate and alternate groups and
    /// pairs (each pair table read once for all of them). The file's own
    /// record (hashes, size, type) stays, so ids held elsewhere still
    /// resolve. Their discard entries go.
    pub fn forget_discarded(&mut self, ids: &[FileId], now_ms: u64) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let services: Vec<(ServiceId, ServiceKind)> = {
            let t = self.txn.open_table(tables::SERVICES)?;
            let mut out = Vec::new();
            for entry in t.iter()? {
                let (_, v) = entry?;
                let rec: ServiceRecord = decode(v.value())?;
                out.push((rec.id, rec.kind));
            }
            out
        };
        let mut changes = Vec::new();
        {
            let ft = self.txn.open_table(tables::FILE_TAGS)?;
            for &(svc, kind) in &services {
                if kind != ServiceKind::LocalTags {
                    continue;
                }
                for id in ids {
                    if let Some(v) = ft.get(&(svc.raw(), id.raw()))? {
                        let tags: Vec<u32> = decode(v.value())?;
                        changes.extend(tags.into_iter().map(|t| MappingChange {
                            service: svc,
                            tag: TagId::new(t),
                            file: *id,
                            op: MappingOp::Remove,
                        }));
                    }
                }
            }
        }
        self.apply_mappings_with(&changes, now_ms, false)?;
        {
            let mut ratings = self.txn.open_table(tables::RATINGS)?;
            for &(svc, kind) in &services {
                if kind.is_rating() {
                    for id in ids {
                        ratings.remove(&(svc.raw(), id.raw()))?;
                    }
                }
            }
        }
        for id in ids {
            self.txn.open_table(tables::NOTES)?.remove(id.raw())?;
            self.txn.open_table(tables::PHASHES)?.remove(id.raw())?;
            self.txn.open_table(tables::COLOURS)?.remove(id.raw())?;
            self.txn.open_table(tables::QUALITY)?.remove(id.raw())?;
            let dup_gid = self.txn.open_table(tables::FILE_DUP_GROUP)?.remove(id.raw())?.map(|g| g.value());
            if let Some(gid) = dup_gid {
                let mut groups = self.txn.open_table(tables::DUP_GROUPS)?;
                let raw = groups.get(gid)?.map(|g| g.value().to_vec());
                if let Some(raw) = raw {
                    let mut g: DuplicateGroup = decode(&raw)?;
                    g.members.retain(|m| m != id);
                    if g.members.is_empty() {
                        groups.remove(gid)?;
                    } else {
                        if g.king == *id {
                            g.king = g.members[0];
                        }
                        groups.insert(gid, encode(&g)?.as_slice())?;
                    }
                }
            }
            let alt_aid = self.txn.open_table(tables::FILE_ALT_GROUP)?.remove(id.raw())?.map(|g| g.value());
            if let Some(aid) = alt_aid {
                let mut alts = self.txn.open_table(tables::ALT_GROUPS)?;
                let raw = alts.get(aid)?.map(|g| g.value().to_vec());
                if let Some(raw) = raw {
                    let mut members: Vec<u32> = decode(&raw)?;
                    members.retain(|m| *m != id.raw());
                    if members.is_empty() {
                        alts.remove(aid)?;
                    } else {
                        alts.insert(aid, encode(&members)?.as_slice())?;
                    }
                }
            }
        }
        let gone: std::collections::HashSet<u32> = ids.iter().map(|i| i.raw()).collect();
        {
            let mut pairs = self.txn.open_table(tables::POTENTIAL_PAIRS)?;
            let mut drop = Vec::new();
            for entry in pairs.iter()? {
                let (k, _) = entry?;
                let (a, b) = k.value();
                if gone.contains(&a) || gone.contains(&b) {
                    drop.push((a, b));
                }
            }
            for k in drop {
                pairs.remove(k)?;
            }
        }
        {
            let mut fps = self.txn.open_table(tables::FALSE_POSITIVES)?;
            let mut drop = Vec::new();
            for entry in fps.iter()? {
                let (k, _) = entry?;
                let (a, b) = k.value();
                if gone.contains(&a) || gone.contains(&b) {
                    drop.push((a, b));
                }
            }
            for k in drop {
                fps.remove(k)?;
            }
        }
        let mut t = self.txn.open_table(tables::DISCARDED)?;
        for id in ids {
            t.remove(id.raw())?;
        }
        Ok(())
    }

    /// Record (or forget) who applied mappings: adds by `actor` are noted,
    /// removals clear the note, adds by nobody in particular clear it too.
    pub fn set_mapping_actors(&mut self, changes: &[MappingChange], actor: Option<&str>) -> Result<()> {
        let mut t = self.txn.open_table(tables::MAPPING_ACTORS)?;
        for c in changes {
            let key = (c.service.raw(), c.file.raw(), c.tag.raw());
            match (c.op, actor) {
                (MappingOp::Add, Some(a)) => {
                    t.insert(key, a)?;
                }
                _ => {
                    t.remove(key)?;
                }
            }
        }
        Ok(())
    }

    /// Put files into one duplicate group under `king`, folding in any
    /// groups they already belong to.
    pub fn merge_duplicate_groups(&mut self, king: FileId, files: &[FileId]) -> Result<u32> {
        let mut all: BTreeSet<FileId> = files.iter().copied().collect();
        all.insert(king);
        let mut old: Vec<u32> = Vec::new();
        {
            let t = self.txn.open_table(tables::FILE_DUP_GROUP)?;
            for f in &all.clone() {
                if let Some(g) = t.get(f.raw())? {
                    old.push(g.value());
                }
            }
        }
        old.sort_unstable();
        old.dedup();
        {
            let mut t = self.txn.open_table(tables::DUP_GROUPS)?;
            for g in &old {
                if let Some(v) = t.remove(*g)? {
                    let group: DuplicateGroup = decode(v.value())?;
                    all.extend(group.members);
                }
            }
        }
        let members: Vec<FileId> = all.into_iter().collect();
        self.set_duplicate_group(king, &members)
    }

    /// Drop duplicate groups no file points at any more (left behind when
    /// groups were re-created). Returns how many were dropped.
    pub fn prune_duplicate_groups(&mut self) -> Result<u64> {
        let stale: Vec<u32> = {
            let groups = self.txn.open_table(tables::DUP_GROUPS)?;
            let files = self.txn.open_table(tables::FILE_DUP_GROUP)?;
            let mut stale = Vec::new();
            for entry in groups.iter()? {
                let (k, v) = entry?;
                let id = k.value();
                let group: DuplicateGroup = decode(v.value())?;
                let alive = group.members.iter().any(|m| files.get(m.raw()).ok().flatten().is_some_and(|g| g.value() == id));
                if !alive {
                    stale.push(id);
                }
            }
            stale
        };
        let mut groups = self.txn.open_table(tables::DUP_GROUPS)?;
        for id in &stale {
            groups.remove(*id)?;
        }
        Ok(stale.len() as u64)
    }

    // Potential pairs, alternates and false positives

    /// Record pairs that are not known yet. Returns how many were new.
    pub fn add_potential_pairs(&mut self, pairs: &[(u32, u32, u32)]) -> Result<u64> {
        let mut t = self.txn.open_table(tables::POTENTIAL_PAIRS)?;
        let mut added = 0;
        for &(a, b, d) in pairs {
            if a == b {
                continue;
            }
            let key = (a.min(b), a.max(b));
            if t.get(key)?.is_none() {
                t.insert(key, d)?;
                added += 1;
            }
        }
        Ok(added)
    }

    pub fn remove_potential_pair(&mut self, a: u32, b: u32) -> Result<bool> {
        let mut t = self.txn.open_table(tables::POTENTIAL_PAIRS)?;
        Ok(t.remove((a.min(b), a.max(b)))?.is_some())
    }

    pub fn set_false_positive(&mut self, a: u32, b: u32) -> Result<()> {
        if a == b {
            return Ok(());
        }
        let mut t = self.txn.open_table(tables::FALSE_POSITIVES)?;
        t.insert((a.min(b), a.max(b)), ())?;
        Ok(())
    }

    /// Put files into one alternates group, folding in any groups they
    /// already belong to.
    pub fn merge_alternates(&mut self, files: &[FileId]) -> Result<u32> {
        let mut members: BTreeSet<u32> = files.iter().map(|f| f.raw()).collect();
        let mut old: Vec<u32> = Vec::new();
        {
            let t = self.txn.open_table(tables::FILE_ALT_GROUP)?;
            for f in files {
                if let Some(g) = t.get(f.raw())? {
                    old.push(g.value());
                }
            }
        }
        old.sort_unstable();
        old.dedup();
        {
            let mut t = self.txn.open_table(tables::ALT_GROUPS)?;
            for g in &old {
                if let Some(v) = t.remove(*g)? {
                    let m: Vec<u32> = decode(v.value())?;
                    members.extend(m);
                }
            }
        }
        let id = self.allocate(tables::META_NEXT_ALT_GROUP_ID, 1)? as u32;
        let list: Vec<u32> = members.into_iter().collect();
        {
            let mut t = self.txn.open_table(tables::ALT_GROUPS)?;
            t.insert(id, encode(&list)?.as_slice())?;
        }
        let mut t = self.txn.open_table(tables::FILE_ALT_GROUP)?;
        for f in &list {
            t.insert(*f, id)?;
        }
        Ok(id)
    }

    // Access keys

    /// Create a random access key. Returns the raw key bytes (shown once).
    pub fn create_access_key(
        &mut self,
        name: &str,
        permissions: &[Permission],
        role: hyrust_core::Role,
        now_ms: u64,
    ) -> Result<[u8; 32]> {
        let key: [u8; 32] = rand::random();
        let mut perms: Vec<Permission> = permissions.to_vec();
        perms.sort();
        perms.dedup();
        let rec = AccessKeyRecord {
            name: name.trim().to_string(),
            permissions: perms,
            created_ms: now_ms,
            role,
        };
        let mut t = self.txn.open_table(tables::ACCESS_KEYS)?;
        t.insert(&key, encode(&rec)?.as_slice())?;
        Ok(key)
    }

    pub fn set_access_key_role(&mut self, key: &[u8; 32], role: hyrust_core::Role) -> Result<bool> {
        let mut t = self.txn.open_table(tables::ACCESS_KEYS)?;
        let Some(mut rec) = t.get(key)?.map(|g| decode::<AccessKeyRecord>(g.value())).transpose()? else {
            return Ok(false);
        };
        rec.role = role;
        t.insert(key, encode(&rec)?.as_slice())?;
        Ok(true)
    }

    /// Write a key's record as it is (a key regenerated, its permissions
    /// changed).
    pub fn put_access_key(&mut self, key: &[u8; 32], rec: &AccessKeyRecord) -> Result<()> {
        let mut t = self.txn.open_table(tables::ACCESS_KEYS)?;
        t.insert(key, encode(rec)?.as_slice())?;
        Ok(())
    }

    pub fn revoke_access_key(&mut self, key: &[u8; 32]) -> Result<bool> {
        let mut t = self.txn.open_table(tables::ACCESS_KEYS)?;
        Ok(t.remove(key)?.is_some())
    }

    pub fn access_keys(&self) -> Result<Vec<([u8; 32], AccessKeyRecord)>> {
        use redb::ReadableTable;
        let t = self.txn.open_table(tables::ACCESS_KEYS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), decode(v.value())?));
        }
        Ok(out)
    }

    // Accounts

    pub fn allocate_user_id(&mut self) -> Result<u32> {
        Ok(self.allocate(tables::META_NEXT_USER_ID, 1)? as u32)
    }

    pub fn user(&self, id: u32) -> Result<Option<UserRecord>> {
        let t = self.txn.open_table(tables::USERS)?;
        t.get(id)?.map(|g| decode_json(g.value())).transpose()
    }

    pub fn users(&self) -> Result<Vec<(u32, UserRecord)>> {
        let t = self.txn.open_table(tables::USERS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), decode_json(v.value())?));
        }
        Ok(out)
    }

    pub fn user_id_by_name(&self, name: &str) -> Result<Option<u32>> {
        let t = self.txn.open_table(tables::USER_NAMES)?;
        Ok(t.get(name.trim().to_lowercase().as_str())?.map(|g| g.value()))
    }

    /// Store an account and keep the name index in step (a rename frees
    /// the old name).
    pub fn put_user(&mut self, id: u32, rec: &UserRecord) -> Result<()> {
        let old = self.user(id)?;
        let mut names = self.txn.open_table(tables::USER_NAMES)?;
        if let Some(old) = old {
            names.remove(old.name.to_lowercase().as_str())?;
        }
        names.insert(rec.name.to_lowercase().as_str(), id)?;
        let mut t = self.txn.open_table(tables::USERS)?;
        t.insert(id, encode_json(rec)?.as_slice())?;
        Ok(())
    }

    /// Remove an account, its name and its sessions.
    pub fn delete_user(&mut self, id: u32) -> Result<bool> {
        let Some(old) = self.user(id)? else {
            return Ok(false);
        };
        self.txn.open_table(tables::USER_NAMES)?.remove(old.name.to_lowercase().as_str())?;
        self.txn.open_table(tables::USERS)?.remove(id)?;
        self.delete_sessions_of(id)?;
        Ok(true)
    }

    // What accounts keep

    pub fn user_data(&self, user: u32, kind: &str) -> Result<Option<Vec<u8>>> {
        let t = self.txn.open_table(tables::USER_DATA)?;
        Ok(t.get((user, kind))?.map(|g| g.value().to_vec()))
    }

    /// Store what an account keeps under `kind`; `None` removes it.
    pub fn put_user_data(&mut self, user: u32, kind: &str, bytes: Option<&[u8]>) -> Result<()> {
        let mut t = self.txn.open_table(tables::USER_DATA)?;
        match bytes {
            Some(b) => t.insert((user, kind), b)?,
            None => t.remove((user, kind))?,
        };
        Ok(())
    }

    /// Remove everything an account keeps, returning it by kind.
    pub fn take_user_data(&mut self, user: u32) -> Result<Vec<(String, Vec<u8>)>> {
        let mut t = self.txn.open_table(tables::USER_DATA)?;
        let mut out = Vec::new();
        for entry in t.range((user, "")..(user + 1, ""))? {
            let (k, v) = entry?;
            out.push((k.value().1.to_string(), v.value().to_vec()));
        }
        for (kind, _) in &out {
            t.remove((user, kind.as_str()))?;
        }
        Ok(out)
    }

    pub fn post_score(&self, file: u32) -> Result<(u32, u32)> {
        let t = self.txn.open_table(tables::POST_SCORES)?;
        Ok(t.get(file)?.map(|g| g.value()).unwrap_or((0, 0)))
    }

    /// Set a file's votes; (0, 0) removes the row.
    pub fn put_post_score(&mut self, file: u32, score: (u32, u32)) -> Result<()> {
        let mut t = self.txn.open_table(tables::POST_SCORES)?;
        if score == (0, 0) {
            t.remove(file)?;
        } else {
            t.insert(file, score)?;
        }
        Ok(())
    }

    pub fn allocate_collection_id(&mut self) -> Result<u64> {
        self.allocate(tables::META_NEXT_COLLECTION_ID, 1)
    }

    pub fn collection(&self, id: u64) -> Result<Option<Vec<u8>>> {
        let t = self.txn.open_table(tables::COLLECTIONS)?;
        Ok(t.get(id)?.map(|g| g.value().to_vec()))
    }

    pub fn collections(&self) -> Result<Vec<(u64, Vec<u8>)>> {
        let t = self.txn.open_table(tables::COLLECTIONS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), v.value().to_vec()));
        }
        Ok(out)
    }

    /// Store a collection; `None` removes it.
    pub fn put_collection(&mut self, id: u64, bytes: Option<&[u8]>) -> Result<()> {
        let mut t = self.txn.open_table(tables::COLLECTIONS)?;
        match bytes {
            Some(b) => t.insert(id, b)?,
            None => t.remove(id)?,
        };
        Ok(())
    }

    /// What the quality scan found for a file.
    pub fn set_quality(&mut self, file: u32, found: u32) -> Result<()> {
        self.txn.open_table(tables::QUALITY)?.insert(file, found)?;
        Ok(())
    }

    /// Forget every quality finding, for a scan from the start.
    pub fn clear_quality(&mut self) -> Result<()> {
        self.txn.delete_table(tables::QUALITY)?;
        self.txn.open_table(tables::QUALITY)?;
        Ok(())
    }

    /// Add an entry to the audit log; returns its id.
    pub fn add_audit(&mut self, bytes: &[u8]) -> Result<u64> {
        let id = self.allocate(tables::META_NEXT_AUDIT_ID, 1)?;
        self.txn.open_table(tables::AUDIT)?.insert(id, bytes)?;
        Ok(id)
    }

    pub fn audit(&self, id: u64) -> Result<Option<Vec<u8>>> {
        let t = self.txn.open_table(tables::AUDIT)?;
        Ok(t.get(id)?.map(|g| g.value().to_vec()))
    }

    pub fn put_audit(&mut self, id: u64, bytes: &[u8]) -> Result<()> {
        self.txn.open_table(tables::AUDIT)?.insert(id, bytes)?;
        Ok(())
    }

    pub fn allocate_sub_request_id(&mut self) -> Result<u64> {
        self.allocate(tables::META_NEXT_SUB_REQUEST_ID, 1)
    }

    pub fn sub_request(&self, id: u64) -> Result<Option<Vec<u8>>> {
        let t = self.txn.open_table(tables::SUB_REQUESTS)?;
        Ok(t.get(id)?.map(|g| g.value().to_vec()))
    }

    pub fn sub_requests(&self) -> Result<Vec<(u64, Vec<u8>)>> {
        let t = self.txn.open_table(tables::SUB_REQUESTS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), v.value().to_vec()));
        }
        Ok(out)
    }

    /// Store a subscription request; `None` removes it.
    pub fn put_sub_request(&mut self, id: u64, bytes: Option<&[u8]>) -> Result<()> {
        let mut t = self.txn.open_table(tables::SUB_REQUESTS)?;
        match bytes {
            Some(b) => t.insert(id, b)?,
            None => t.remove(id)?,
        };
        Ok(())
    }

    pub fn session(&self, token_hash: &[u8; 32]) -> Result<Option<SessionRecord>> {
        let t = self.txn.open_table(tables::SESSIONS)?;
        t.get(token_hash)?.map(|g| decode_json(g.value())).transpose()
    }

    pub fn put_session(&mut self, token_hash: &[u8; 32], rec: &SessionRecord) -> Result<()> {
        let mut t = self.txn.open_table(tables::SESSIONS)?;
        t.insert(token_hash, encode_json(rec)?.as_slice())?;
        Ok(())
    }

    pub fn delete_session(&mut self, token_hash: &[u8; 32]) -> Result<bool> {
        Ok(self.txn.open_table(tables::SESSIONS)?.remove(token_hash)?.is_some())
    }

    /// Sign an account out everywhere. Returns how many sessions ended.
    pub fn delete_sessions_of(&mut self, user_id: u32) -> Result<usize> {
        let mut t = self.txn.open_table(tables::SESSIONS)?;
        let mut gone = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            if decode_json::<SessionRecord>(v.value())?.user_id == user_id {
                gone.push(k.value());
            }
        }
        for k in &gone {
            t.remove(k)?;
        }
        Ok(gone.len())
    }

    /// Drop sessions that have expired.
    pub fn delete_expired_sessions(&mut self, now_ms: u64) -> Result<usize> {
        let mut t = self.txn.open_table(tables::SESSIONS)?;
        let mut gone = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            if decode_json::<SessionRecord>(v.value())?.expires_ms <= now_ms {
                gone.push(k.value());
            }
        }
        for k in &gone {
            t.remove(k)?;
        }
        Ok(gone.len())
    }

    pub fn invite(&self, code: &str) -> Result<Option<InviteRecord>> {
        let t = self.txn.open_table(tables::INVITES)?;
        t.get(code)?.map(|g| decode_json(g.value())).transpose()
    }

    pub fn put_invite(&mut self, code: &str, rec: &InviteRecord) -> Result<()> {
        let mut t = self.txn.open_table(tables::INVITES)?;
        t.insert(code, encode_json(rec)?.as_slice())?;
        Ok(())
    }

    pub fn delete_invite(&mut self, code: &str) -> Result<bool> {
        Ok(self.txn.open_table(tables::INVITES)?.remove(code)?.is_some())
    }

    // Jobs

    /// Queue a job with one pending item per source. Returns the job id.
    pub fn create_job(
        &mut self,
        kind: JobKind,
        name: &str,
        params: &str,
        sources: &[String],
        now_ms: u64,
    ) -> Result<u64> {
        let id = self.allocate(tables::META_NEXT_JOB_ID, 1)?;
        let rec = JobRecord {
            id,
            kind,
            name: name.to_string(),
            params: params.to_string(),
            state: JobState::Queued,
            created_ms: now_ms,
            updated_ms: now_ms,
            total: sources.len() as u32,
            done: 0,
            skipped: 0,
            failed: 0,
            files: 0,
            error: None,
        };
        {
            let mut t = self.txn.open_table(tables::JOBS)?;
            t.insert(id, encode(&rec)?.as_slice())?;
        }
        let mut items = self.txn.open_table(tables::JOB_ITEMS)?;
        for (i, source) in sources.iter().enumerate() {
            let item = JobItemRecord {
                source: source.clone(),
                status: JobItemStatus::Pending,
                note: String::new(),
                file_id: None,
                attempts: 0,
                updated_ms: now_ms,
            };
            items.insert((id, i as u32), encode(&item)?.as_slice())?;
        }
        Ok(id)
    }

    pub fn job(&self, id: u64) -> Result<Option<JobRecord>> {
        let t = self.txn.open_table(tables::JOBS)?;
        match t.get(id)? {
            Some(g) => Ok(Some(decode(g.value())?)),
            None => Ok(None),
        }
    }

    pub fn job_item(&self, job: u64, index: u32) -> Result<Option<JobItemRecord>> {
        let t = self.txn.open_table(tables::JOB_ITEMS)?;
        match t.get((job, index))? {
            Some(g) => Ok(Some(decode(g.value())?)),
            None => Ok(None),
        }
    }

    // Pages

    pub fn page(&self, id: &str) -> Result<Option<PageRecord>> {
        let t = self.txn.open_table(tables::PAGES)?;
        match t.get(id)? {
            Some(g) => Ok(Some(decode(g.value())?)),
            None => Ok(None),
        }
    }

    pub fn put_page(&mut self, rec: &PageRecord) -> Result<()> {
        let mut t = self.txn.open_table(tables::PAGES)?;
        t.insert(rec.id.as_str(), encode(rec)?.as_slice())?;
        Ok(())
    }

    pub fn delete_page(&mut self, id: &str) -> Result<bool> {
        let mut t = self.txn.open_table(tables::PAGES)?;
        Ok(t.remove(id)?.is_some())
    }

    pub fn setting(&self, name: &str) -> Result<Option<String>> {
        let t = self.txn.open_table(tables::SETTINGS)?;
        Ok(t.get(name)?.map(|g| g.value().to_string()))
    }

    /// Replace a service's sibling rules.
    pub fn set_tag_siblings(&mut self, service: ServiceId, rules: &[(TagId, TagId)]) -> Result<()> {
        let mut t = self.txn.open_table(tables::TAG_SIBLINGS)?;
        let old: Vec<(u16, u32)> = t
            .range((service.raw(), 0)..=(service.raw(), u32::MAX))?
            .map(|e| e.map(|(k, _)| k.value()))
            .collect::<std::result::Result<_, _>>()?;
        for k in old {
            t.remove(&k)?;
        }
        for (bad, good) in rules {
            t.insert(&(service.raw(), bad.raw()), good.raw())?;
        }
        Ok(())
    }

    /// Replace a service's parent rules.
    pub fn set_tag_parents(&mut self, service: ServiceId, rules: &[(TagId, TagId)]) -> Result<()> {
        let mut t = self.txn.open_table(tables::TAG_PARENTS)?;
        let old: Vec<(u16, u32)> = t
            .range((service.raw(), 0)..=(service.raw(), u32::MAX))?
            .map(|e| e.map(|(k, _)| k.value()))
            .collect::<std::result::Result<_, _>>()?;
        for k in old {
            t.remove(&k)?;
        }
        let mut by_child: std::collections::BTreeMap<u32, Vec<u32>> = std::collections::BTreeMap::new();
        for (child, parent) in rules {
            let v = by_child.entry(child.raw()).or_default();
            if !v.contains(&parent.raw()) {
                v.push(parent.raw());
            }
        }
        for (child, parents) in by_child {
            t.insert(&(service.raw(), child), encode(&parents)?.as_slice())?;
        }
        Ok(())
    }

    /// Which services' rules apply to `service`. Empty resets to its own.
    pub fn set_tag_rule_sources(&mut self, service: ServiceId, sources: &[ServiceId]) -> Result<()> {
        let mut t = self.txn.open_table(tables::TAG_RULE_SOURCES)?;
        if sources.is_empty() {
            t.remove(service.raw())?;
        } else {
            let v: Vec<u16> = sources.iter().map(|s| s.raw()).collect();
            t.insert(service.raw(), encode(&v)?.as_slice())?;
        }
        Ok(())
    }

    pub fn put_setting(&mut self, name: &str, json: &str) -> Result<()> {
        let mut t = self.txn.open_table(tables::SETTINGS)?;
        t.insert(name, json)?;
        Ok(())
    }

    pub fn put_job(&mut self, rec: &JobRecord) -> Result<()> {
        let mut t = self.txn.open_table(tables::JOBS)?;
        t.insert(rec.id, encode(rec)?.as_slice())?;
        Ok(())
    }

    pub fn put_job_item(&mut self, job: u64, index: u32, item: &JobItemRecord) -> Result<()> {
        let mut t = self.txn.open_table(tables::JOB_ITEMS)?;
        t.insert((job, index), encode(item)?.as_slice())?;
        Ok(())
    }

    /// Add items to an existing job, with optional payloads. Returns the
    /// updated record (total grows by the number of items).
    pub fn append_job_items(
        &mut self,
        job: u64,
        sources: &[(String, Option<String>)],
        now_ms: u64,
    ) -> Result<Option<JobRecord>> {
        let Some(mut rec) = self.job(job)? else {
            return Ok(None);
        };
        {
            let mut items = self.txn.open_table(tables::JOB_ITEMS)?;
            let mut payloads = self.txn.open_table(tables::JOB_ITEM_PAYLOADS)?;
            for (source, payload) in sources {
                let index = rec.total;
                let item = JobItemRecord {
                    source: source.clone(),
                    status: JobItemStatus::Pending,
                    note: String::new(),
                    file_id: None,
                    attempts: 0,
                    updated_ms: now_ms,
                };
                items.insert((job, index), encode(&item)?.as_slice())?;
                if let Some(p) = payload {
                    payloads.insert((job, index), p.as_bytes())?;
                }
                rec.total += 1;
            }
        }
        rec.updated_ms = now_ms;
        self.put_job(&rec)?;
        Ok(Some(rec))
    }

    pub fn job_item_payload(&self, job: u64, index: u32) -> Result<Option<String>> {
        let t = self.txn.open_table(tables::JOB_ITEM_PAYLOADS)?;
        Ok(t.get((job, index))?
            .map(|g| String::from_utf8_lossy(g.value()).into_owned()))
    }

    // Games (Nexus)

    pub fn allocate_game_id(&mut self) -> Result<u64> {
        self.allocate(tables::META_NEXT_GAME_ID, 1)
    }

    pub fn put_game(&mut self, id: u64, json: &[u8]) -> Result<()> {
        self.txn.open_table(tables::GAMES)?.insert(id, json)?;
        Ok(())
    }

    pub fn delete_game(&mut self, id: u64) -> Result<bool> {
        Ok(self.txn.open_table(tables::GAMES)?.remove(id)?.is_some())
    }

    /// Remember a deleted game (`tables::DELETED_GAMES`).
    pub fn put_deleted_game(&mut self, id: u64, json: &[u8]) -> Result<()> {
        self.txn.open_table(tables::DELETED_GAMES)?.insert(id, json)?;
        Ok(())
    }

    /// Forget that a game was deleted.
    pub fn forget_deleted_game(&mut self, id: u64) -> Result<bool> {
        Ok(self.txn.open_table(tables::DELETED_GAMES)?.remove(id)?.is_some())
    }

    // Stories (Vellum)

    pub fn allocate_story_id(&mut self) -> Result<u64> {
        self.allocate(tables::META_NEXT_STORY_ID, 1)
    }

    pub fn allocate_chapter_id(&mut self) -> Result<u64> {
        self.allocate(tables::META_NEXT_CHAPTER_ID, 1)
    }

    pub fn put_story(&mut self, id: u64, json: &[u8]) -> Result<()> {
        self.txn.open_table(tables::STORIES)?.insert(id, json)?;
        Ok(())
    }

    /// A story and all its chapters' text.
    pub fn delete_story(&mut self, id: u64) -> Result<bool> {
        let existed = self.txn.open_table(tables::STORIES)?.remove(id)?.is_some();
        let mut t = self.txn.open_table(tables::STORY_CHAPTERS)?;
        let keys: Vec<(u64, u64)> = t.range((id, 0)..=(id, u64::MAX))?.map(|e| e.map(|(k, _)| k.value())).collect::<std::result::Result<_, _>>()?;
        for k in keys {
            t.remove(k)?;
        }
        Ok(existed)
    }

    pub fn put_story_chapter(&mut self, story: u64, chapter: u64, html: &[u8]) -> Result<()> {
        self.txn.open_table(tables::STORY_CHAPTERS)?.insert((story, chapter), html)?;
        Ok(())
    }

    pub fn delete_story_chapter(&mut self, story: u64, chapter: u64) -> Result<bool> {
        Ok(self.txn.open_table(tables::STORY_CHAPTERS)?.remove((story, chapter))?.is_some())
    }

    pub fn allocate_nexus_task_id(&mut self) -> Result<u64> {
        self.allocate(tables::META_NEXT_NEXUS_TASK_ID, 1)
    }

    pub fn put_nexus_task(&mut self, id: u64, json: &[u8]) -> Result<()> {
        self.txn.open_table(tables::NEXUS_TASKS)?.insert(id, json)?;
        Ok(())
    }

    pub fn delete_nexus_task(&mut self, id: u64) -> Result<bool> {
        Ok(self.txn.open_table(tables::NEXUS_TASKS)?.remove(id)?.is_some())
    }

    // Subscriptions

    pub fn allocate_subscription_id(&mut self) -> Result<u64> {
        self.allocate(tables::META_NEXT_SUBSCRIPTION_ID, 1)
    }

    // Notices

    pub fn allocate_notice_id(&mut self) -> Result<u64> {
        self.allocate(tables::META_NEXT_NOTICE_ID, 1)
    }

    pub fn put_notice(&mut self, id: u64, json: &str) -> Result<()> {
        let mut t = self.txn.open_table(tables::NOTICES)?;
        t.insert(id, json.as_bytes())?;
        Ok(())
    }

    pub fn notices(&self) -> Result<Vec<(u64, String)>> {
        let t = self.txn.open_table(tables::NOTICES)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), String::from_utf8_lossy(v.value()).into_owned()));
        }
        Ok(out)
    }

    pub fn delete_notice(&mut self, id: u64) -> Result<bool> {
        let mut t = self.txn.open_table(tables::NOTICES)?;
        Ok(t.remove(id)?.is_some())
    }

    pub fn clear_notices(&mut self) -> Result<u64> {
        let mut t = self.txn.open_table(tables::NOTICES)?;
        let n = t.len()?;
        t.retain(|_, _| false)?;
        Ok(n)
    }

    pub fn put_subscription(&mut self, id: u64, json: &str) -> Result<()> {
        let mut t = self.txn.open_table(tables::SUBSCRIPTIONS)?;
        t.insert(id, json.as_bytes())?;
        Ok(())
    }

    pub fn subscription(&self, id: u64) -> Result<Option<String>> {
        let t = self.txn.open_table(tables::SUBSCRIPTIONS)?;
        Ok(t.get(id)?
            .map(|g| String::from_utf8_lossy(g.value()).into_owned()))
    }

    /// Remove a subscription and everything it has seen.
    pub fn delete_subscription(&mut self, id: u64) -> Result<bool> {
        let existed = {
            let mut t = self.txn.open_table(tables::SUBSCRIPTIONS)?;
            t.remove(id)?.is_some()
        };
        let mut seen = self.txn.open_table(tables::SUBSCRIPTION_SEEN)?;
        seen.retain_in((id, "")..(id + 1, ""), |_, _| false)?;
        Ok(existed)
    }

    pub fn mark_subscription_seen(&mut self, id: u64, urls: &[String], now_ms: u64) -> Result<u64> {
        let mut t = self.txn.open_table(tables::SUBSCRIPTION_SEEN)?;
        let mut added = 0;
        for u in urls {
            if t.get((id, u.as_str()))?.is_none() {
                t.insert((id, u.as_str()), now_ms)?;
                added += 1;
            }
        }
        Ok(added)
    }

    // Downloader definitions

    pub fn add_downloader_import(&mut self, json: &str) -> Result<u64> {
        let id = self.allocate(tables::META_NEXT_DOWNLOADER_IMPORT_ID, 1)?;
        let mut t = self.txn.open_table(tables::DOWNLOADER_IMPORTS)?;
        t.insert(id, json.as_bytes())?;
        Ok(id)
    }

    pub fn delete_downloader_import(&mut self, id: u64) -> Result<bool> {
        let mut t = self.txn.open_table(tables::DOWNLOADER_IMPORTS)?;
        Ok(t.remove(id)?.is_some())
    }

    /// Append a log line; returns its sequence number.
    pub fn append_job_log(&mut self, job: u64, line: &JobLogLine) -> Result<u32> {
        let mut t = self.txn.open_table(tables::JOB_LOG)?;
        let next = match t.range((job, 0)..(job, u32::MAX))?.next_back() {
            Some(entry) => entry?.0.value().1 + 1,
            None => 0,
        };
        t.insert((job, next), encode(line)?.as_slice())?;
        Ok(next)
    }

    /// Remove a job with its items and log.
    pub fn delete_job(&mut self, job: u64) -> Result<bool> {
        let existed = {
            let mut t = self.txn.open_table(tables::JOBS)?;
            t.remove(job)?.is_some()
        };
        {
            let mut t = self.txn.open_table(tables::JOB_ITEMS)?;
            t.retain_in((job, 0)..(job, u32::MAX), |_, _| false)?;
        }
        {
            let mut t = self.txn.open_table(tables::JOB_LOG)?;
            t.retain_in((job, 0)..(job, u32::MAX), |_, _| false)?;
        }
        let mut t = self.txn.open_table(tables::JOB_ITEM_PAYLOADS)?;
        t.retain_in((job, 0)..(job, u32::MAX), |_, _| false)?;
        Ok(existed)
    }

    // Mappings

    /// Apply tag changes. Only changes that alter state are logged.
    /// Returns how many events were written.
    pub fn apply_mappings(&mut self, changes: &[MappingChange], timestamp_ms: u64) -> Result<u64> {
        self.apply_mappings_with(changes, timestamp_ms, false)
    }

    /// Like [`WriteTxn::apply_mappings`]. With `skip_previously_deleted`, an
    /// `Add` for a tag the file once had and lost is ignored, which is what a
    /// downloader re-fetching a post should do.
    pub fn apply_mappings_with(
        &mut self,
        changes: &[MappingChange],
        timestamp_ms: u64,
        skip_previously_deleted: bool,
    ) -> Result<u64> {
        if changes.is_empty() {
            return Ok(0);
        }

        // Group by (service, tag) so each bitmap is loaded and stored once.
        let mut by_tag: BTreeMap<(u16, u32), Vec<(FileId, MappingOp)>> = BTreeMap::new();
        for c in changes {
            by_tag
                .entry((c.service.raw(), c.tag.raw()))
                .or_default()
                .push((c.file, c.op));
        }

        let mut effective: Vec<MappingChange> = Vec::new();
        {
            let mut bitmaps = self.txn.open_table(tables::TAG_BITMAPS)?;
            let mut deleted = self.txn.open_table(tables::DELETED_TAG_BITMAPS)?;
            for ((svc, tag), ops) in &by_tag {
                let key = (*svc, *tag);
                let mut bm = match bitmaps.get(&key)? {
                    Some(g) => decode_bitmap(g.value())?,
                    None => RoaringBitmap::new(),
                };
                let mut del = match deleted.get(&key)? {
                    Some(g) => decode_bitmap(g.value())?,
                    None => RoaringBitmap::new(),
                };
                for &(file, op) in ops {
                    let changed = match op {
                        MappingOp::Add => {
                            if skip_previously_deleted && del.contains(file.raw()) {
                                false
                            } else if bm.insert(file.raw()) {
                                del.remove(file.raw());
                                true
                            } else {
                                false
                            }
                        }
                        MappingOp::Remove => {
                            if bm.remove(file.raw()) {
                                del.insert(file.raw());
                                true
                            } else {
                                false
                            }
                        }
                    };
                    if changed {
                        effective.push(MappingChange {
                            service: ServiceId::new(*svc),
                            tag: TagId::new(*tag),
                            file,
                            op,
                        });
                    }
                }
                if bm.is_empty() {
                    bitmaps.remove(&key)?;
                } else {
                    bitmaps.insert(&key, encode_bitmap(&bm)?.as_slice())?;
                }
                if del.is_empty() {
                    deleted.remove(&key)?;
                } else {
                    deleted.insert(&key, encode_bitmap(&del)?.as_slice())?;
                }
            }
        }

        if effective.is_empty() {
            return Ok(0);
        }

        // Per-file tag lists.
        let mut by_file: BTreeMap<(u16, u32), Vec<(TagId, MappingOp)>> = BTreeMap::new();
        for c in &effective {
            by_file
                .entry((c.service.raw(), c.file.raw()))
                .or_default()
                .push((c.tag, c.op));
        }
        {
            let mut file_tags = self.txn.open_table(tables::FILE_TAGS)?;
            for ((svc, file), ops) in &by_file {
                let mut set: BTreeSet<u32> = match file_tags.get(&(*svc, *file))? {
                    Some(g) => decode::<Vec<u32>>(g.value())?.into_iter().collect(),
                    None => BTreeSet::new(),
                };
                for &(tag, op) in ops {
                    match op {
                        MappingOp::Add => set.insert(tag.raw()),
                        MappingOp::Remove => set.remove(&tag.raw()),
                    };
                }
                if set.is_empty() {
                    file_tags.remove(&(*svc, *file))?;
                } else {
                    let v: Vec<u32> = set.into_iter().collect();
                    file_tags.insert(&(*svc, *file), encode(&v)?.as_slice())?;
                }
            }
        }

        self.append_log(&effective, timestamp_ms)
    }

    fn append_log(&mut self, events: &[MappingChange], timestamp_ms: u64) -> Result<u64> {
        let n = events.len() as u64;
        if n == 0 {
            return Ok(0);
        }
        let first_seq = self.allocate(tables::META_NEXT_SEQ, n)?;
        let mut log = self.txn.open_table(tables::MAPPINGS_LOG)?;
        for (i, c) in events.iter().enumerate() {
            let ev = MappingEvent {
                seq: first_seq + i as u64,
                service: c.service,
                tag: c.tag,
                file: c.file,
                op: c.op,
                timestamp_ms,
            };
            log.insert(ev.seq, encode(&ev)?.as_slice())?;
        }
        Ok(n)
    }

    /// Load a large batch of mappings for one service, as a migration does.
    ///
    /// `current` pairs become live mappings, `deleted` pairs become "once had,
    /// then removed" records. Both are sorted and deduplicated in place. Each
    /// tag bitmap and file list is touched once per call, so callers should
    /// pass as many rows as memory allows. Returns the number of log events.
    pub fn bulk_load_mappings(
        &mut self,
        service: ServiceId,
        current: &mut Vec<(TagId, FileId)>,
        deleted: &mut Vec<(TagId, FileId)>,
        timestamp_ms: u64,
    ) -> Result<u64> {
        current.sort_unstable();
        current.dedup();
        deleted.sort_unstable();
        deleted.dedup();

        // Tag bitmaps.
        {
            let mut bitmaps = self.txn.open_table(tables::TAG_BITMAPS)?;
            for run in runs_by_tag(current) {
                let tag = run[0].0;
                modify_bitmap!(bitmaps, &(service.raw(), tag.raw()), |bm| {
                    bm.extend(run.iter().map(|(_, f)| f.raw()));
                });
            }
        }
        {
            let mut del_bitmaps = self.txn.open_table(tables::DELETED_TAG_BITMAPS)?;
            for run in runs_by_tag(deleted) {
                let tag = run[0].0;
                modify_bitmap!(del_bitmaps, &(service.raw(), tag.raw()), |bm| {
                    bm.extend(run.iter().map(|(_, f)| f.raw()));
                });
            }
        }

        // File tag lists.
        {
            let mut by_file: Vec<(FileId, TagId)> = current.iter().map(|(t, f)| (*f, *t)).collect();
            by_file.sort_unstable();
            let mut file_tags = self.txn.open_table(tables::FILE_TAGS)?;
            let mut i = 0;
            while i < by_file.len() {
                let file = by_file[i].0;
                let mut j = i;
                while j < by_file.len() && by_file[j].0 == file {
                    j += 1;
                }
                modify_id_list!(file_tags, &(service.raw(), file.raw()), |set| {
                    set.extend(by_file[i..j].iter().map(|(_, t)| t.raw()));
                });
                i = j;
            }
        }

        // Log: adds for current, removes for deleted.
        let mut events: Vec<MappingChange> = Vec::with_capacity(current.len() + deleted.len());
        events.extend(current.iter().map(|(tag, file)| MappingChange {
            service,
            tag: *tag,
            file: *file,
            op: MappingOp::Add,
        }));
        events.extend(deleted.iter().map(|(tag, file)| MappingChange {
            service,
            tag: *tag,
            file: *file,
            op: MappingOp::Remove,
        }));
        self.append_log(&events, timestamp_ms)
    }
}

/// Split a sorted slice into runs sharing the same tag.
fn runs_by_tag(sorted: &[(TagId, FileId)]) -> impl Iterator<Item = &[(TagId, FileId)]> {
    let mut start = 0usize;
    std::iter::from_fn(move || {
        if start >= sorted.len() {
            return None;
        }
        let tag = sorted[start].0;
        let mut end = start;
        while end < sorted.len() && sorted[end].0 == tag {
            end += 1;
        }
        let run = &sorted[start..end];
        start = end;
        Some(run)
    })
}
