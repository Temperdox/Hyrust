//! Import a Hydrus Network client database.
//!
//! Reads `client.master.db`, `client.mappings.db` and `client.db` with the
//! pure-Rust SQLite reader and writes a Hyrust store. The file store is never
//! copied: Hydrus's `client_files` layout is identical to ours, so the library
//! can adopt it in place and we only verify that the files are there.
//!
//! Nothing here prints tag text, URLs, notes or service names. The report is
//! numbers only, so it is safe to show regardless of the library's content.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use hyrust_core::{
    DeletedFileRecord, FileId, FileMeta, FileStoreLayout, MappingChange, MappingOp, Md5, Mime,
    Phash, RatingValue, ServiceId, ServiceKind, Sha1, Sha256, Tag, TagId, now_ms,
};
use roaring::RoaringBitmap;
use hyrust_sqlite::{Database, TableInfo};
use hyrust_store::{Store, StoreError};
use thiserror::Error;

mod dumps;
mod inspect;

pub use inspect::{FileLocations, HYDRUS_DBS, HydrusInfo, file_locations, inspect, is_hydrus_dir};

#[derive(Debug, Error)]
pub enum MigrateError {
    #[error(transparent)]
    Sqlite(#[from] hyrust_sqlite::SqliteError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("target store already contains {0} files; migrate into a fresh library")]
    TargetNotEmpty(u64),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, MigrateError>;

/// Hydrus service type constants from `HydrusConstants.py`.
pub mod hydrus_service_type {
    pub const TAG_REPOSITORY: i64 = 0;
    pub const FILE_REPOSITORY: i64 = 1;
    pub const LOCAL_FILE_DOMAIN: i64 = 2;
    pub const LOCAL_TAG: i64 = 5;
    pub const LOCAL_RATING_NUMERICAL: i64 = 6;
    pub const LOCAL_RATING_LIKE: i64 = 7;
    pub const LOCAL_FILE_TRASH_DOMAIN: i64 = 14;
    pub const LOCAL_RATING_INCDEC: i64 = 22;
}

fn kind_for(service_type: i64) -> Option<ServiceKind> {
    use hydrus_service_type::*;
    Some(match service_type {
        TAG_REPOSITORY => ServiceKind::TagRepository,
        FILE_REPOSITORY => ServiceKind::FileRepository,
        LOCAL_FILE_DOMAIN => ServiceKind::LocalFiles,
        LOCAL_TAG => ServiceKind::LocalTags,
        LOCAL_RATING_NUMERICAL => ServiceKind::LocalRatingNumerical,
        LOCAL_RATING_LIKE => ServiceKind::LocalRatingLike,
        LOCAL_FILE_TRASH_DOMAIN => ServiceKind::Trash,
        LOCAL_RATING_INCDEC => ServiceKind::LocalRatingIncDec,
        _ => return None,
    })
}

#[derive(Clone, Debug)]
pub struct Options {
    /// Directory holding `client.db`, `client.master.db`, `client.mappings.db`.
    pub db_dir: PathBuf,
    /// Hydrus `client_files` directory to verify against, if available.
    pub client_files: Option<PathBuf>,
    /// Rows per write transaction for file and membership writes.
    pub batch: usize,
    /// Mapping rows per write transaction.
    pub mapping_batch: usize,
    /// Bring an already migrated library up to date instead of filling an
    /// empty one: files new to Hydrus are added, files it deleted or trashed
    /// leave their domains, the inbox and the tag mappings are brought in
    /// line. Only files Hydrus knows are touched, so files imported by
    /// Hyrust itself, access keys, pages, subscriptions and jobs are kept,
    /// and existing files keep their metadata (arranged import times
    /// included). Notes, ratings, urls and perceptual hashes are taken from
    /// Hydrus for every file it knows.
    pub update: bool,
    /// Import the downloader definitions (url classes, parsers, gallery url
    /// generators) from the network domain manager dump. Sites with
    /// built-in definitions keep the built-ins.
    pub downloaders: bool,
    /// Import subscriptions with their queries and seen-url logs.
    pub subscriptions: bool,
    /// Keep each subscription's paused state from Hydrus. Off (the default)
    /// imports every subscription paused, so Hydrus and Hyrust do not both
    /// check the same queries until the user resumes them.
    pub subscriptions_active: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ReportLine {
    pub what: String,
    pub hydrus: u64,
    pub hyrust: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub lines: Vec<ReportLine>,
    pub notes: Vec<String>,
    pub elapsed_ms: u128,
}

impl Report {
    fn line(&mut self, what: impl Into<String>, hydrus: u64, hyrust: u64) {
        self.lines.push(ReportLine {
            what: what.into(),
            hydrus,
            hyrust,
        });
    }

    fn note(&mut self, s: impl Into<String>) {
        self.notes.push(s.into());
    }

    /// True when every line's counts agree.
    pub fn all_match(&self) -> bool {
        self.lines.iter().all(|l| l.hydrus == l.hyrust)
    }
}

struct Source {
    master: Database,
    mappings: Database,
    client: Database,
}

/// Update mode for one tag service: the set of mappings Hydrus has against
/// the set we have, restricted to files Hydrus knows. Additions are bulk
/// loaded, removals go through the normal mapping path so the log and the
/// deleted bitmaps stay right, and Hydrus's own deleted mappings are
/// recorded where we lack them.
#[allow(clippy::too_many_arguments)]
fn sync_mappings(
    store: &Store,
    src: &Source,
    d: &MappedService,
    known: &RoaringBitmap,
    lookup_file: &dyn Fn(i64) -> Option<FileId>,
    lookup_tag: &dyn Fn(i64) -> Option<TagId>,
    opts: &Options,
    now: u64,
    report: &mut Report,
    log: &mut dyn FnMut(String),
) -> Result<()> {
    let load = |table: &str| -> Result<(u64, HashSet<(u32, u32)>)> {
        let mut set: HashSet<(u32, u32)> = HashSet::new();
        let rows = scan(&src.mappings, table, false, |t, row| {
            let tag_hid = row.i64(col(t, "tag_id")?)?.unwrap_or(-1);
            let hash_hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
            if let (Some(f), Some(tag)) = (lookup_file(hash_hid), lookup_tag(tag_hid)) {
                set.insert((tag.raw(), f.raw()));
            }
            Ok(())
        })?;
        Ok((rows, set))
    };
    let (cur_rows, hydrus_cur) = load(&format!("current_mappings_{}", d.hydrus_id))?;
    let (_, hydrus_del) = load(&format!("deleted_mappings_{}", d.hydrus_id))?;
    log(format!(
        "service {}: hydrus has {} current and {} deleted mappings on known files",
        d.hydrus_id,
        hydrus_cur.len(),
        hydrus_del.len()
    ));

    let mut have_cur: HashSet<(u32, u32)> = HashSet::with_capacity(hydrus_cur.len());
    let mut have_del: HashSet<(u32, u32)> = HashSet::new();
    {
        let read = store.read()?;
        for (tag, bm) in read.service_tag_bitmaps(d.service, false)? {
            for f in (bm & known).iter() {
                have_cur.insert((tag.raw(), f));
            }
        }
        for (tag, bm) in read.service_tag_bitmaps(d.service, true)? {
            for f in (bm & known).iter() {
                have_del.insert((tag.raw(), f));
            }
        }
    }
    let mut added: Vec<(TagId, FileId)> = hydrus_cur
        .difference(&have_cur)
        .map(|(t, f)| (TagId::new(*t), FileId::new(*f)))
        .collect();
    let removed: Vec<(TagId, FileId)> = have_cur
        .difference(&hydrus_cur)
        .map(|(t, f)| (TagId::new(*t), FileId::new(*f)))
        .collect();
    let mut newly_deleted: Vec<(TagId, FileId)> = hydrus_del
        .iter()
        .filter(|m| !have_del.contains(m) && !have_cur.contains(m))
        .map(|(t, f)| (TagId::new(*t), FileId::new(*f)))
        .collect();
    drop(have_cur);
    drop(have_del);
    drop(hydrus_cur);
    drop(hydrus_del);

    let mut empty: Vec<(TagId, FileId)> = Vec::new();
    for chunk in added.chunks_mut(opts.mapping_batch) {
        let mut buf = chunk.to_vec();
        let mut w = store.write()?;
        w.bulk_load_mappings(d.service, &mut buf, &mut empty, now)?;
        w.commit()?;
    }
    for chunk in removed.chunks(opts.mapping_batch) {
        let changes: Vec<MappingChange> = chunk
            .iter()
            .map(|(tag, file)| MappingChange {
                service: d.service,
                tag: *tag,
                file: *file,
                op: MappingOp::Remove,
            })
            .collect();
        let mut w = store.write()?;
        w.apply_mappings(&changes, now)?;
        w.commit()?;
    }
    for chunk in newly_deleted.chunks_mut(opts.mapping_batch) {
        let mut buf = chunk.to_vec();
        let mut w = store.write()?;
        w.bulk_load_mappings(d.service, &mut empty, &mut buf, now)?;
        w.commit()?;
    }
    report.line(
        format!("current_mappings in hydrus service {} (rows)", d.hydrus_id),
        cur_rows,
        cur_rows,
    );
    report.line(
        format!("mappings added in service {}", d.hydrus_id),
        added.len() as u64,
        added.len() as u64,
    );
    report.line(
        format!("mappings removed in service {}", d.hydrus_id),
        removed.len() as u64,
        removed.len() as u64,
    );
    log(format!(
        "service {}: {} mappings added, {} removed, {} deletions recorded",
        d.hydrus_id,
        added.len(),
        removed.len(),
        newly_deleted.len()
    ));
    Ok(())
}

impl Source {
    fn open(dir: &Path) -> Result<Self> {
        let open = |name: &str| -> Result<Database> {
            let p = dir.join(name);
            if !p.exists() {
                return Err(MigrateError::Invalid(format!("{} not found", p.display())));
            }
            Ok(Database::open(p)?)
        };
        Ok(Self {
            master: open("client.master.db")?,
            mappings: open("client.mappings.db")?,
            client: open("client.db")?,
        })
    }
}

/// Scan a table, calling `f` with each row. Missing optional tables yield 0.
fn scan<F>(db: &Database, table: &str, required: bool, mut f: F) -> Result<u64>
where
    F: FnMut(&TableInfo, &hyrust_sqlite::Row<'_>) -> Result<()>,
{
    let t = match db.table(table) {
        Ok(t) => t,
        Err(e) if !required => {
            let _ = e;
            return Ok(0);
        }
        Err(e) => return Err(e.into()),
    };
    let mut n = 0u64;
    for row in db.scan(t) {
        let row = row?;
        f(t, &row)?;
        n += 1;
    }
    Ok(n)
}

fn col(t: &TableInfo, name: &str) -> Result<usize> {
    Ok(t.column(name)?)
}

/// Grow-on-demand lookup keyed by Hydrus integer ids. Hydrus ids are
/// dense row ids, so a vector indexed by id is the fast and small choice
/// (lookups run once or twice per mappings row, billions of times for the
/// PTR). An id far past those seen so far (a sparse jump, or a damaged
/// row) goes to a side map instead of growing the vector to match it.
struct IdMap<T: Clone + Default> {
    v: Vec<T>,
    far: std::collections::HashMap<i64, T>,
}

/// How far past the vector an id may be and still grow it.
const IDMAP_JUMP: usize = 1 << 22;

impl<T: Clone + Default> IdMap<T> {
    fn new() -> Self {
        Self { v: Vec::new(), far: std::collections::HashMap::new() }
    }

    fn set(&mut self, id: i64, value: T) {
        if id < 0 {
            return;
        }
        let at = id as usize;
        if !self.far.is_empty() {
            self.far.remove(&id);
        }
        if at < self.v.len() {
            self.v[at] = value;
        } else if at <= self.v.len().saturating_mul(2).saturating_add(IDMAP_JUMP) {
            self.v.resize(at + 1, T::default());
            self.v[at] = value;
        } else {
            self.far.insert(id, value);
        }
    }

    fn get(&self, id: i64) -> Option<&T> {
        if id < 0 {
            return None;
        }
        // the side map first: the vector may have grown past an id kept there
        if !self.far.is_empty()
            && let Some(x) = self.far.get(&id)
        {
            return Some(x);
        }
        self.v.get(id as usize)
    }
}

struct MappedService {
    hydrus_id: i64,
    service: ServiceId,
    kind: ServiceKind,
    /// Hydrus's service key; import options refer to services by it.
    key: [u8; 32],
    name: String,
}

pub fn migrate(store: &Store, opts: &Options, log: &mut dyn FnMut(String)) -> Result<Report> {
    let started = Instant::now();
    let mut report = Report::default();
    {
        let existing = store.read()?.file_count()?;
        if existing > 0 && !opts.update {
            return Err(MigrateError::TargetNotEmpty(existing));
        }
        if opts.update {
            log(format!("updating a library of {existing} files"));
        }
    }
    let src = Source::open(&opts.db_dir)?;
    log(format!(
        "opened hydrus databases ({} + {} + {} pages)",
        src.master.page_count(),
        src.mappings.page_count(),
        src.client.page_count()
    ));

    // ---- Services -------------------------------------------------------
    let mut services: Vec<MappedService> = Vec::new();
    {
        let existing = store.read()?.services()?;
        let mut w = store.write()?;
        let mut hydrus_services = 0u64;
        let mut skipped_types: Vec<i64> = Vec::new();
        scan(&src.client, "services", true, |t, row| {
            hydrus_services += 1;
            let hid = row.i64(col(t, "service_id")?)?.unwrap_or(-1);
            let stype = row.i64(col(t, "service_type")?)?.unwrap_or(-1);
            let name = row.text(col(t, "name")?)?.unwrap_or_default();
            let key: [u8; 32] = row
                .bytes(col(t, "service_key")?)?
                .and_then(|b| b.try_into().ok())
                .unwrap_or([0u8; 32]);
            let Some(kind) = kind_for(stype) else {
                skipped_types.push(stype);
                return Ok(());
            };
            // Reuse a default service of the same kind and name, otherwise create.
            let reuse = existing
                .iter()
                .find(|s| s.kind == kind && s.name.eq_ignore_ascii_case(name.trim()))
                .cloned();
            let service = match reuse {
                Some(mut s) => {
                    s.key = key;
                    w.update_service(&s)?;
                    s.id
                }
                None => w.add_service_with_key(kind, &name, key)?,
            };
            services.push(MappedService {
                hydrus_id: hid,
                service,
                kind,
                key,
                name: name.trim().to_string(),
            });
            Ok(())
        })?;
        w.commit()?;
        report.line(
            "services (supported kinds)",
            services.len() as u64,
            services.len() as u64,
        );
        for s in &services {
            log(format!(
                "hydrus service {} -> hyrust service {} ({:?})",
                s.hydrus_id, s.service, s.kind
            ));
        }
        if !skipped_types.is_empty() {
            report.note(format!(
                "skipped {} hydrus services of virtual or unsupported types {:?}",
                skipped_types.len(),
                skipped_types
            ));
        }
        let _ = hydrus_services;
    }
    let file_domains: Vec<&MappedService> = services
        .iter()
        .filter(|s| {
            matches!(
                s.kind,
                ServiceKind::LocalFiles | ServiceKind::Trash | ServiceKind::FileRepository
            )
        })
        .collect();
    let tag_domains: Vec<&MappedService> =
        services.iter().filter(|s| s.kind.is_tag_domain()).collect();
    let rating_domains: Vec<&MappedService> =
        services.iter().filter(|s| s.kind.is_rating()).collect();

    // ---- Hashes ---------------------------------------------------------
    let mut sha256_by_hid: IdMap<Option<[u8; 32]>> = IdMap::new();
    let hashes_total = scan(&src.master, "hashes", true, |t, row| {
        let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
        if let Some(b) = row.bytes(col(t, "hash")?)?
            && let Ok(arr) = <[u8; 32]>::try_from(b)
        {
            sha256_by_hid.set(hid, Some(arr));
        }
        Ok(())
    })?;
    log(format!("read {hashes_total} hashes"));

    let mut extra_hashes: IdMap<Option<([u8; 16], [u8; 20])>> = IdMap::new();
    scan(&src.master, "local_hashes", false, |t, row| {
        let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
        let md5 = row
            .bytes(col(t, "md5")?)?
            .and_then(|b| <[u8; 16]>::try_from(b).ok());
        let sha1 = row
            .bytes(col(t, "sha1")?)?
            .and_then(|b| <[u8; 20]>::try_from(b).ok());
        if let (Some(m), Some(s)) = (md5, sha1) {
            extra_hashes.set(hid, Some((m, s)));
        }
        Ok(())
    })?;

    // ---- Timestamps per domain -----------------------------------------
    // import time = earliest "current" timestamp in any local domain, else the
    // original timestamp recorded when it was deleted from one.
    let mut import_time: IdMap<u64> = IdMap::new();
    let mut domain_current: HashMap<i64, Vec<(i64, u64)>> = HashMap::new();
    let mut domain_deleted: HashMap<i64, Vec<(i64, u64, u64)>> = HashMap::new();
    for d in &file_domains {
        let mut rows = Vec::new();
        scan(
            &src.client,
            &format!("current_files_{}", d.hydrus_id),
            false,
            |t, row| {
                let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
                let ts = row.i64(col(t, "timestamp_ms")?)?.unwrap_or(0).max(0) as u64;
                rows.push((hid, ts));
                let cur = import_time.get(hid).copied().unwrap_or(0);
                if d.kind == ServiceKind::LocalFiles && ts > 0 && (cur == 0 || ts < cur) {
                    import_time.set(hid, ts);
                }
                Ok(())
            },
        )?;
        domain_current.insert(d.hydrus_id, rows);
        let mut del = Vec::new();
        scan(
            &src.client,
            &format!("deleted_files_{}", d.hydrus_id),
            false,
            |t, row| {
                let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
                let ts = row.i64(col(t, "timestamp_ms")?)?.unwrap_or(0).max(0) as u64;
                let orig = row
                    .i64(col(t, "original_timestamp_ms")?)?
                    .unwrap_or(0)
                    .max(0) as u64;
                del.push((hid, ts, orig));
                if d.kind == ServiceKind::LocalFiles
                    && orig > 0
                    && import_time.get(hid).copied().unwrap_or(0) == 0
                {
                    import_time.set(hid, orig);
                }
                Ok(())
            },
        )?;
        domain_deleted.insert(d.hydrus_id, del);
    }
    let mut modified: IdMap<u64> = IdMap::new();
    scan(&src.client, "file_modified_timestamps", false, |t, row| {
        let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
        let ts = row
            .i64(col(t, "file_modified_timestamp_ms")?)?
            .unwrap_or(0)
            .max(0) as u64;
        modified.set(hid, ts);
        Ok(())
    })?;

    // ---- Files ----------------------------------------------------------
    let now = now_ms();
    let mut file_by_hid: IdMap<u32> = IdMap::new();
    // Every file Hydrus knows, as Hyrust ids: the update mode only ever
    // touches these.
    let mut known = RoaringBitmap::new();
    let mut pending: Vec<(i64, FileMeta)> = Vec::new();
    let mut unknown_mime = 0u64;
    let mut no_hash = 0u64;
    let mut files_total = 0u64;
    let mut files_added = 0u64;
    let flush = |pending: &mut Vec<(i64, FileMeta)>,
                 file_by_hid: &mut IdMap<u32>,
                 known: &mut RoaringBitmap,
                 added: &mut u64|
     -> Result<()> {
        if pending.is_empty() {
            return Ok(());
        }
        let mut w = store.write()?;
        for (hid, meta) in pending.drain(..) {
            // An existing file keeps its metadata (add_file is a no-op for a
            // known hash), so arranged import times survive an update.
            let outcome = w.add_file(meta)?;
            if outcome.is_new() {
                *added += 1;
            }
            file_by_hid.set(hid, outcome.id().raw());
            known.insert(outcome.id().raw());
        }
        Ok(w.commit()?)
    };
    scan(&src.client, "files_info", true, |t, row| {
        files_total += 1;
        let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
        let Some(Some(sha)) = sha256_by_hid.get(hid).cloned() else {
            no_hash += 1;
            return Ok(());
        };
        let mime_id = row.i64(col(t, "mime")?)?.unwrap_or(-1);
        let mime = match u16::try_from(mime_id).ok().and_then(Mime::from_hydrus_id) {
            Some(m) => m,
            None => {
                unknown_mime += 1;
                Mime::ApplicationUnknown
            }
        };
        let (md5, sha1) = match extra_hashes.get(hid).cloned().flatten() {
            Some((m, s)) => (Some(Md5(m)), Some(Sha1(s))),
            None => (None, None),
        };
        let opt_u32 = |name: &str| -> Result<Option<u32>> {
            Ok(row.i64(col(t, name)?)?.and_then(|v| u32::try_from(v).ok()))
        };
        let meta = FileMeta {
            sha256: Sha256(sha),
            md5,
            sha1,
            blake3: None,
            size: row.i64(col(t, "size")?)?.unwrap_or(0).max(0) as u64,
            mime,
            width: opt_u32("width")?,
            height: opt_u32("height")?,
            duration_ms: row
                .i64(col(t, "duration")?)?
                .and_then(|v| u64::try_from(v).ok()),
            num_frames: opt_u32("num_frames")?,
            has_audio: row.i64(col(t, "has_audio")?)?.map(|v| v != 0),
            import_time_ms: import_time
                .get(hid)
                .copied()
                .filter(|t| *t > 0)
                .unwrap_or(now),
            modified_time_ms: modified.get(hid).copied().filter(|t| *t > 0),
        };
        pending.push((hid, meta));
        if pending.len() >= opts.batch {
            flush(&mut pending, &mut file_by_hid, &mut known, &mut files_added)?;
        }
        Ok(())
    })?;
    flush(&mut pending, &mut file_by_hid, &mut known, &mut files_added)?;
    if opts.update {
        report.line("files hydrus knows", files_total - no_hash, known.len());
        report.line("files new since the last sync", files_added, files_added);
    } else {
        report.line("files (files_info rows)", files_total, files_added);
    }
    if no_hash > 0 {
        report.note(format!(
            "{no_hash} files_info rows had no hash and were skipped"
        ));
    }
    if unknown_mime > 0 {
        report.note(format!(
            "{unknown_mime} files had a mime id this build does not know; stored as unknown"
        ));
    }
    log(format!("migrated {files_added} files"));
    let lookup_file = |hid: i64| -> Option<FileId> {
        file_by_hid
            .get(hid)
            .copied()
            .filter(|v| *v != 0)
            .map(FileId::new)
    };

    // ---- Domains, deletions, inbox -------------------------------------
    for d in &file_domains {
        let rows = domain_current.remove(&d.hydrus_id).unwrap_or_default();
        let del = domain_deleted.remove(&d.hydrus_id).unwrap_or_default();
        if opts.update {
            // Diff the domain: files Hydrus has that we lack join it, files
            // we have that Hydrus no longer lists leave it (and get the
            // deletion record Hydrus kept, or one stamped now). Files Hydrus
            // never knew are not touched.
            let have = store.read()?.domain_bitmap(d.service)?;
            let mut wanted: HashMap<u32, u64> = HashMap::with_capacity(rows.len());
            for (hid, ts) in &rows {
                if let Some(f) = lookup_file(*hid) {
                    wanted.insert(f.raw(), *ts);
                }
            }
            let join: Vec<(FileId, u64)> = wanted
                .iter()
                .filter(|(f, _)| !have.contains(**f))
                .map(|(f, ts)| (FileId::new(*f), *ts))
                .collect();
            let leave: Vec<FileId> = have
                .iter()
                .filter(|f| known.contains(*f) && !wanted.contains_key(f))
                .map(FileId::new)
                .collect();
            let del_by_file: HashMap<u32, (u64, u64)> = del
                .iter()
                .filter_map(|(hid, ts, orig)| lookup_file(*hid).map(|f| (f.raw(), (*ts, *orig))))
                .collect();
            for chunk in join.chunks(opts.batch) {
                let mut w = store.write()?;
                w.set_domain_membership(d.service, chunk, true)?;
                w.commit()?;
            }
            for chunk in leave.chunks(opts.batch) {
                let mut w = store.write()?;
                let stamped: Vec<(FileId, u64)> = chunk.iter().map(|f| (*f, now)).collect();
                w.set_domain_membership(d.service, &stamped, false)?;
                for f in chunk {
                    let (ts, orig) = del_by_file.get(&f.raw()).copied().unwrap_or((now, 0));
                    w.record_deletion(
                        d.service,
                        *f,
                        &DeletedFileRecord {
                            deleted_at_ms: ts,
                            original_import_ms: Some(orig).filter(|o| *o > 0),
                            reason: None,
                        },
                    )?;
                }
                w.commit()?;
            }
            let now_have = store.read()?.domain_bitmap(d.service)?;
            report.line(
                format!("files in hydrus service {} (current)", d.hydrus_id),
                wanted.len() as u64,
                (now_have & &known).len(),
            );
            report.line(
                format!("files that joined hydrus service {}", d.hydrus_id),
                join.len() as u64,
                join.len() as u64,
            );
            report.line(
                format!("files that left hydrus service {}", d.hydrus_id),
                leave.len() as u64,
                leave.len() as u64,
            );
            log(format!(
                "service {}: {} joined, {} left",
                d.hydrus_id,
                join.len(),
                leave.len()
            ));
        } else {
            let mut members = 0u64;
            for chunk in rows.chunks(opts.batch) {
                let stamped: Vec<(FileId, u64)> = chunk
                    .iter()
                    .filter_map(|(hid, ts)| lookup_file(*hid).map(|f| (f, *ts)))
                    .collect();
                members += stamped.len() as u64;
                let mut w = store.write()?;
                w.set_domain_membership(d.service, &stamped, true)?;
                w.commit()?;
            }
            report.line(
                format!("files in hydrus service {} (current)", d.hydrus_id),
                rows.len() as u64,
                members,
            );
        }

        let mut recorded = 0u64;
        for chunk in del.chunks(opts.batch) {
            let mut w = store.write()?;
            for (hid, ts, orig) in chunk {
                if let Some(f) = lookup_file(*hid) {
                    w.record_deletion(
                        d.service,
                        f,
                        &DeletedFileRecord {
                            deleted_at_ms: *ts,
                            original_import_ms: Some(*orig).filter(|o| *o > 0),
                            reason: None,
                        },
                    )?;
                    recorded += 1;
                }
            }
            w.commit()?;
        }
        if !del.is_empty() {
            report.line(
                format!("deletions from hydrus service {}", d.hydrus_id),
                del.len() as u64,
                recorded,
            );
        }
    }
    {
        let mut inbox: Vec<FileId> = Vec::new();
        let inbox_rows = scan(&src.client, "file_inbox", false, |t, row| {
            let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
            if let Some(f) = lookup_file(hid) {
                inbox.push(f);
            }
            Ok(())
        })?;
        let mut w = store.write()?;
        if opts.update {
            let have = store.read()?.inbox_bitmap()?;
            let wanted: RoaringBitmap = inbox.iter().map(|f| f.raw()).collect();
            let to_inbox: Vec<FileId> = (&wanted - &have).iter().map(FileId::new).collect();
            let to_archive: Vec<FileId> = ((&have & &known) - &wanted).iter().map(FileId::new).collect();
            w.set_inbox(&to_inbox, true)?;
            w.set_inbox(&to_archive, false)?;
            report.line("files sent to the inbox", to_inbox.len() as u64, to_inbox.len() as u64);
            report.line("files archived", to_archive.len() as u64, to_archive.len() as u64);
        } else {
            w.set_inbox(&inbox, true)?;
        }
        w.commit()?;
        report.line("inbox", inbox_rows, inbox.len() as u64);
    }

    // ---- Tags -----------------------------------------------------------
    let mut namespaces: IdMap<Option<String>> = IdMap::new();
    scan(&src.master, "namespaces", true, |t, row| {
        let id = row.i64(col(t, "namespace_id")?)?.unwrap_or(-1);
        namespaces.set(id, row.text(col(t, "namespace")?)?);
        Ok(())
    })?;
    let mut subtags: IdMap<Option<String>> = IdMap::new();
    scan(&src.master, "subtags", true, |t, row| {
        let id = row.i64(col(t, "subtag_id")?)?.unwrap_or(-1);
        subtags.set(id, row.text(col(t, "subtag")?)?);
        Ok(())
    })?;
    let mut tag_by_hid: IdMap<u32> = IdMap::new();
    let mut tags_total = 0u64;
    let mut tags_interned = 0u64;
    let mut tags_invalid = 0u64;
    let mut tags_renormalised = 0u64;
    let mut pending_tags: Vec<(i64, Tag)> = Vec::new();
    let flush_tags = |pending: &mut Vec<(i64, Tag)>,
                      tag_by_hid: &mut IdMap<u32>,
                      interned: &mut u64|
     -> Result<()> {
        if pending.is_empty() {
            return Ok(());
        }
        let mut w = store.write()?;
        for (hid, tag) in pending.drain(..) {
            let id = w.intern_tag(&tag)?;
            tag_by_hid.set(hid, id.raw());
            *interned += 1;
        }
        Ok(w.commit()?)
    };
    scan(&src.master, "tags", true, |t, row| {
        tags_total += 1;
        let hid = row.i64(col(t, "tag_id")?)?.unwrap_or(-1);
        let ns_id = row.i64(col(t, "namespace_id")?)?.unwrap_or(-1);
        let sub_id = row.i64(col(t, "subtag_id")?)?.unwrap_or(-1);
        let ns = namespaces.get(ns_id).cloned().flatten().unwrap_or_default();
        let Some(Some(sub)) = subtags.get(sub_id).cloned() else {
            tags_invalid += 1;
            return Ok(());
        };
        match Tag::new(&ns, &sub) {
            Ok(tag) => {
                let original = if ns.is_empty() {
                    sub.clone()
                } else {
                    format!("{ns}:{sub}")
                };
                if tag.to_string() != original {
                    tags_renormalised += 1;
                }
                pending_tags.push((hid, tag));
            }
            Err(_) => tags_invalid += 1,
        }
        if pending_tags.len() >= opts.batch * 4 {
            flush_tags(&mut pending_tags, &mut tag_by_hid, &mut tags_interned)?;
        }
        Ok(())
    })?;
    flush_tags(&mut pending_tags, &mut tag_by_hid, &mut tags_interned)?;
    let distinct_tags = store.read()?.tag_count()?;
    report.line("tags", tags_total, tags_interned);
    if tags_invalid > 0 {
        report.note(format!(
            "{tags_invalid} hydrus tags were empty after cleaning and were skipped"
        ));
    }
    if tags_renormalised > 0 {
        report.note(format!(
            "{tags_renormalised} tags changed under hyrust cleaning (whitespace or case); {distinct_tags} distinct tags now"
        ));
    }
    log(format!("interned {tags_interned} tags"));
    let lookup_tag = |hid: i64| -> Option<TagId> {
        tag_by_hid
            .get(hid)
            .copied()
            .filter(|v| *v != 0)
            .map(TagId::new)
    };

    // ---- Mappings -------------------------------------------------------
    for d in &tag_domains {
        if opts.update {
            sync_mappings(store, &src, d, &known, &lookup_file, &lookup_tag, opts, now, &mut report, log)?;
            continue;
        }
        for (table_prefix, is_current) in [("current_mappings", true), ("deleted_mappings", false)]
        {
            let table = format!("{table_prefix}_{}", d.hydrus_id);
            let mut rows_total = 0u64;
            let mut loaded = 0u64;
            let mut skipped_file = 0u64;
            let mut skipped_tag = 0u64;
            let mut buf: Vec<(TagId, FileId)> = Vec::with_capacity(opts.mapping_batch.min(1 << 20));
            let mut empty: Vec<(TagId, FileId)> = Vec::new();
            let flush_mappings = |buf: &mut Vec<(TagId, FileId)>,
                                  empty: &mut Vec<(TagId, FileId)>,
                                  loaded: &mut u64|
             -> Result<()> {
                if buf.is_empty() {
                    return Ok(());
                }
                let mut w = store.write()?;
                let n = if is_current {
                    w.bulk_load_mappings(d.service, buf, empty, now)?
                } else {
                    w.bulk_load_mappings(d.service, empty, buf, now)?
                };
                *loaded += n;
                buf.clear();
                Ok(w.commit()?)
            };
            scan(&src.mappings, &table, false, |t, row| {
                rows_total += 1;
                let tag_hid = row.i64(col(t, "tag_id")?)?.unwrap_or(-1);
                let hash_hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
                let Some(file) = lookup_file(hash_hid) else {
                    skipped_file += 1;
                    return Ok(());
                };
                let Some(tag) = lookup_tag(tag_hid) else {
                    skipped_tag += 1;
                    return Ok(());
                };
                buf.push((tag, file));
                if buf.len() >= opts.mapping_batch {
                    flush_mappings(&mut buf, &mut empty, &mut loaded)?;
                }
                Ok(())
            })?;
            flush_mappings(&mut buf, &mut empty, &mut loaded)?;
            if rows_total > 0 || is_current {
                report.line(
                    format!("{table_prefix} in hydrus service {}", d.hydrus_id),
                    rows_total,
                    loaded + skipped_file + skipped_tag,
                );
                if skipped_file > 0 {
                    report.note(format!(
                        "{table}: {skipped_file} rows point at hashes with no local file (not imported, as hydrus has no file for them either)"
                    ));
                }
                if skipped_tag > 0 {
                    report.note(format!(
                        "{table}: {skipped_tag} rows point at tags that did not survive cleaning"
                    ));
                }
            }
            log(format!("{table}: {loaded} rows loaded"));
        }
        for extra in ["pending_mappings", "petitioned_mappings"] {
            let table = format!("{extra}_{}", d.hydrus_id);
            let n = scan(&src.mappings, &table, false, |_, _| Ok(()))?;
            if n > 0 {
                report.note(format!(
                    "{table}: {n} rows not migrated (repository pending state is a later phase)"
                ));
            }
        }
    }

    // ---- Siblings and parents ------------------------------------------
    // Each tag service's current rules, and which services' rules Hydrus
    // applies to which (`tag_sibling_application`, `tag_parent_application`).
    {
        let mut sibling_rows = 0u64;
        let mut parent_rows = 0u64;
        let mut unmapped = 0u64;
        for d in &tag_domains {
            let mut siblings: Vec<(TagId, TagId)> = Vec::new();
            scan(
                &src.client,
                &format!("current_tag_siblings_{}", d.hydrus_id),
                false,
                |t, row| {
                    let bad = row.i64(col(t, "bad_tag_id")?)?.unwrap_or(-1);
                    let good = row.i64(col(t, "good_tag_id")?)?.unwrap_or(-1);
                    match (lookup_tag(bad), lookup_tag(good)) {
                        (Some(b), Some(g)) => siblings.push((b, g)),
                        _ => unmapped += 1,
                    }
                    Ok(())
                },
            )?;
            let mut parents: Vec<(TagId, TagId)> = Vec::new();
            scan(
                &src.client,
                &format!("current_tag_parents_{}", d.hydrus_id),
                false,
                |t, row| {
                    let child = row.i64(col(t, "child_tag_id")?)?.unwrap_or(-1);
                    let parent = row.i64(col(t, "parent_tag_id")?)?.unwrap_or(-1);
                    match (lookup_tag(child), lookup_tag(parent)) {
                        (Some(c), Some(p)) => parents.push((c, p)),
                        _ => unmapped += 1,
                    }
                    Ok(())
                },
            )?;
            sibling_rows += siblings.len() as u64;
            parent_rows += parents.len() as u64;
            let mut w = store.write()?;
            w.set_tag_siblings(d.service, &siblings)?;
            w.set_tag_parents(d.service, &parents)?;
            w.commit()?;
        }
        // Application: master service <- ordered list of services whose
        // rules apply. Siblings and parents each have a table; the union
        // becomes the service's rule sources.
        let mut applied: std::collections::BTreeMap<i64, Vec<i64>> = std::collections::BTreeMap::new();
        for table in ["tag_sibling_application", "tag_parent_application"] {
            scan(&src.client, table, false, |t, row| {
                let master = row.i64(col(t, "master_service_id")?)?.unwrap_or(-1);
                let app = row.i64(col(t, "application_service_id")?)?.unwrap_or(-1);
                let list = applied.entry(master).or_default();
                if !list.contains(&app) {
                    list.push(app);
                }
                Ok(())
            })?;
        }
        let by_hid = |hid: i64| tag_domains.iter().find(|d| d.hydrus_id == hid).map(|d| d.service);
        let mut w = store.write()?;
        for (master, apps) in &applied {
            let Some(service) = by_hid(*master) else { continue };
            let sources: Vec<ServiceId> = apps.iter().filter_map(|a| by_hid(*a)).collect();
            let own_only = sources.len() == 1 && sources[0] == service;
            w.set_tag_rule_sources(service, if own_only { &[] } else { &sources })?;
        }
        w.commit()?;
        report.line("tag siblings", sibling_rows, sibling_rows);
        report.line("tag parents", parent_rows, parent_rows);
        if unmapped > 0 {
            report.note(format!("{unmapped} sibling or parent rows named a tag that did not migrate"));
        }
    }

    // ---- URLs -----------------------------------------------------------
    {
        let mut url_by_hid: IdMap<u32> = IdMap::new();
        let mut pending_urls: Vec<(i64, String)> = Vec::new();
        let mut urls_total = 0u64;
        let flush_urls =
            |pending: &mut Vec<(i64, String)>, url_by_hid: &mut IdMap<u32>| -> Result<()> {
                if pending.is_empty() {
                    return Ok(());
                }
                let mut w = store.write()?;
                for (hid, url) in pending.drain(..) {
                    let id = w.intern_url(&url)?;
                    url_by_hid.set(hid, id);
                }
                Ok(w.commit()?)
            };
        scan(&src.master, "urls", false, |t, row| {
            urls_total += 1;
            let hid = row.i64(col(t, "url_id")?)?.unwrap_or(-1);
            if let Some(url) = row.text(col(t, "url")?)? {
                pending_urls.push((hid, url));
            }
            if pending_urls.len() >= opts.batch * 4 {
                flush_urls(&mut pending_urls, &mut url_by_hid)?;
            }
            Ok(())
        })?;
        flush_urls(&mut pending_urls, &mut url_by_hid)?;
        let mut per_file: HashMap<u32, Vec<u32>> = HashMap::new();
        let map_rows = scan(&src.client, "url_map", false, |t, row| {
            let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
            let uid = row.i64(col(t, "url_id")?)?.unwrap_or(-1);
            if let (Some(f), Some(u)) = (
                lookup_file(hid),
                url_by_hid.get(uid).copied().filter(|v| *v != 0),
            ) {
                per_file.entry(f.raw()).or_default().push(u);
            }
            Ok(())
        })?;
        let mut associated = 0u64;
        let entries: Vec<(u32, Vec<u32>)> = per_file.into_iter().collect();
        for chunk in entries.chunks(opts.batch) {
            let mut w = store.write()?;
            for (f, urls) in chunk {
                associated += urls.len() as u64;
                w.add_file_urls(FileId::new(*f), urls)?;
            }
            w.commit()?;
        }
        report.line("urls", urls_total, store.read()?.url_count()?);
        report.line("file-url associations (local files)", map_rows, associated);
        if map_rows > associated {
            report.note(format!(
                "{} url associations belong to hashes with no local file and were skipped",
                map_rows - associated
            ));
        }
    }

    // ---- Notes ----------------------------------------------------------
    {
        let mut labels: IdMap<Option<String>> = IdMap::new();
        scan(&src.master, "labels", false, |t, row| {
            let id = row.i64(col(t, "label_id")?)?.unwrap_or(-1);
            labels.set(id, row.text(col(t, "label")?)?);
            Ok(())
        })?;
        let mut note_text: IdMap<Option<String>> = IdMap::new();
        scan(&src.master, "notes", false, |t, row| {
            let id = row.i64(col(t, "note_id")?)?.unwrap_or(-1);
            note_text.set(id, row.text(col(t, "note")?)?);
            Ok(())
        })?;
        let mut per_file: HashMap<u32, Vec<(String, String)>> = HashMap::new();
        let note_rows = scan(&src.client, "file_notes", false, |t, row| {
            let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
            let name_id = row.i64(col(t, "name_id")?)?.unwrap_or(-1);
            let note_id = row.i64(col(t, "note_id")?)?.unwrap_or(-1);
            if let Some(f) = lookup_file(hid) {
                let name = labels
                    .get(name_id)
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| "note".into());
                if let Some(Some(text)) = note_text.get(note_id).cloned() {
                    per_file.entry(f.raw()).or_default().push((name, text));
                }
            }
            Ok(())
        })?;
        let mut written = 0u64;
        let entries: Vec<(u32, Vec<(String, String)>)> = per_file.into_iter().collect();
        for chunk in entries.chunks(opts.batch) {
            let mut w = store.write()?;
            for (f, notes) in chunk {
                written += notes.len() as u64;
                w.set_notes(FileId::new(*f), notes)?;
            }
            w.commit()?;
        }
        report.line("notes (local files)", note_rows, written);
    }

    // ---- Ratings --------------------------------------------------------
    {
        let by_hid: HashMap<i64, &MappedService> =
            rating_domains.iter().map(|s| (s.hydrus_id, *s)).collect();
        let mut written = 0u64;
        let mut pending: Vec<(ServiceId, FileId, RatingValue)> = Vec::new();
        let total = scan(&src.client, "local_ratings", false, |t, row| {
            let svc = row.i64(col(t, "service_id")?)?.unwrap_or(-1);
            let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
            let rating = row.f64(col(t, "rating")?)?;
            if let (Some(s), Some(f), Some(r)) = (by_hid.get(&svc), lookup_file(hid), rating) {
                let value = match s.kind {
                    ServiceKind::LocalRatingLike => RatingValue::Like(r >= 0.5),
                    _ => RatingValue::Numerical(r),
                };
                pending.push((s.service, f, value));
            }
            Ok(())
        })?;
        let incdec = scan(&src.client, "local_incdec_ratings", false, |t, row| {
            let svc = row.i64(col(t, "service_id")?)?.unwrap_or(-1);
            let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
            let rating = row.i64(col(t, "rating")?)?;
            if let (Some(s), Some(f), Some(r)) = (by_hid.get(&svc), lookup_file(hid), rating) {
                pending.push((s.service, f, RatingValue::IncDec(r)));
            }
            Ok(())
        })?;
        for chunk in pending.chunks(opts.batch) {
            let mut w = store.write()?;
            for (s, f, v) in chunk {
                w.set_rating(*s, *f, Some(*v))?;
                written += 1;
            }
            w.commit()?;
        }
        if total + incdec > 0 {
            report.line("ratings", total + incdec, written);
        }
    }

    // ---- Perceptual hashes ---------------------------------------------
    {
        let mut phash_by_id: IdMap<Option<[u8; 8]>> = IdMap::new();
        scan(&src.master, "shape_perceptual_hashes", false, |t, row| {
            let id = row.i64(col(t, "phash_id")?)?.unwrap_or(-1);
            if let Some(b) = row.bytes(col(t, "phash")?)?
                && let Ok(arr) = <[u8; 8]>::try_from(b)
            {
                phash_by_id.set(id, Some(arr));
            }
            Ok(())
        })?;
        let mut per_file: HashMap<u32, Vec<Phash>> = HashMap::new();
        let map_rows = scan(&src.master, "shape_perceptual_hash_map", false, |t, row| {
            let pid = row.i64(col(t, "phash_id")?)?.unwrap_or(-1);
            let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
            if let (Some(f), Some(Some(p))) = (lookup_file(hid), phash_by_id.get(pid).cloned()) {
                per_file.entry(f.raw()).or_default().push(Phash(p));
            }
            Ok(())
        })?;
        let mut written = 0u64;
        let entries: Vec<(u32, Vec<Phash>)> = per_file.into_iter().collect();
        for chunk in entries.chunks(opts.batch) {
            let mut w = store.write()?;
            for (f, ph) in chunk {
                written += ph.len() as u64;
                w.set_phashes(FileId::new(*f), ph)?;
            }
            w.commit()?;
        }
        report.line(
            "perceptual hash associations (local files)",
            map_rows,
            written,
        );
    }

    // ---- Duplicate groups ----------------------------------------------
    {
        let mut king_by_media: HashMap<i64, i64> = HashMap::new();
        scan(&src.client, "duplicate_files", false, |t, row| {
            let media = row.i64(col(t, "media_id")?)?.unwrap_or(-1);
            let king = row.i64(col(t, "king_hash_id")?)?.unwrap_or(-1);
            king_by_media.insert(media, king);
            Ok(())
        })?;
        let mut members: HashMap<i64, Vec<i64>> = HashMap::new();
        scan(&src.client, "duplicate_file_members", false, |t, row| {
            let media = row.i64(col(t, "media_id")?)?.unwrap_or(-1);
            let hid = row.i64(col(t, "hash_id")?)?.unwrap_or(-1);
            members.entry(media).or_default().push(hid);
            Ok(())
        })?;
        let multi: Vec<(i64, Vec<i64>)> =
            members.into_iter().filter(|(_, m)| m.len() > 1).collect();
        let mut groups_written = 0u64;
        for chunk in multi.chunks(opts.batch) {
            let mut w = store.write()?;
            for (media, hids) in chunk {
                let files: Vec<FileId> = hids.iter().filter_map(|h| lookup_file(*h)).collect();
                if files.len() < 2 {
                    continue;
                }
                let king = king_by_media
                    .get(media)
                    .and_then(|k| lookup_file(*k))
                    .filter(|k| files.contains(k))
                    .unwrap_or(files[0]);
                w.merge_duplicate_groups(king, &files)?;
                groups_written += 1;
            }
            w.commit()?;
        }
        {
            // Earlier runs re-created every group with a fresh id and left the
            // old rows behind; drop whatever no file points at.
            let mut w = store.write()?;
            let pruned = w.prune_duplicate_groups()?;
            w.commit()?;
            if pruned > 0 {
                log(format!("pruned {pruned} stale duplicate groups"));
            }
        }
        report.line(
            "duplicate groups with 2+ members",
            multi.len() as u64,
            groups_written,
        );
        // Hydrus relates media ids (duplicate groups); Hyrust relates files,
        // so every media id becomes its king's file.
        let file_of_media = |media: i64| -> Option<FileId> { king_by_media.get(&media).and_then(|k| lookup_file(*k)) };
        let mut pairs: Vec<(u32, u32, u32)> = Vec::new();
        let pair_rows = scan(&src.client, "potential_duplicate_pairs", false, |t, row| {
            let a = row.i64(col(t, "smaller_media_id")?)?.unwrap_or(-1);
            let b = row.i64(col(t, "larger_media_id")?)?.unwrap_or(-1);
            let d = row.i64(col(t, "distance")?)?.unwrap_or(0).max(0) as u32;
            if let (Some(fa), Some(fb)) = (file_of_media(a), file_of_media(b))
                && fa != fb
            {
                pairs.push((fa.raw().min(fb.raw()), fa.raw().max(fb.raw()), d));
            }
            Ok(())
        })?;
        let mut alt_members: HashMap<i64, Vec<FileId>> = HashMap::new();
        scan(&src.client, "alternate_file_group_members", false, |t, row| {
            let g = row.i64(col(t, "alternates_group_id")?)?.unwrap_or(-1);
            let m = row.i64(col(t, "media_id")?)?.unwrap_or(-1);
            if let Some(f) = file_of_media(m) {
                alt_members.entry(g).or_default().push(f);
            }
            Ok(())
        })?;
        let mut alt_pairs: Vec<(FileId, FileId)> = Vec::new();
        scan(&src.client, "confirmed_alternate_pairs", false, |t, row| {
            let a = row.i64(col(t, "smaller_media_id")?)?.unwrap_or(-1);
            let b = row.i64(col(t, "larger_media_id")?)?.unwrap_or(-1);
            if let (Some(fa), Some(fb)) = (file_of_media(a), file_of_media(b)) {
                alt_pairs.push((fa, fb));
            }
            Ok(())
        })?;
        let mut fp_groups: Vec<(i64, i64)> = Vec::new();
        let fp_rows = scan(&src.client, "duplicate_false_positives", false, |t, row| {
            let a = row.i64(col(t, "smaller_alternates_group_id")?)?.unwrap_or(-1);
            let b = row.i64(col(t, "larger_alternates_group_id")?)?.unwrap_or(-1);
            fp_groups.push((a, b));
            Ok(())
        })?;
        let alt_groups_with_members = alt_members.values().filter(|m| m.len() >= 2).count() as u64;
        {
            let mut w = store.write()?;
            let added = w.add_potential_pairs(&pairs)?;
            let mut alt_written = 0u64;
            for members in alt_members.values() {
                if members.len() >= 2 {
                    w.merge_alternates(members)?;
                    alt_written += 1;
                }
            }
            for (a, b) in &alt_pairs {
                w.merge_alternates(&[*a, *b])?;
            }
            let mut fp_written = 0u64;
            for (ga, gb) in &fp_groups {
                if let (Some(ma), Some(mb)) = (alt_members.get(ga), alt_members.get(gb)) {
                    for a in ma {
                        for b in mb {
                            w.set_false_positive(a.raw(), b.raw())?;
                            fp_written += 1;
                        }
                    }
                }
            }
            w.commit()?;
            report.line("potential duplicate pairs", pair_rows, pairs.len() as u64);
            if added < pairs.len() as u64 {
                report.note(format!("{} potential pairs were already known", pairs.len() as u64 - added));
            }
            report.line("alternate groups with 2+ members", alt_groups_with_members, alt_written);
            report.line("confirmed alternate pairs", alt_pairs.len() as u64, alt_pairs.len() as u64);
            if fp_rows > 0 {
                report.line("duplicate false positives (expanded to file pairs)", fp_written, fp_written);
            }
        }
    }

    // ---- Downloader definitions and subscriptions ----------------------
    if opts.downloaders || opts.subscriptions {
        dumps::import_dumps(&src.client, store, &services, opts, &mut report, log)?;
    }

    // ---- Verify the file store -----------------------------------------
    if let Some(dir) = &opts.client_files {
        let layout = FileStoreLayout::single_root(dir);
        let read = store.read()?;
        // Only files that are still in some file domain are expected on disk;
        // Hydrus keeps metadata for files it has physically deleted.
        let mut live = roaring::RoaringBitmap::new();
        for d in &file_domains {
            live |= read.domain_bitmap(d.service)?;
        }
        let files: Vec<_> = read
            .all_files()?
            .into_iter()
            .filter(|f| live.contains(f.id.raw()))
            .collect();
        let (mut present, mut missing, mut thumbs) = (0u64, 0u64, 0u64);
        for f in &files {
            if layout.file_path(&f.meta.sha256, f.meta.mime).exists() {
                present += 1;
            } else {
                missing += 1;
            }
            if layout.thumbnail_path(&f.meta.sha256).exists() {
                thumbs += 1;
            }
        }
        report.line(
            "live files present in client_files",
            files.len() as u64,
            present,
        );
        if missing > 0 {
            report.note(format!(
                "{missing} files are missing from {}",
                dir.display()
            ));
        }
        report.note(format!("{thumbs} thumbnails present in {}", dir.display()));
    }

    report.elapsed_ms = started.elapsed().as_millis();
    Ok(report)
}

#[cfg(test)]
mod idmap_tests {
    use super::IdMap;

    #[test]
    fn dense_ids_grow_the_vector_and_a_far_one_does_not() {
        let mut m: IdMap<u32> = IdMap::new();
        for id in 1..1000 {
            m.set(id, id as u32 * 2);
        }
        assert_eq!(m.get(500), Some(&1000));
        // a damaged or sparse id far past the rest stays off the vector
        m.set(5_000_000_000, 7);
        assert!(m.v.len() < 10_000_000, "{}", m.v.len());
        assert_eq!(m.get(5_000_000_000), Some(&7));
        assert_eq!(m.get(-1), None);
        // the vector grown past an id kept aside still answers it
        let mut m: IdMap<u32> = IdMap::new();
        m.set(9_000_000, 3);
        for id in 0..9_000_010 {
            if id != 9_000_000 {
                m.set(id, 1);
            }
        }
        assert_eq!(m.get(9_000_000), Some(&3));
    }
}
