//! The canonical store.
//!
//! One `redb` file holds everything. Tables fall into two classes:
//!
//! * **Canonical**: files, hash indexes, interned tags, services, file domain
//!   membership and deletions, the inbox, perceptual hashes, and the
//!   append-only mappings log. These are the source of truth.
//! * **Derived**: roaring bitmaps per (tag service, tag), per file domain, per
//!   mime type and per boolean flag, the per-file tag lists, the deleted-tag
//!   bitmaps, and a sorted numeric range index. These are updated in the same
//!   transaction as the canonical write so they are never stale, and they can
//!   be rebuilt from scratch with [`Store::rebuild_index`].
//!
//! redb gives a single writer and any number of concurrent readers, so imports
//! never block searches.

mod backend;
mod error;
mod meta_index;
mod read;
mod rebuild;
pub mod tables;
mod write;

use std::path::{Path, PathBuf};

use hyrust_core::ServiceKind;
use redb::{Database, ReadableDatabase, ReadableTable};

pub use error::StoreError;
pub use read::ReadTxn;
pub use rebuild::RebuildReport;
pub use write::{AddFileOutcome, WriteTxn};

pub type Result<T> = std::result::Result<T, StoreError>;

/// Bumped whenever the table layout changes. Opening an older store creates
/// any missing tables and rebuilds the derived ones.
pub const SCHEMA_VERSION: u64 = 19;

/// Names of the services every new store starts with.
pub mod defaults {
    pub const MY_FILES: &str = "my files";
    pub const TRASH: &str = "trash";
    pub const MY_TAGS: &str = "my tags";
    pub const DOWNLOADER_TAGS: &str = "downloader tags";
}

pub struct Store {
    db: Database,
    path: PathBuf,
    /// The file redb has open (and locked), for `copy_to`.
    file: backend::SharedFile,
    /// Counts commits, twice each: odd while one is being made, even
    /// between them. See [`Store::generation`].
    generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

/// Open a database file through a backend the store keeps a handle on.
fn open_db(path: &Path, create: bool) -> Result<(Database, backend::SharedFile)> {
    let file = std::fs::OpenOptions::new().read(true).write(true).create(create).truncate(false).open(path).map_err(|e| StoreError::File(format!("{}: {e}", path.display())))?;
    let shared = backend::SharedFile(std::sync::Arc::new(redb::backends::FileBackend::new(file)));
    let db = Database::builder().create_with_backend(shared.clone())?;
    Ok((db, shared))
}

impl Store {
    /// Create a brand new store. Fails if the file already exists.
    pub fn create(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if path.exists() {
            return Err(StoreError::AlreadyExists(path.to_path_buf()));
        }
        let (db, file) = open_db(path, true)?;
        let store = Store {
            db,
            path: path.to_path_buf(),
            file,
            generation: Default::default(),
        };
        store.init_schema()?;
        Ok(store)
    }

    /// Open an existing store, upgrading its schema if it is older.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let (db, file) = open_db(path, false)?;
        let store = Store {
            db,
            path: path.to_path_buf(),
            file,
            generation: Default::default(),
        };
        let version = store
            .read()?
            .meta(tables::META_SCHEMA_VERSION)?
            .unwrap_or(0);
        if version > SCHEMA_VERSION {
            return Err(StoreError::SchemaTooNew {
                found: version,
                supported: SCHEMA_VERSION,
            });
        }
        if version < SCHEMA_VERSION {
            store.upgrade(version)?;
        }
        Ok(store)
    }

    pub fn open_or_create(path: impl AsRef<Path>) -> Result<Self> {
        if path.as_ref().exists() {
            Self::open(path)
        } else {
            Self::create(path)
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Copy the database file to `dest` as it stands between two writes:
    /// no write can commit while the copy is made. Returns its size. The
    /// copy opens like a database after a power cut, which redb is built
    /// to recover from.
    pub fn copy_to(&self, dest: &Path) -> Result<u64> {
        use redb::StorageBackend;
        use std::io::Write;
        let _hold = self.db.begin_write()?;
        let io = |e: &dyn std::fmt::Display| StoreError::File(format!("copying the database to {}: {e}", dest.display()));
        let len = self.file.len().map_err(|e| io(&e))?;
        let mut out = std::fs::File::create(dest).map_err(|e| io(&e))?;
        let mut buf = vec![0u8; 4 << 20];
        let mut at = 0u64;
        while at < len {
            let n = (len - at).min(buf.len() as u64) as usize;
            self.file.read(at, &mut buf[..n]).map_err(|e| io(&e))?;
            out.write_all(&buf[..n]).map_err(|e| io(&e))?;
            at += n as u64;
        }
        out.sync_all().map_err(|e| io(&e))?;
        Ok(len)
    }

    pub fn read(&self) -> Result<ReadTxn> {
        let g_before = self.generation();
        let txn = self.db.begin_read()?;
        let g_after = self.generation();
        let settled = (g_before == g_after && g_before.is_multiple_of(2)).then_some(g_before);
        ReadTxn::new(txn, settled)
    }

    pub fn write(&self) -> Result<WriteTxn> {
        WriteTxn::new(self.db.begin_write()?, std::sync::Arc::clone(&self.generation))
    }

    /// A number that changes with every commit, for caches of things
    /// derived from the store. It is odd while a commit is being made
    /// (what a reader sees is then about to change) and even otherwise:
    /// something read while it held one even value throughout is the
    /// store's state for that value.
    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn init_schema(&self) -> Result<()> {
        {
            let txn = self.db.begin_write()?;
            tables::create_all(&txn)?;
            {
                let mut meta = txn.open_table(tables::META)?;
                meta.insert(tables::META_SCHEMA_VERSION, SCHEMA_VERSION)?;
                meta.insert(tables::META_NEXT_FILE_ID, 1u64)?;
                meta.insert(tables::META_NEXT_TAG_ID, 1u64)?;
                meta.insert(tables::META_NEXT_SERVICE_ID, 1u64)?;
                meta.insert(tables::META_NEXT_SEQ, 1u64)?;
                meta.insert(tables::META_NEXT_URL_ID, 1u64)?;
                meta.insert(tables::META_NEXT_GROUP_ID, 1u64)?;
                meta.insert(tables::META_NEXT_JOB_ID, 1u64)?;
            }
            txn.commit()?;
        }
        let mut w = self.write()?;
        w.add_service(ServiceKind::LocalFiles, defaults::MY_FILES)?;
        w.add_service(ServiceKind::Trash, defaults::TRASH)?;
        w.add_service(ServiceKind::LocalTags, defaults::MY_TAGS)?;
        w.add_service(ServiceKind::LocalTags, defaults::DOWNLOADER_TAGS)?;
        w.commit()
    }

    /// Upgrading is: create what is missing, stamp the version, and rebuild
    /// the derived state when a version changed how it is computed (none
    /// since 8). 9 added the pages table; 10 changed the page record (pages
    /// are recreated by the interface from its own copy), so 9 -> 10 drops it.
    /// 11 added the settings table. 18 added the account tables (users,
    /// user_names, sessions, invites). 19 added what accounts keep
    /// (user_data, post_scores, collections, sub_requests).
    fn upgrade(&self, from: u64) -> Result<()> {
        {
            let txn = self.db.begin_write()?;
            if from == 9 {
                txn.delete_table(tables::PAGES)?;
            }
            tables::create_all(&txn)?;
            if from < 13 {
                // Access keys gained a role. Keys from before are the
                // owner's and their agents': they stay unrestricted.
                #[derive(serde::Deserialize)]
                struct Old {
                    name: String,
                    permissions: Vec<hyrust_core::Permission>,
                    created_ms: u64,
                }
                let mut t = txn.open_table(tables::ACCESS_KEYS)?;
                let rows: Vec<([u8; 32], Vec<u8>)> = t
                    .iter()?
                    .map(|e| e.map(|(k, v)| (k.value(), v.value().to_vec())))
                    .collect::<std::result::Result<_, _>>()?;
                for (k, v) in rows {
                    if let Ok(old) = tables::decode::<Old>(&v) {
                        let rec = hyrust_core::AccessKeyRecord {
                            name: old.name,
                            permissions: old.permissions,
                            created_ms: old.created_ms,
                            role: hyrust_core::Role::Admin,
                        };
                        t.insert(&k, tables::encode(&rec)?.as_slice())?;
                    }
                }
            }
            if from < 16 {
                // Jobs count the files they added, apart from items done.
                #[derive(serde::Deserialize)]
                struct Old {
                    id: u64,
                    kind: hyrust_core::JobKind,
                    name: String,
                    params: String,
                    state: hyrust_core::JobState,
                    created_ms: u64,
                    updated_ms: u64,
                    total: u32,
                    done: u32,
                    skipped: u32,
                    failed: u32,
                    error: Option<String>,
                }
                let items = txn.open_table(tables::JOB_ITEMS)?;
                let mut t = txn.open_table(tables::JOBS)?;
                let rows: Vec<(u64, Vec<u8>)> = t
                    .iter()?
                    .map(|e| e.map(|(k, v)| (k.value(), v.value().to_vec())))
                    .collect::<std::result::Result<_, _>>()?;
                for (k, v) in rows {
                    if let Ok(old) = tables::decode::<Old>(&v) {
                        let mut files = 0u32;
                        for e in items.range((k, 0)..(k, u32::MAX))? {
                            let (_, iv) = e?;
                            if let Ok(it) = tables::decode::<hyrust_core::JobItemRecord>(iv.value())
                                && it.status == hyrust_core::JobItemStatus::Done
                                && it.file_id.is_some()
                            {
                                files += 1;
                            }
                        }
                        let rec = hyrust_core::JobRecord {
                            id: old.id,
                            kind: old.kind,
                            name: old.name,
                            params: old.params,
                            state: old.state,
                            created_ms: old.created_ms,
                            updated_ms: old.updated_ms,
                            total: old.total,
                            done: old.done,
                            skipped: old.skipped,
                            failed: old.failed,
                            error: old.error,
                            files,
                        };
                        t.insert(k, tables::encode(&rec)?.as_slice())?;
                    }
                }
            }
            {
                let mut meta = txn.open_table(tables::META)?;
                meta.insert(tables::META_SCHEMA_VERSION, SCHEMA_VERSION)?;
            }
            txn.commit()?;
        }
        if from < 8 {
            self.rebuild_index()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyrust_core::{
        FileId, FileMeta, MappingChange, MappingOp, Mime, NumericField, Phash, Sha256, Tag, now_ms,
    };

    fn meta(seed: u8) -> FileMeta {
        FileMeta {
            sha256: Sha256([seed; 32]),
            md5: None,
            sha1: None,
            blake3: None,
            size: 100 + seed as u64,
            mime: if seed.is_multiple_of(2) {
                Mime::ImagePng
            } else {
                Mime::ImageJpeg
            },
            width: Some(10 * seed as u32),
            height: Some(20),
            duration_ms: None,
            num_frames: None,
            has_audio: if seed == 3 { Some(true) } else { None },
            import_time_ms: 1000 + seed as u64,
            modified_time_ms: None,
        }
    }

    #[test]
    fn create_seeds_default_services() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::create(dir.path().join("t.redb")).unwrap();
        let services = store.read().unwrap().services().unwrap();
        assert_eq!(services.len(), 4);
        assert_eq!(services[0].name, defaults::MY_FILES);
        assert!(services[0].kind.is_file_domain());
    }

    #[test]
    fn files_tags_and_bitmaps_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::create(dir.path().join("t.redb")).unwrap();
        let (files, tags) = {
            let r = store.read().unwrap();
            let s = r.services().unwrap();
            (s[0].id, s[2].id)
        };

        let mut w = store.write().unwrap();
        let a = w.add_file(meta(1)).unwrap().id();
        let b = w.add_file(meta(2)).unwrap().id();
        assert!(matches!(w.add_file(meta(1)).unwrap(), AddFileOutcome::Exists(x) if x == a));
        w.set_domain_membership(files, &[(a, 1), (b, 2)], true)
            .unwrap();
        let red = w.intern_tag(&Tag::parse("red").unwrap()).unwrap();
        let cat = w.intern_tag(&Tag::parse("species:cat").unwrap()).unwrap();
        assert_eq!(w.intern_tag(&Tag::parse("RED").unwrap()).unwrap(), red);
        let applied = w
            .apply_mappings(
                &[
                    MappingChange {
                        service: tags,
                        tag: red,
                        file: a,
                        op: MappingOp::Add,
                    },
                    MappingChange {
                        service: tags,
                        tag: red,
                        file: b,
                        op: MappingOp::Add,
                    },
                    MappingChange {
                        service: tags,
                        tag: cat,
                        file: b,
                        op: MappingOp::Add,
                    },
                    // duplicate add is a no-op and must not be logged
                    MappingChange {
                        service: tags,
                        tag: cat,
                        file: b,
                        op: MappingOp::Add,
                    },
                ],
                now_ms(),
            )
            .unwrap();
        assert_eq!(applied, 3);
        w.commit().unwrap();

        let r = store.read().unwrap();
        assert_eq!(r.file_count().unwrap(), 2);
        assert_eq!(r.file(a).unwrap().unwrap().meta.size, 101);
        assert_eq!(r.file_id_by_sha256(&Sha256([2; 32])).unwrap(), Some(b));
        assert_eq!(r.tag_bitmap(tags, red).unwrap().len(), 2);
        assert_eq!(r.tag_bitmap(tags, cat).unwrap().len(), 1);
        assert_eq!(r.domain_bitmap(files).unwrap().len(), 2);
        assert_eq!(r.file_tags(tags, b).unwrap(), vec![red, cat]);
        assert_eq!(r.mappings_log_len().unwrap(), 3);
        assert_eq!(r.tag(cat).unwrap().unwrap().to_string(), "species:cat");
        drop(r);

        // Remove, check the deleted bitmap, rebuild; derived state must match.
        let mut w = store.write().unwrap();
        w.apply_mappings(
            &[MappingChange {
                service: tags,
                tag: red,
                file: a,
                op: MappingOp::Remove,
            }],
            now_ms(),
        )
        .unwrap();
        w.commit().unwrap();
        let before = store.read().unwrap().tag_bitmap(tags, red).unwrap();
        assert_eq!(before.len(), 1);
        assert!(
            store
                .read()
                .unwrap()
                .deleted_tag_bitmap(tags, red)
                .unwrap()
                .contains(a.raw())
        );
        let report = store.rebuild_index().unwrap();
        assert_eq!(report.events_replayed, 4);
        assert_eq!(report.files_indexed, 2);
        let r = store.read().unwrap();
        assert_eq!(before, r.tag_bitmap(tags, red).unwrap());
        assert!(r.deleted_tag_bitmap(tags, red).unwrap().contains(a.raw()));
        assert_eq!(r.file_tags(tags, a).unwrap(), Vec::<_>::new());
        drop(r);

        // Re-adding a previously deleted tag is skipped when asked.
        let mut w = store.write().unwrap();
        let n = w
            .apply_mappings_with(
                &[MappingChange {
                    service: tags,
                    tag: red,
                    file: a,
                    op: MappingOp::Add,
                }],
                now_ms(),
                true,
            )
            .unwrap();
        assert_eq!(n, 0);
        let n = w
            .apply_mappings_with(
                &[MappingChange {
                    service: tags,
                    tag: red,
                    file: a,
                    op: MappingOp::Add,
                }],
                now_ms(),
                false,
            )
            .unwrap();
        assert_eq!(n, 1);
        w.commit().unwrap();
        assert!(
            store
                .read()
                .unwrap()
                .deleted_tag_bitmap(tags, red)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn metadata_indexes_inbox_and_trash() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::create(dir.path().join("t.redb")).unwrap();
        let (files, trash) = {
            let r = store.read().unwrap();
            let s = r.services().unwrap();
            (s[0].id, s[1].id)
        };
        let mut w = store.write().unwrap();
        let ids: Vec<FileId> = (1..=4u8)
            .map(|s| w.add_file(meta(s)).unwrap().id())
            .collect();
        let stamped: Vec<(FileId, u64)> = ids.iter().map(|f| (*f, 5)).collect();
        w.set_domain_membership(files, &stamped, true).unwrap();
        w.set_inbox(&ids, true).unwrap();
        w.set_phashes(ids[0], &[Phash::from_u64(0xdead_beef)])
            .unwrap();
        w.commit().unwrap();

        let r = store.read().unwrap();
        assert_eq!(r.mime_bitmap(Mime::ImagePng).unwrap().len(), 2);
        assert_eq!(r.mime_bitmap(Mime::ImageJpeg).unwrap().len(), 2);
        assert_eq!(r.flag_bitmap(tables::FLAG_HAS_AUDIO).unwrap().len(), 1);
        let wide = r.range_bitmap(NumericField::Width, Some(25), None).unwrap();
        assert_eq!(wide.iter().collect::<Vec<_>>(), vec![3, 4]);
        let sized = r
            .range_bitmap(NumericField::Size, Some(102), Some(103))
            .unwrap();
        assert_eq!(sized.iter().collect::<Vec<_>>(), vec![2, 3]);
        assert_eq!(r.inbox_bitmap().unwrap().len(), 4);
        assert_eq!(
            r.phashes(ids[0]).unwrap(),
            vec![Phash::from_u64(0xdead_beef)]
        );
        assert_eq!(r.all_phashes().unwrap().len(), 1);
        drop(r);

        // Archive two, trash one, check domains and deletion record.
        let mut w = store.write().unwrap();
        w.set_inbox(&ids[..2], false).unwrap();
        w.move_files(files, trash, &ids[..1], 99, Some("test"))
            .unwrap();
        // Update metadata: index must move with it.
        let mut m = meta(2);
        m.width = Some(999);
        w.update_file_meta(ids[1], &m).unwrap();
        w.commit().unwrap();

        let r = store.read().unwrap();
        assert_eq!(r.inbox_bitmap().unwrap().len(), 2);
        assert_eq!(r.domain_bitmap(files).unwrap().len(), 3);
        assert_eq!(r.domain_bitmap(trash).unwrap().len(), 1);
        let rec = r.deletion_record(files, ids[0]).unwrap().unwrap();
        assert_eq!(rec.deleted_at_ms, 99);
        assert_eq!(rec.original_import_ms, Some(5));
        assert_eq!(rec.reason.as_deref(), Some("test"));
        assert_eq!(
            r.range_bitmap(NumericField::Width, Some(999), None)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            r.range_bitmap(NumericField::Width, Some(20), Some(20))
                .unwrap()
                .len(),
            0
        );
        drop(r);

        // Rebuild reproduces every derived table.
        let report = store.rebuild_index().unwrap();
        assert_eq!(report.files_indexed, 4);
        let r = store.read().unwrap();
        assert_eq!(r.mime_bitmap(Mime::ImagePng).unwrap().len(), 2);
        assert_eq!(
            r.range_bitmap(NumericField::Width, Some(999), None)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(r.domain_bitmap(trash).unwrap().len(), 1);
        assert_eq!(
            r.inbox_bitmap().unwrap().len(),
            2,
            "inbox is canonical and survives"
        );
    }
}

#[cfg(test)]
mod extra_tests {
    use super::*;
    use hyrust_core::{FileId, FileMeta, Mime, NumericField, RatingValue, ServiceKind, Sha256, Tag, TagId};

    fn meta(seed: u8) -> FileMeta {
        FileMeta {
            sha256: Sha256([seed; 32]),
            md5: None,
            sha1: None,
            blake3: None,
            size: 1,
            mime: Mime::ImagePng,
            width: None,
            height: None,
            duration_ms: None,
            num_frames: None,
            has_audio: None,
            import_time_ms: 1,
            modified_time_ms: None,
        }
    }

    #[test]
    fn urls_notes_ratings_duplicates_and_bulk_mappings() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::create(dir.path().join("t.redb")).unwrap();
        let tags_svc = store.read().unwrap().services().unwrap()[2].id;
        let mut w = store.write().unwrap();
        let ids: Vec<FileId> = (1..=3u8)
            .map(|s| w.add_file(meta(s)).unwrap().id())
            .collect();
        let rating_svc = w
            .add_service_with_key(ServiceKind::LocalRatingNumerical, "stars", [7u8; 32])
            .unwrap();

        let u1 = w.intern_url("https://e926.net/posts/1").unwrap();
        let u2 = w.intern_url("https://e926.net/posts/2").unwrap();
        assert_eq!(w.intern_url("https://e926.net/posts/1").unwrap(), u1);
        w.add_file_urls(ids[0], &[u1, u2]).unwrap();
        w.add_file_urls(ids[1], &[u1]).unwrap();
        w.set_notes(
            ids[0],
            &[("b".into(), "second".into()), ("a".into(), "first".into())],
        )
        .unwrap();
        w.set_rating(rating_svc, ids[0], Some(RatingValue::Numerical(0.8)))
            .unwrap();
        let g = w.set_duplicate_group(ids[0], &[ids[1]]).unwrap();

        let red = w.intern_tag(&Tag::parse("red").unwrap()).unwrap();
        let blue = w.intern_tag(&Tag::parse("blue").unwrap()).unwrap();
        let mut current = vec![(red, ids[1]), (red, ids[0]), (blue, ids[2]), (red, ids[0])];
        let mut deleted = vec![(blue, ids[0])];
        let n = w
            .bulk_load_mappings(tags_svc, &mut current, &mut deleted, 5)
            .unwrap();
        assert_eq!(n, 4, "3 adds + 1 remove, duplicate dropped");
        w.commit().unwrap();

        let r = store.read().unwrap();
        assert_eq!(
            r.service_by_key(&[7u8; 32]).unwrap().unwrap().id,
            rating_svc
        );
        assert_eq!(r.url_count().unwrap(), 2);
        assert_eq!(r.file_urls(ids[0]).unwrap().len(), 2);
        assert_eq!(
            r.files_with_url("https://e926.net/posts/1").unwrap(),
            vec![ids[0], ids[1]]
        );
        assert_eq!(r.notes(ids[0]).unwrap()[0].0, "a");
        assert_eq!(
            r.rating(rating_svc, ids[0]).unwrap(),
            Some(RatingValue::Numerical(0.8))
        );
        let group = r.duplicate_group_of(ids[1]).unwrap().unwrap();
        assert_eq!((group.id, group.king, group.members.len()), (g, ids[0], 2));
        assert_eq!(r.tag_bitmap(tags_svc, red).unwrap().len(), 2);
        assert_eq!(r.deleted_tag_bitmap(tags_svc, blue).unwrap().len(), 1);
        assert_eq!(r.file_tags(tags_svc, ids[0]).unwrap(), vec![red]);
        assert_eq!(r.mapping_count_in_service(tags_svc).unwrap(), 3);
        assert_eq!(r.mappings_log_len().unwrap(), 4);
        drop(r);

        // Rebuild must reproduce the bulk-loaded state from the log.
        store.rebuild_index().unwrap();
        let r = store.read().unwrap();
        assert_eq!(r.tag_bitmap(tags_svc, red).unwrap().len(), 2);
        assert_eq!(r.deleted_tag_bitmap(tags_svc, blue).unwrap().len(), 1);
        assert_eq!(
            r.file_tags(tags_svc, ids[2]).unwrap(),
            vec![TagId::new(blue.raw())]
        );
    }

    /// A page of a sorted search, by either way of reading it, is the
    /// start of the full order: value then id (both turned for newest
    /// first), files without a value last by id. Ties and missing values
    /// on purpose; every page size from none to past the end.
    #[test]
    fn a_sorted_page_is_the_start_of_the_whole_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::create(dir.path().join("t.redb")).unwrap();
        let mut w = store.write().unwrap();
        let ids: Vec<FileId> = (1..=120u8)
            .map(|s| {
                let mut m = meta(s);
                m.import_time_ms = 1000 + (s as u64 * 37) % 11;
                m.width = (!s.is_multiple_of(5)).then_some((s as u32 * 13) % 7);
                w.add_file(m).unwrap().id()
            })
            .collect();
        w.commit().unwrap();
        let r = store.read().unwrap();
        let value = |f: u32, field: NumericField| field.value_of(&r.file(FileId::new(f)).unwrap().unwrap().meta);
        let filters: Vec<roaring::RoaringBitmap> = vec![
            ids.iter().map(|f| f.raw()).collect(),
            ids.iter().map(|f| f.raw()).filter(|f| f % 3 == 0).collect(),
            ids.iter().map(|f| f.raw()).filter(|f| f % 17 == 1).collect(),
            [ids[4].raw()].into_iter().collect(),
            roaring::RoaringBitmap::new(),
        ];
        for field in [NumericField::ImportTime, NumericField::Width] {
            for descending in [true, false] {
                for filter in &filters {
                    let mut valued: Vec<(u64, u32)> = filter.iter().filter_map(|f| value(f, field).map(|v| (v, f))).collect();
                    valued.sort_unstable();
                    if descending {
                        valued.reverse();
                    }
                    let none = filter.iter().filter(|f| value(*f, field).is_none());
                    let whole: Vec<FileId> = valued.into_iter().map(|(_, f)| f).chain(none).map(FileId::new).collect();
                    assert_eq!(r.ordered_ids(field, descending, filter).unwrap(), whole);
                    for want in [0, 1, 2, 5, 10, 39, 40, 41, 119, 120, 500] {
                        let start: Vec<FileId> = whole.iter().copied().take(want).collect();
                        assert_eq!(r.ordered_ids_walk(field, descending, filter, want.min(filter.len() as usize)).unwrap(), start, "walk {field:?} {descending} {want}");
                        assert_eq!(r.ordered_ids_direct(field, descending, filter, want.min(filter.len() as usize)).unwrap(), start, "direct {field:?} {descending} {want}");
                        assert_eq!(r.ordered_ids_first(field, descending, filter, Some(want)).unwrap(), start, "first {field:?} {descending} {want}");
                    }
                }
            }
        }
    }
}
