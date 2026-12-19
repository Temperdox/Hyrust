//! Read-only view of the store. Any number may be open at once.

use hyrust_core::{
    AccessKeyRecord, DeletedFileRecord, InviteRecord, SessionRecord, UserRecord, DuplicateGroup, FileId, FileMeta, FileRecord, JobItemRecord, JobLogLine, JobRecord, MappingEvent, Mime, NumericField, PageRecord, Phash, RatingValue, ServiceId, ServiceRecord, Sha256, Tag, TagId,
};
use redb::{ReadTransaction, ReadableTable, ReadableTableMetadata};
use roaring::RoaringBitmap;

use crate::Result;
use crate::tables::decode_json;
use crate::tables::{self, INBOX_KEY, decode, decode_bitmap};

/// What reading one file's record costs, in index entries walked: the
/// choice in [`ReadTxn::ordered_ids_first`] (measured on the NAS,
/// 2026-12-12: about 0.45 µs an index entry).
const DIRECT_READ_COST: u64 = 4;

pub struct ReadTxn {
    txn: ReadTransaction,
    settled_generation: Option<u64>,
}

impl ReadTxn {
    pub(crate) fn new(txn: ReadTransaction, settled_generation: Option<u64>) -> Result<Self> {
        Ok(Self {
            txn,
            settled_generation,
        })
    }

    pub fn settled_generation(&self) -> Option<u64> {
        self.settled_generation
    }

    pub fn meta(&self, key: &str) -> Result<Option<u64>> {
        let t = self.txn.open_table(tables::META)?;
        Ok(t.get(key)?.map(|g| g.value()))
    }

    // Files

    pub fn file_count(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::FILES)?.len()?)
    }

    pub fn file(&self, id: FileId) -> Result<Option<FileRecord>> {
        let t = self.txn.open_table(tables::FILES)?;
        match t.get(id.raw())? {
            Some(g) => {
                let meta: FileMeta = decode(g.value())?;
                Ok(Some(FileRecord::new(id, meta)))
            }
            None => Ok(None),
        }
    }

    pub fn file_id_by_sha256(&self, hash: &Sha256) -> Result<Option<FileId>> {
        let t = self.txn.open_table(tables::SHA256_INDEX)?;
        Ok(t.get(&hash.0)?.map(|g| FileId::new(g.value())))
    }

    pub fn file_by_sha256(&self, hash: &Sha256) -> Result<Option<FileRecord>> {
        match self.file_id_by_sha256(hash)? {
            Some(id) => self.file(id),
            None => Ok(None),
        }
    }

    /// Every file id in the store, in id order.
    pub fn all_file_ids(&self) -> Result<RoaringBitmap> {
        let t = self.txn.open_table(tables::FILES)?;
        let mut bm = RoaringBitmap::new();
        for entry in t.iter()? {
            let (k, _) = entry?;
            bm.insert(k.value());
        }
        Ok(bm)
    }

    /// Every file record, in id order. Intended for whole-library passes.
    pub fn all_files(&self) -> Result<Vec<FileRecord>> {
        let t = self.txn.open_table(tables::FILES)?;
        let mut out = Vec::with_capacity(t.len()? as usize);
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push(FileRecord::new(FileId::new(k.value()), decode(v.value())?));
        }
        Ok(out)
    }

    pub fn phashes(&self, id: FileId) -> Result<Vec<Phash>> {
        let t = self.txn.open_table(tables::PHASHES)?;
        match t.get(id.raw())? {
            Some(g) => {
                let raw: Vec<[u8; 8]> = decode(g.value())?;
                Ok(raw.into_iter().map(Phash).collect())
            }
            None => Ok(Vec::new()),
        }
    }

    /// Every stored perceptual hash with its file. Small enough to hold in
    /// memory for brute-force Hamming search at library scale.
    pub fn all_phashes(&self) -> Result<Vec<(FileId, Phash)>> {
        let t = self.txn.open_table(tables::PHASHES)?;
        let mut out = Vec::with_capacity(t.len()? as usize);
        for entry in t.iter()? {
            let (k, v) = entry?;
            let raw: Vec<[u8; 8]> = decode(v.value())?;
            for p in raw {
                out.push((FileId::new(k.value()), Phash(p)));
            }
        }
        Ok(out)
    }

    /// A file's colour signature (ten bytes), if worked out.
    /// (The table is made by the first one kept: a library from before it
    /// has none, and no schema change, so an older server still opens it.)
    pub fn colour(&self, id: FileId) -> Result<Option<Vec<u8>>> {
        match self.txn.open_table(tables::COLOURS) {
            Ok(t) => Ok(t.get(id.raw())?.map(|g| g.value().to_vec())),
            Err(redb::TableError::TableDoesNotExist(_)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The files whose colour signature is worked out.
    pub fn coloured_ids(&self) -> Result<RoaringBitmap> {
        let t = match self.txn.open_table(tables::COLOURS) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(RoaringBitmap::new()),
            Err(e) => return Err(e.into()),
        };
        let mut bm = RoaringBitmap::new();
        for entry in t.iter()? {
            bm.insert(entry?.0.value());
        }
        Ok(bm)
    }

    pub fn phash_count(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::PHASHES)?.len()?)
    }

    // Inbox and metadata indexes

    pub fn inbox_bitmap(&self) -> Result<RoaringBitmap> {
        let t = self.txn.open_table(tables::INBOX)?;
        match t.get(INBOX_KEY)? {
            Some(g) => decode_bitmap(g.value()),
            None => Ok(RoaringBitmap::new()),
        }
    }

    pub fn mime_bitmap(&self, mime: Mime) -> Result<RoaringBitmap> {
        let t = self.txn.open_table(tables::MIME_BITMAPS)?;
        match t.get(mime.hydrus_id())? {
            Some(g) => decode_bitmap(g.value()),
            None => Ok(RoaringBitmap::new()),
        }
    }

    /// Files per mime id, for statistics.
    /// Every mime with the files of that type, deleted files included.
    pub fn mime_counts(&self) -> Result<Vec<(Mime, RoaringBitmap)>> {
        let t = self.txn.open_table(tables::MIME_BITMAPS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            if let Some(m) = Mime::from_hydrus_id(k.value()) {
                out.push((m, decode_bitmap(v.value())?));
            }
        }
        Ok(out)
    }

    pub fn flag_bitmap(&self, name: &str) -> Result<RoaringBitmap> {
        let t = self.txn.open_table(tables::FLAG_BITMAPS)?;
        match t.get(name)? {
            Some(g) => decode_bitmap(g.value()),
            None => Ok(RoaringBitmap::new()),
        }
    }

    /// Files whose `field` lies in `[min, max]` (both inclusive, both optional).
    pub fn range_bitmap(
        &self,
        field: NumericField,
        min: Option<u64>,
        max: Option<u64>,
    ) -> Result<RoaringBitmap> {
        let t = self.txn.open_table(tables::RANGE_INDEX)?;
        let lo = (field.tag(), min.unwrap_or(0), 0u32);
        let hi = (field.tag(), max.unwrap_or(u64::MAX), u32::MAX);
        let mut bm = RoaringBitmap::new();
        for entry in t.range(lo..=hi)? {
            let (k, _) = entry?;
            let (_, _, file) = k.value();
            bm.insert(file);
        }
        Ok(bm)
    }

    // Tags

    pub fn tag_count(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::TAGS)?.len()?)
    }

    pub fn tag(&self, id: TagId) -> Result<Option<Tag>> {
        let t = self.txn.open_table(tables::TAGS)?;
        match t.get(id.raw())? {
            Some(g) => Ok(Some(Tag::parse(g.value())?)),
            None => Ok(None),
        }
    }

    pub fn tag_id(&self, tag: &Tag) -> Result<Option<TagId>> {
        let t = self.txn.open_table(tables::TAGS_BY_NAME)?;
        let name = tag.to_string();
        Ok(t.get(name.as_str())?.map(|g| TagId::new(g.value())))
    }

    /// All interned tags as (id, cleaned string). Order is by id.
    pub fn all_tags(&self) -> Result<Vec<(TagId, String)>> {
        let t = self.txn.open_table(tables::TAGS)?;
        let mut out = Vec::with_capacity(t.len()? as usize);
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((TagId::new(k.value()), v.value().to_string()));
        }
        Ok(out)
    }

    // Services

    pub fn services(&self) -> Result<Vec<ServiceRecord>> {
        let t = self.txn.open_table(tables::SERVICES)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (_, v) = entry?;
            out.push(decode(v.value())?);
        }
        Ok(out)
    }

    pub fn service(&self, id: ServiceId) -> Result<Option<ServiceRecord>> {
        let t = self.txn.open_table(tables::SERVICES)?;
        match t.get(id.raw())? {
            Some(g) => Ok(Some(decode(g.value())?)),
            None => Ok(None),
        }
    }

    pub fn service_by_name(&self, name: &str) -> Result<Option<ServiceRecord>> {
        let wanted = name.trim().to_lowercase();
        Ok(self
            .services()?
            .into_iter()
            .find(|s| s.name.to_lowercase() == wanted))
    }

    pub fn service_by_key(&self, key: &[u8; 32]) -> Result<Option<ServiceRecord>> {
        Ok(self.services()?.into_iter().find(|s| &s.key == key))
    }

    // Domains and mappings

    pub fn domain_bitmap(&self, service: ServiceId) -> Result<RoaringBitmap> {
        let t = self.txn.open_table(tables::DOMAIN_BITMAPS)?;
        match t.get(service.raw())? {
            Some(g) => decode_bitmap(g.value()),
            None => Ok(RoaringBitmap::new()),
        }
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

    pub fn deletion_count(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::DELETED_FILES)?.len()?)
    }

    /// Every deletion record: (file service it left, file, record).
    pub fn deletion_records(&self) -> Result<Vec<(ServiceId, FileId, DeletedFileRecord)>> {
        let t = self.txn.open_table(tables::DELETED_FILES)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            let (service, file) = k.value();
            out.push((ServiceId::new(service), FileId::new(file), decode(v.value())?));
        }
        Ok(out)
    }

    pub fn tag_bitmap(&self, service: ServiceId, tag: TagId) -> Result<RoaringBitmap> {
        let t = self.txn.open_table(tables::TAG_BITMAPS)?;
        match t.get(&(service.raw(), tag.raw()))? {
            Some(g) => decode_bitmap(g.value()),
            None => Ok(RoaringBitmap::new()),
        }
    }

    /// Files that once carried the tag in this service and had it removed.
    /// Every tag of a service with its file bitmap: current mappings, or the
    /// once-had-and-removed ones with `deleted`.
    pub fn service_tag_bitmaps(
        &self,
        service: ServiceId,
        deleted: bool,
    ) -> Result<Vec<(TagId, RoaringBitmap)>> {
        let mut out = Vec::new();
        let range = (service.raw(), 0u32)..=(service.raw(), u32::MAX);
        if deleted {
            let t = self.txn.open_table(tables::DELETED_TAG_BITMAPS)?;
            for entry in t.range(range)? {
                let (k, v) = entry?;
                out.push((TagId::new(k.value().1), decode_bitmap(v.value())?));
            }
        } else {
            let t = self.txn.open_table(tables::TAG_BITMAPS)?;
            for entry in t.range(range)? {
                let (k, v) = entry?;
                out.push((TagId::new(k.value().1), decode_bitmap(v.value())?));
            }
        }
        Ok(out)
    }

    pub fn deleted_tag_bitmap(&self, service: ServiceId, tag: TagId) -> Result<RoaringBitmap> {
        let t = self.txn.open_table(tables::DELETED_TAG_BITMAPS)?;
        match t.get(&(service.raw(), tag.raw()))? {
            Some(g) => decode_bitmap(g.value()),
            None => Ok(RoaringBitmap::new()),
        }
    }

    /// Cardinality of a tag's bitmap.
    pub fn tag_count_in_service(&self, service: ServiceId, tag: TagId) -> Result<u64> {
        Ok(self.tag_bitmap(service, tag)?.len())
    }

    /// Total current mappings in a tag service (sum of bitmap cardinalities).
    pub fn mapping_count_in_service(&self, service: ServiceId) -> Result<u64> {
        let t = self.txn.open_table(tables::TAG_BITMAPS)?;
        let mut n = 0u64;
        for entry in t.range((service.raw(), 0u32)..=(service.raw(), u32::MAX))? {
            let (_, v) = entry?;
            n += decode_bitmap(v.value())?.len();
        }
        Ok(n)
    }

    /// Sorted tag ids on a file within one tag service.
    pub fn file_tags(&self, service: ServiceId, file: FileId) -> Result<Vec<TagId>> {
        let t = self.txn.open_table(tables::FILE_TAGS)?;
        match t.get(&(service.raw(), file.raw()))? {
            Some(g) => {
                let raw: Vec<u32> = decode(g.value())?;
                Ok(raw.into_iter().map(TagId::new).collect())
            }
            None => Ok(Vec::new()),
        }
    }

    pub fn mappings_log_len(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::MAPPINGS_LOG)?.len()?)
    }

    /// First and last sequence number in the mapping log, if any.
    pub fn mapping_log_bounds(&self) -> Result<Option<(u64, u64)>> {
        let t = self.txn.open_table(tables::MAPPINGS_LOG)?;
        let first = match t.first()? {
            Some((k, _)) => k.value(),
            None => return Ok(None),
        };
        let last = t.last()?.map(|(k, _)| k.value()).unwrap_or(first);
        Ok(Some((first, last)))
    }

    /// Events with `seq >= from_seq`, at most `limit`.
    pub fn mapping_events(&self, from_seq: u64, limit: usize) -> Result<Vec<MappingEvent>> {
        let t = self.txn.open_table(tables::MAPPINGS_LOG)?;
        let mut out = Vec::new();
        for entry in t.range(from_seq..)? {
            if out.len() >= limit {
                break;
            }
            let (_, v) = entry?;
            out.push(decode(v.value())?);
        }
        Ok(out)
    }

    // URLs

    pub fn url_id(&self, url: &str) -> Result<Option<u32>> {
        let t = self.txn.open_table(tables::URL_IDS)?;
        Ok(t.get(url)?.map(|g| g.value()))
    }

    pub fn url_count(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::URL_IDS)?.len()?)
    }

    pub fn file_urls(&self, file: FileId) -> Result<Vec<String>> {
        let ids: Vec<u32> = {
            let t = self.txn.open_table(tables::FILE_URLS)?;
            match t.get(file.raw())? {
                Some(g) => decode(g.value())?,
                None => return Ok(Vec::new()),
            }
        };
        let t = self.txn.open_table(tables::URL_STRINGS)?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(g) = t.get(id)? {
                out.push(g.value().to_string());
            }
        }
        Ok(out)
    }

    /// Number of files that have at least one URL.
    pub fn files_with_urls_count(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::FILE_URLS)?.len()?)
    }

    pub fn files_with_url(&self, url: &str) -> Result<Vec<FileId>> {
        let Some(id) = self.url_id(url)? else {
            return Ok(Vec::new());
        };
        let t = self.txn.open_table(tables::URL_FILES)?;
        match t.get(id)? {
            Some(g) => Ok(decode::<Vec<u32>>(g.value())?
                .into_iter()
                .map(FileId::new)
                .collect()),
            None => Ok(Vec::new()),
        }
    }

    // Notes

    pub fn notes(&self, file: FileId) -> Result<Vec<(String, String)>> {
        let t = self.txn.open_table(tables::NOTES)?;
        match t.get(file.raw())? {
            Some(g) => decode(g.value()),
            None => Ok(Vec::new()),
        }
    }

    /// Number of files that have notes.
    pub fn files_with_notes_count(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::NOTES)?.len()?)
    }

    // Ratings

    pub fn rating(&self, service: ServiceId, file: FileId) -> Result<Option<RatingValue>> {
        let t = self.txn.open_table(tables::RATINGS)?;
        match t.get(&(service.raw(), file.raw()))? {
            Some(g) => Ok(Some(decode(g.value())?)),
            None => Ok(None),
        }
    }

    pub fn rating_count(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::RATINGS)?.len()?)
    }

    // Access keys

    pub fn access_key(&self, key: &[u8; 32]) -> Result<Option<AccessKeyRecord>> {
        let t = self.txn.open_table(tables::ACCESS_KEYS)?;
        match t.get(key)? {
            Some(g) => Ok(Some(decode(g.value())?)),
            None => Ok(None),
        }
    }

    pub fn access_keys(&self) -> Result<Vec<([u8; 32], AccessKeyRecord)>> {
        let t = self.txn.open_table(tables::ACCESS_KEYS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), decode(v.value())?));
        }
        Ok(out)
    }

    // Accounts

    pub fn user(&self, id: u32) -> Result<Option<UserRecord>> {
        let t = self.txn.open_table(tables::USERS)?;
        t.get(id)?.map(|g| decode_json(g.value())).transpose()
    }

    pub fn user_id_by_name(&self, name: &str) -> Result<Option<u32>> {
        let t = self.txn.open_table(tables::USER_NAMES)?;
        Ok(t.get(name.trim().to_lowercase().as_str())?.map(|g| g.value()))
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

    pub fn session(&self, token_hash: &[u8; 32]) -> Result<Option<SessionRecord>> {
        let t = self.txn.open_table(tables::SESSIONS)?;
        t.get(token_hash)?.map(|g| decode_json(g.value())).transpose()
    }

    /// Every session with the hash it is kept under.
    pub fn sessions_keyed(&self) -> Result<Vec<([u8; 32], SessionRecord)>> {
        let t = self.txn.open_table(tables::SESSIONS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), decode_json(v.value())?));
        }
        Ok(out)
    }

    pub fn sessions(&self) -> Result<Vec<SessionRecord>> {
        let t = self.txn.open_table(tables::SESSIONS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            out.push(decode_json(entry?.1.value())?);
        }
        Ok(out)
    }

    pub fn invite(&self, code: &str) -> Result<Option<InviteRecord>> {
        let t = self.txn.open_table(tables::INVITES)?;
        t.get(code)?.map(|g| decode_json(g.value())).transpose()
    }

    pub fn invites(&self) -> Result<Vec<(String, InviteRecord)>> {
        let t = self.txn.open_table(tables::INVITES)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value().to_string(), decode_json(v.value())?));
        }
        Ok(out)
    }

    pub fn file_id_by_md5(&self, hash: &hyrust_core::Md5) -> Result<Option<FileId>> {
        let t = self.txn.open_table(tables::MD5_INDEX)?;
        Ok(t.get(&hash.0)?.map(|g| FileId::new(g.value())))
    }

    // Jobs

    pub fn job(&self, id: u64) -> Result<Option<JobRecord>> {
        let t = self.txn.open_table(tables::JOBS)?;
        match t.get(id)? {
            Some(g) => Ok(Some(decode(g.value())?)),
            None => Ok(None),
        }
    }

    /// Every job, newest first.
    pub fn jobs(&self) -> Result<Vec<JobRecord>> {
        let t = self.txn.open_table(tables::JOBS)?;
        let mut out = Vec::new();
        for entry in t.iter()?.rev() {
            let (_, v) = entry?;
            out.push(decode(v.value())?);
        }
        Ok(out)
    }

    pub fn job_item(&self, job: u64, index: u32) -> Result<Option<JobItemRecord>> {
        let t = self.txn.open_table(tables::JOB_ITEMS)?;
        match t.get((job, index))? {
            Some(g) => Ok(Some(decode(g.value())?)),
            None => Ok(None),
        }
    }

    /// Items from `offset`, at most `limit`, with their indexes.
    pub fn job_items(
        &self,
        job: u64,
        offset: u32,
        limit: usize,
    ) -> Result<Vec<(u32, JobItemRecord)>> {
        let t = self.txn.open_table(tables::JOB_ITEMS)?;
        let mut out = Vec::new();
        for entry in t.range((job, offset)..(job, u32::MAX))?.take(limit) {
            let (k, v) = entry?;
            out.push((k.value().1, decode(v.value())?));
        }
        Ok(out)
    }

    pub fn subscription(&self, id: u64) -> Result<Option<String>> {
        let t = self.txn.open_table(tables::SUBSCRIPTIONS)?;
        Ok(t.get(id)?
            .map(|g| String::from_utf8_lossy(g.value()).into_owned()))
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

    pub fn subscriptions(&self) -> Result<Vec<(u64, String)>> {
        let t = self.txn.open_table(tables::SUBSCRIPTIONS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), String::from_utf8_lossy(v.value()).into_owned()));
        }
        Ok(out)
    }

    pub fn subscription_seen_urls(&self, id: u64) -> Result<Vec<String>> {
        let t = self.txn.open_table(tables::SUBSCRIPTION_SEEN)?;
        let mut out = Vec::new();
        for entry in t.range((id, "")..(id + 1, ""))? {
            let (k, _) = entry?;
            out.push(k.value().1.to_string());
        }
        Ok(out)
    }

    /// Whether a subscription's checks have come across this url.
    pub fn subscription_has_seen(&self, id: u64, url: &str) -> Result<bool> {
        let t = self.txn.open_table(tables::SUBSCRIPTION_SEEN)?;
        Ok(t.get((id, url))?.is_some())
    }

    pub fn subscription_seen_count(&self, id: u64) -> Result<u64> {
        let t = self.txn.open_table(tables::SUBSCRIPTION_SEEN)?;
        Ok(t.range((id, "")..(id + 1, ""))?.count() as u64)
    }

    /// Imported downloader JSON blobs in import order.
    pub fn downloader_imports(&self) -> Result<Vec<(u64, String)>> {
        let t = self.txn.open_table(tables::DOWNLOADER_IMPORTS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), String::from_utf8_lossy(v.value()).into_owned()));
        }
        Ok(out)
    }

    pub fn job_item_payload(&self, job: u64, index: u32) -> Result<Option<String>> {
        let t = self.txn.open_table(tables::JOB_ITEM_PAYLOADS)?;
        Ok(t.get((job, index))?
            .map(|g| String::from_utf8_lossy(g.value()).into_owned()))
    }

    /// Log lines with seq >= `after`, oldest first.
    pub fn job_log(&self, job: u64, after: u32, limit: usize) -> Result<Vec<(u32, JobLogLine)>> {
        let t = self.txn.open_table(tables::JOB_LOG)?;
        let mut out = Vec::new();
        for entry in t.range((job, after)..(job, u32::MAX))?.take(limit) {
            let (k, v) = entry?;
            out.push((k.value().1, decode(v.value())?));
        }
        Ok(out)
    }

    /// The nearest import time strictly newer (or older) than `t` among files
    /// not in `exclude`, with one file that has it.
    pub fn import_time_neighbour(
        &self,
        t: u64,
        newer: bool,
        exclude: &RoaringBitmap,
    ) -> Result<Option<(FileId, u64)>> {
        Ok(self
            .files_by_import_time(if newer { t.saturating_add(1) } else { t.saturating_sub(1) }, newer, exclude)?
            .into_iter()
            .next()
            .filter(|_| if newer { t < u64::MAX } else { t > 0 }))
    }

    /// Files with an import time at or beyond `start`, walking newer
    /// (ascending) or older (descending), skipping `exclude`. Capped so a
    /// caller that stops early never pays for the whole library.
    pub fn files_by_import_time(
        &self,
        start: u64,
        ascending: bool,
        exclude: &RoaringBitmap,
    ) -> Result<Vec<(FileId, u64)>> {
        const CAP: usize = 100_000;
        let tag = NumericField::ImportTime.tag();
        let t = self.txn.open_table(tables::RANGE_INDEX)?;
        let mut out = Vec::new();
        type Entry<'a> = std::result::Result<
            (redb::AccessGuard<'a, (u8, u64, u32)>, redb::AccessGuard<'a, ()>),
            redb::StorageError,
        >;
        let mut push = |entry: Entry<'_>| -> Result<bool> {
            let (k, _) = entry?;
            let (_, v, f) = k.value();
            if !exclude.contains(f) {
                out.push((FileId::new(f), v));
            }
            Ok(out.len() < CAP)
        };
        if ascending {
            for entry in t.range((tag, start, 0u32)..=(tag, u64::MAX, u32::MAX))? {
                if !push(entry)? {
                    break;
                }
            }
        } else {
            for entry in t.range((tag, 0u64, 0u32)..=(tag, start, u32::MAX))?.rev() {
                if !push(entry)? {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// File ids ordered by a numeric field, restricted to `filter`. Files
    /// without a value for the field come last.
    pub fn ordered_ids(
        &self,
        field: NumericField,
        descending: bool,
        filter: &RoaringBitmap,
    ) -> Result<Vec<FileId>> {
        self.ordered_ids_first(field, descending, filter, None)
    }

    /// The first `want` of [`Self::ordered_ids`] (all of them for `None`),
    /// in the same order, without paying for the rest: a page of a search
    /// needs only its own files (the total comes from the match set).
    ///
    /// Two ways, whichever reads less: walk the field's index from the
    /// right end and stop once `want` matches are found (a large match
    /// set fills a page within a few entries), or read each matching
    /// file's value and sort just those (a small match set, whose files
    /// may be spread over the whole index). Before 2026-12-12 every search
    /// walked the whole index and sorted every match, ~18 ms a page on a
    /// 40,000-file library.
    pub fn ordered_ids_first(
        &self,
        field: NumericField,
        descending: bool,
        filter: &RoaringBitmap,
        want: Option<usize>,
    ) -> Result<Vec<FileId>> {
        let matches = filter.len();
        let want = want.map_or(matches as usize, |w| w.min(matches as usize));
        if want == 0 {
            return Ok(Vec::new());
        }
        // index entries walked before `want` matches turn up, if the
        // matches are spread evenly; a file read costs about four of them
        let indexed = self.txn.open_table(tables::FILES)?.len()?.max(1);
        let walk = (want as u64).saturating_mul(indexed) / matches.max(1);
        if matches.saturating_mul(DIRECT_READ_COST) < walk.min(indexed) {
            return self.ordered_ids_direct(field, descending, filter, want);
        }
        self.ordered_ids_walk(field, descending, filter, want)
    }

    /// [`Self::ordered_ids_first`] by walking the field's index from the
    /// right end until `want` matches are found.
    pub(crate) fn ordered_ids_walk(
        &self,
        field: NumericField,
        descending: bool,
        filter: &RoaringBitmap,
        want: usize,
    ) -> Result<Vec<FileId>> {
        if want == 0 {
            return Ok(Vec::new());
        }
        let t = self.txn.open_table(tables::RANGE_INDEX)?;
        let lo = (field.tag(), 0u64, 0u32);
        let hi = (field.tag(), u64::MAX, u32::MAX);
        let mut out: Vec<FileId> = Vec::with_capacity(want);
        let mut seen = RoaringBitmap::new();
        let range = t.range(lo..=hi)?;
        type Entry<'a> = std::result::Result<(redb::AccessGuard<'a, (u8, u64, u32)>, redb::AccessGuard<'a, ()>), redb::StorageError>;
        let mut take = |entry: Entry<'_>| -> Result<bool> {
            let (k, _) = entry?;
            let file = k.value().2;
            if filter.contains(file) && seen.insert(file) {
                out.push(FileId::new(file));
            }
            Ok(out.len() < want)
        };
        if descending {
            for entry in range.rev() {
                if !take(entry)? {
                    break;
                }
            }
        } else {
            for entry in range {
                if !take(entry)? {
                    break;
                }
            }
        }
        if out.len() < want {
            // the index is walked to its end: what has no value comes last
            let mut rest = filter.clone();
            rest -= &seen;
            out.extend(rest.iter().take(want - out.len()).map(FileId::new));
        }
        Ok(out)
    }

    /// [`Self::ordered_ids_first`] by reading each file's value: the
    /// same order as the index walk (value, then id, both turned for
    /// `descending`; files without a value last, by id ascending).
    pub(crate) fn ordered_ids_direct(
        &self,
        field: NumericField,
        descending: bool,
        filter: &RoaringBitmap,
        want: usize,
    ) -> Result<Vec<FileId>> {
        let t = self.txn.open_table(tables::FILES)?;
        let mut valued: Vec<(u64, u32)> = Vec::with_capacity(filter.len() as usize);
        let mut none: Vec<u32> = Vec::new();
        for file in filter.iter() {
            let value = match t.get(file)? {
                Some(g) => field.value_of(&decode::<FileMeta>(g.value())?),
                None => None,
            };
            match value {
                Some(v) => valued.push((v, file)),
                None => none.push(file),
            }
        }
        if descending {
            valued.sort_unstable_by(|a, b| b.cmp(a));
        } else {
            valued.sort_unstable();
        }
        Ok(valued.into_iter().map(|(_, f)| f).chain(none).take(want).map(FileId::new).collect())
    }

    // Duplicates

    // Pages

    pub fn page(&self, id: &str) -> Result<Option<PageRecord>> {
        let t = self.txn.open_table(tables::PAGES)?;
        match t.get(id)? {
            Some(g) => Ok(Some(decode(g.value())?)),
            None => Ok(None),
        }
    }

    /// A table that older libraries may not have yet: None until something
    /// is written to it.
    fn optional_table<K: redb::Key + 'static, V: redb::Value + 'static>(
        &self,
        def: redb::TableDefinition<K, V>,
    ) -> Result<Option<redb::ReadOnlyTable<K, V>>> {
        match self.txn.open_table(def) {
            Ok(t) => Ok(Some(t)),
            Err(redb::TableError::TableDoesNotExist(_)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// A service's sibling rules as (bad, good).
    pub fn tag_siblings(&self, service: ServiceId) -> Result<Vec<(TagId, TagId)>> {
        let Some(t) = self.optional_table(tables::TAG_SIBLINGS)? else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for entry in t.range((service.raw(), 0)..=(service.raw(), u32::MAX))? {
            let (k, v) = entry?;
            out.push((TagId::new(k.value().1), TagId::new(v.value())));
        }
        Ok(out)
    }

    /// A service's parent rules as (child, parent).
    pub fn tag_parents(&self, service: ServiceId) -> Result<Vec<(TagId, TagId)>> {
        let Some(t) = self.optional_table(tables::TAG_PARENTS)? else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for entry in t.range((service.raw(), 0)..=(service.raw(), u32::MAX))? {
            let (k, v) = entry?;
            let parents: Vec<u32> = decode(v.value())?;
            for p in parents {
                out.push((TagId::new(k.value().1), TagId::new(p)));
            }
        }
        Ok(out)
    }

    /// The services whose rules apply to `service`; None means its own.
    pub fn tag_rule_sources(&self, service: ServiceId) -> Result<Option<Vec<ServiceId>>> {
        let Some(t) = self.optional_table(tables::TAG_RULE_SOURCES)? else {
            return Ok(None);
        };
        match t.get(service.raw())? {
            Some(g) => Ok(Some(decode::<Vec<u16>>(g.value())?.into_iter().map(ServiceId::new).collect())),
            None => Ok(None),
        }
    }

    /// What an account keeps under `kind`.
    pub fn user_data(&self, user: u32, kind: &str) -> Result<Option<Vec<u8>>> {
        let t = self.txn.open_table(tables::USER_DATA)?;
        Ok(t.get((user, kind))?.map(|g| g.value().to_vec()))
    }

    /// A file's votes: (up, down).
    pub fn post_score(&self, file: u32) -> Result<(u32, u32)> {
        let t = self.txn.open_table(tables::POST_SCORES)?;
        Ok(t.get(file)?.map(|g| g.value()).unwrap_or((0, 0)))
    }

    pub fn collection(&self, id: u64) -> Result<Option<Vec<u8>>> {
        let t = self.txn.open_table(tables::COLLECTIONS)?;
        Ok(t.get(id)?.map(|g| g.value().to_vec()))
    }

    /// Every collection, oldest first.
    pub fn collections(&self) -> Result<Vec<(u64, Vec<u8>)>> {
        let t = self.txn.open_table(tables::COLLECTIONS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), v.value().to_vec()));
        }
        Ok(out)
    }

    /// Every file the quality scan has looked at, with what it found. A
    /// library made before the scan existed has none.
    pub fn quality_all(&self) -> Result<Vec<(u32, u32)>> {
        let t = match self.txn.open_table(tables::QUALITY) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), v.value()));
        }
        Ok(out)
    }

    /// The newest `limit` audit entries, newest first. A library made
    /// before the log existed has none.
    /// Every game (Nexus) as stored: id and JSON.
    pub fn games(&self) -> Result<Vec<(u64, Vec<u8>)>> {
        let Some(t) = self.optional_table(tables::GAMES)? else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), v.value().to_vec()));
        }
        Ok(out)
    }

    /// Every game deleted from Nexus, as remembered: its old id and JSON.
    pub fn deleted_games(&self) -> Result<Vec<(u64, Vec<u8>)>> {
        let Some(t) = self.optional_table(tables::DELETED_GAMES)? else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), v.value().to_vec()));
        }
        Ok(out)
    }

    /// Every story (Vellum) as stored: id and JSON.
    pub fn stories(&self) -> Result<Vec<(u64, Vec<u8>)>> {
        let Some(t) = self.optional_table(tables::STORIES)? else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), v.value().to_vec()));
        }
        Ok(out)
    }

    /// One chapter's text.
    pub fn story_chapter(&self, story: u64, chapter: u64) -> Result<Option<Vec<u8>>> {
        let Some(t) = self.optional_table(tables::STORY_CHAPTERS)? else {
            return Ok(None);
        };
        Ok(t.get((story, chapter))?.map(|v| v.value().to_vec()))
    }

    /// Every chapter's text a story has, by chapter id.
    pub fn story_chapters(&self, story: u64) -> Result<Vec<(u64, Vec<u8>)>> {
        let Some(t) = self.optional_table(tables::STORY_CHAPTERS)? else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for entry in t.range((story, 0)..=(story, u64::MAX))? {
            let (k, v) = entry?;
            out.push((k.value().1, v.value().to_vec()));
        }
        Ok(out)
    }

    pub fn nexus_tasks(&self) -> Result<Vec<(u64, Vec<u8>)>> {
        let Some(t) = self.optional_table(tables::NEXUS_TASKS)? else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), v.value().to_vec()));
        }
        Ok(out)
    }

    pub fn audit_newest(&self, limit: usize) -> Result<Vec<(u64, Vec<u8>)>> {
        let t = match self.txn.open_table(tables::AUDIT) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for entry in t.iter()?.rev().take(limit) {
            let (k, v) = entry?;
            out.push((k.value(), v.value().to_vec()));
        }
        Ok(out)
    }

    pub fn sub_request(&self, id: u64) -> Result<Option<Vec<u8>>> {
        let t = self.txn.open_table(tables::SUB_REQUESTS)?;
        Ok(t.get(id)?.map(|g| g.value().to_vec()))
    }

    /// Every subscription request, oldest first.
    pub fn sub_requests(&self) -> Result<Vec<(u64, Vec<u8>)>> {
        let t = self.txn.open_table(tables::SUB_REQUESTS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            out.push((k.value(), v.value().to_vec()));
        }
        Ok(out)
    }

    /// A settings document by name, as JSON.
    pub fn setting(&self, name: &str) -> Result<Option<String>> {
        let t = self.txn.open_table(tables::SETTINGS)?;
        Ok(t.get(name)?.map(|g| g.value().to_string()))
    }

    /// Every page in tab order.
    pub fn pages(&self) -> Result<Vec<PageRecord>> {
        let t = self.txn.open_table(tables::PAGES)?;
        let mut out: Vec<PageRecord> = Vec::new();
        for entry in t.iter()? {
            let (_, v) = entry?;
            out.push(decode(v.value())?);
        }
        out.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        Ok(out)
    }

    pub fn duplicate_group_of(&self, file: FileId) -> Result<Option<DuplicateGroup>> {
        let group_id = {
            let t = self.txn.open_table(tables::FILE_DUP_GROUP)?;
            match t.get(file.raw())? {
                Some(g) => g.value(),
                None => return Ok(None),
            }
        };
        let t = self.txn.open_table(tables::DUP_GROUPS)?;
        match t.get(group_id)? {
            Some(g) => Ok(Some(decode(g.value())?)),
            None => Ok(None),
        }
    }

    /// The tags on a file in a service that something other than a person
    /// applied, with who.
    pub fn mapping_actors(&self, service: ServiceId, file: FileId) -> Result<Vec<(TagId, String)>> {
        let t = self.txn.open_table(tables::MAPPING_ACTORS)?;
        let mut out = Vec::new();
        for entry in t.range((service.raw(), file.raw(), 0)..=(service.raw(), file.raw(), u32::MAX))? {
            let (k, v) = entry?;
            out.push((TagId::new(k.value().2), v.value().to_string()));
        }
        Ok(out)
    }

    /// Every mapping with a note of who applied it: (service, file, tag, who).
    pub fn all_mapping_actors(&self) -> Result<Vec<(ServiceId, FileId, TagId, String)>> {
        let t = self.txn.open_table(tables::MAPPING_ACTORS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            let (s, f, tag) = k.value();
            out.push((ServiceId::new(s), FileId::new(f), TagId::new(tag), v.value().to_string()));
        }
        Ok(out)
    }

    pub fn duplicate_group_count(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::DUP_GROUPS)?.len()?)
    }

    /// Every pending pair as (smaller, larger, distance).
    pub fn potential_pairs(&self) -> Result<Vec<(u32, u32, u32)>> {
        let t = self.txn.open_table(tables::POTENTIAL_PAIRS)?;
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, v) = entry?;
            let (a, b) = k.value();
            out.push((a, b, v.value()));
        }
        Ok(out)
    }

    pub fn potential_pair_count(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::POTENTIAL_PAIRS)?.len()?)
    }

    /// The other members of a file's alternates group.
    pub fn alternates_of(&self, file: FileId) -> Result<Vec<u32>> {
        let group = {
            let t = self.txn.open_table(tables::FILE_ALT_GROUP)?;
            match t.get(file.raw())? {
                Some(g) => g.value(),
                None => return Ok(Vec::new()),
            }
        };
        let t = self.txn.open_table(tables::ALT_GROUPS)?;
        let members: Vec<u32> = match t.get(group)? {
            Some(v) => decode(v.value())?,
            None => Vec::new(),
        };
        Ok(members.into_iter().filter(|m| *m != file.raw()).collect())
    }

    pub fn alternate_group_count(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::ALT_GROUPS)?.len()?)
    }

    pub fn is_false_positive(&self, a: u32, b: u32) -> Result<bool> {
        let t = self.txn.open_table(tables::FALSE_POSITIVES)?;
        Ok(t.get((a.min(b), a.max(b)))?.is_some())
    }

    pub fn false_positive_count(&self) -> Result<u64> {
        Ok(self.txn.open_table(tables::FALSE_POSITIVES)?.len()?)
    }

    /// Files decided not related to this one.
    pub fn false_positives_of(&self, file: FileId) -> Result<Vec<u32>> {
        let t = self.txn.open_table(tables::FALSE_POSITIVES)?;
        let f = file.raw();
        let mut out = Vec::new();
        for entry in t.iter()? {
            let (k, _) = entry?;
            let (a, b) = k.value();
            if a == f {
                out.push(b);
            } else if b == f {
                out.push(a);
            }
        }
        Ok(out)
    }
}
