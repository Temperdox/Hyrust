//! Putting a library and its files folder back in step after a loss.
//!
//! * Files the database knows that are gone from disk (a drive that died,
//!   a folder deleted): `scan_files` lists them, and the recover job
//!   downloads each again from the urls recorded for it, keeping only
//!   bytes whose hash is the file's own.
//! * Files on disk the database does not know (a database restored from
//!   a backup older than they are): `scan_files` lists those too, and an
//!   ordinary path import brings them in where they lie.
//!
//! And getting back what was deleted for good: which files those are, the
//! switch that lets imports bring them back, and putting one back once its
//! file has been downloaded again.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use hyrust_core::{FileId, FileRecord, FileStoreLayout, Mime, Sha256};
use roaring::RoaringBitmap;

use crate::{Library, LibraryError, Result};
use hyrust_api_types::Change;

const LET_IN_KEY: &str = "deleted_let_in";

#[derive(Debug, Default)]
pub struct StoreScan {
    /// Files in my files or the trash whose file is not on disk.
    pub missing: Vec<FileRecord>,
    /// Of `missing`, those with at least one url to try.
    pub missing_with_urls: u64,
    /// Files in the files folder under a hash the database has never seen.
    pub unknown: Vec<PathBuf>,
    /// How many of the library's files were looked for.
    pub checked: u64,
}

impl Library {
    /// Whether imports and downloads bring back files deleted for good
    /// without being asked to each time. Off unless switched on.
    pub fn deleted_let_in(&self) -> Result<bool> {
        Ok(self.store.read()?.setting(LET_IN_KEY)?.as_deref() == Some("on"))
    }

    pub fn set_deleted_let_in(&self, on: bool) -> Result<bool> {
        let mut w = self.store.write()?;
        w.put_setting(LET_IN_KEY, if on { "on" } else { "off" })?;
        w.commit()?;
        self.emit(Change::ImportsChanged);
        Ok(on)
    }

    /// The files deleted for good, and when: a record says each was
    /// deleted, and no file domain nor the trash has it.
    pub fn deleted_for_good(&self) -> Result<HashMap<u32, u64>> {
        let read = self.store.read()?;
        let mut here = RoaringBitmap::new();
        for s in read.services()?.iter().filter(|s| s.kind.is_file_domain()) {
            here |= read.domain_bitmap(s.id)?;
        }
        let mut out: HashMap<u32, u64> = HashMap::new();
        for (_, id, rec) in read.deletion_records()? {
            if !here.contains(id.raw()) {
                let at = out.entry(id.raw()).or_default();
                *at = rec.deleted_at_ms.max(*at);
            }
        }
        Ok(out)
    }

    /// Whether one file is deleted for good (see [`Self::deleted_for_good`]).
    pub fn is_deleted_for_good(&self, id: FileId) -> Result<bool> {
        let read = self.store.read()?;
        let mut recorded = false;
        for s in read.services()?.iter().filter(|s| s.kind.is_file_domain()) {
            if read.domain_membership(s.id, id)?.is_some() {
                return Ok(false);
            }
            recorded |= read.deletion_record(s.id, id)?.is_some();
        }
        Ok(recorded)
    }

    /// Back into my files and the inbox, for a file deleted for good whose
    /// bytes are on disk again. What it had (tags, notes, ratings, urls) it
    /// has still. False when it was not deleted, or its file is not there.
    pub fn bring_back(&self, id: FileId) -> Result<bool> {
        // a purge under way takes its files first, then this looks for them
        let _disk = self.disk_lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some((.., there, _)) = self.recover_target(id)? else { return Ok(false) };
        if !there || !self.is_deleted_for_good(id)? {
            return Ok(false);
        }
        let my_files = self.my_files()?.id;
        let domains: Vec<_> = self.services()?.into_iter().filter(|s| s.kind.is_file_domain()).map(|s| s.id).collect();
        let mut w = self.store.write()?;
        for d in domains {
            w.clear_deletion(d, id)?;
        }
        w.set_domain_membership(my_files, &[(id, hyrust_core::now_ms())], true)?;
        w.set_inbox(&[id], true)?;
        w.commit()?;
        self.index.invalidate_bitmaps();
        self.emit(Change::FilesAdded { ids: vec![id.raw()] });
        Ok(true)
    }

    /// Compare the database with the files folder. Reads each of the 256
    /// folders once rather than asking for every file.
    pub fn scan_files(&self) -> Result<StoreScan> {
        let files_root = self.layout().files_root();
        if !files_root.is_dir() {
            return Err(LibraryError::Invalid(format!(
                "the files folder {} is not there. Plug its drive in, or choose the files folder in settings first.",
                files_root.display()
            )));
        }
        let read = self.store.read()?;
        let mut live = RoaringBitmap::new();
        for s in [self.my_files()?, self.trash_service()?] {
            live |= read.domain_bitmap(s.id)?;
        }
        let mut on_disk: HashSet<String> = HashSet::new();
        let mut scan = StoreScan::default();
        for prefix in FileStoreLayout::file_prefixes() {
            let dir = files_root.join(&prefix);
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for e in entries.filter_map(|e| e.ok()) {
                let name = e.file_name().to_string_lossy().into_owned();
                let stem = name.split('.').next().unwrap_or_default();
                // Only whole files under a hash: not a half-written copy.
                let Ok(hash) = Sha256::from_hex(stem) else { continue };
                if name.ends_with(".part") || name.ends_with(".tmp") {
                    continue;
                }
                if read.file_id_by_sha256(&hash)?.is_none() {
                    scan.unknown.push(e.path());
                }
                on_disk.insert(name);
            }
        }
        for id in live.iter() {
            let Some(f) = read.file(FileId::new(id))? else { continue };
            scan.checked += 1;
            let hex = f.meta.sha256.to_hex();
            let ext = f.meta.mime.extension();
            let name = if ext.is_empty() { hex } else { format!("{hex}.{ext}") };
            if !on_disk.contains(&name) {
                if !read.file_urls(f.id)?.is_empty() {
                    scan.missing_with_urls += 1;
                }
                scan.missing.push(f);
            }
        }
        scan.unknown.sort();
        Ok(scan)
    }

    /// What the recover job needs of a file: its hash, its type, whether
    /// its file is on disk, and the urls it was seen at.
    #[allow(clippy::type_complexity)]
    pub fn recover_target(&self, id: FileId) -> Result<Option<(Sha256, Mime, bool, Vec<String>)>> {
        let read = self.store.read()?;
        let Some(f) = read.file(id)? else { return Ok(None) };
        let there = self.layout().file_path(&f.meta.sha256, f.meta.mime).exists();
        Ok(Some((f.meta.sha256, f.meta.mime, there, read.file_urls(id)?)))
    }

    /// Put a lost file's bytes back if they are that file's (same SHA-256).
    /// False when they are some other file: nothing is written. Only the
    /// file is written; its thumbnail is made again when next asked for.
    pub fn put_back(&self, expect: &Sha256, mime: Mime, bytes: &[u8]) -> Result<bool> {
        if hyrust_media::hash_bytes(bytes).sha256 != *expect {
            return Ok(false);
        }
        let dest = self.layout().file_path(expect, mime);
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::write::write_atomic(&dest, bytes)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_and_unknown_files_are_found_and_a_lost_one_put_back() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        let kept = lib.import_bytes(b"kept".to_vec(), None, &Default::default()).unwrap();
        let lost = lib.import_bytes(b"lost".to_vec(), None, &Default::default()).unwrap();
        let lost_id = FileId::new(lost.id);
        lib.add_file_urls(lost_id, &["https://example.com/lost.bin".into()]).unwrap();
        let scan = lib.scan_files().unwrap();
        assert_eq!((scan.checked, scan.missing.len(), scan.unknown.len()), (2, 0, 0));

        let (hash, mime, there, urls) = lib.recover_target(lost_id).unwrap().unwrap();
        assert!(there && urls.len() == 1);
        let path = lib.layout().file_path(&hash, mime);
        std::fs::remove_file(&path).unwrap();
        // A file under a hash the database has never seen, and a stray one.
        let stranger = hyrust_media::hash_bytes(b"stranger").sha256;
        let stranger_path = lib.layout().file_path(&stranger, mime);
        std::fs::create_dir_all(stranger_path.parent().unwrap()).unwrap();
        std::fs::write(&stranger_path, b"stranger").unwrap();
        std::fs::write(stranger_path.with_file_name("notes.txt"), b"x").unwrap();

        let scan = lib.scan_files().unwrap();
        assert_eq!(scan.missing.iter().map(|f| f.id).collect::<Vec<_>>(), vec![lost_id]);
        assert_eq!(scan.missing_with_urls, 1);
        assert_eq!(scan.unknown, vec![stranger_path]);

        assert!(!lib.put_back(&hash, mime, b"something else").unwrap());
        assert!(!path.exists());
        // Trashed files are put back as well.
        lib.trash(&[lost_id], None).unwrap();
        assert!(lib.put_back(&hash, mime, b"lost").unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"lost");
        assert_eq!(lib.store.read().unwrap().file_count().unwrap(), 2);
        assert!(lib.scan_files().unwrap().missing.is_empty());
        let _ = kept;
    }

    #[test]
    fn a_file_deleted_for_good_is_listed_and_brought_back_with_its_tags() {
        use hyrust_api_types::{InboxScope, SearchRequest, SortField};
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        let add = |b: &[u8]| FileId::new(lib.import_bytes(b.to_vec(), None, &Default::default()).unwrap().id);
        let (first, second, trashed, dropped, kept) = (add(b"first"), add(b"second"), add(b"trashed"), add(b"dropped"), add(b"kept"));
        let tags = lib.default_tag_service().unwrap().id;
        let edit = crate::TagEdit { add: vec![hyrust_core::Tag::parse("fox").unwrap()], remove: Vec::new() };
        lib.edit_tags(first, tags, &edit).unwrap();
        lib.trash(&[first, second, trashed], None).unwrap();
        lib.purge(&[second]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        lib.purge(&[first]).unwrap();
        lib.discard(&[dropped]).unwrap();

        // only those with a record and nowhere to be: the last deleted first
        let find = |terms: &[&str]| {
            let req = SearchRequest {
                terms: terms.iter().map(|t| t.to_string()).collect(),
                file_domain: Some(crate::search::DELETED.into()),
                scope: InboxScope::All,
                sort: SortField::ImportTime,
                descending: true,
                ..Default::default()
            };
            lib.search(&req).unwrap().ids
        };
        assert_eq!(find(&[]), vec![first.raw(), second.raw()]);
        assert_eq!(find(&["fox"]), vec![first.raw()]);
        assert_eq!(find(&["-fox"]), vec![second.raw()]);
        for (id, gone) in [(first, true), (trashed, false), (dropped, false), (kept, false)] {
            assert_eq!(lib.is_deleted_for_good(id).unwrap(), gone);
        }

        // not before its file is there
        assert!(!lib.bring_back(first).unwrap());
        let (hash, mime, ..) = lib.recover_target(first).unwrap().unwrap();
        assert!(lib.put_back(&hash, mime, b"first").unwrap());
        assert!(lib.bring_back(first).unwrap());
        assert_eq!(find(&[]), vec![second.raw()]);
        assert_eq!(lib.search_bitmap(&["fox".into(), "system:inbox".into()], None, None).unwrap().iter().collect::<Vec<_>>(), vec![first.raw()]);
        // one that was never deleted is left as it is
        assert!(!lib.bring_back(kept).unwrap() && !lib.bring_back(trashed).unwrap());
    }

    #[test]
    fn the_switch_is_off_until_switched_on() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        assert!(!lib.deleted_let_in().unwrap() && !lib.stats().unwrap().deleted_let_in);
        assert!(lib.set_deleted_let_in(true).unwrap());
        assert!(lib.deleted_let_in().unwrap() && lib.stats().unwrap().deleted_let_in);
        lib.set_deleted_let_in(false).unwrap();
        assert!(!lib.deleted_let_in().unwrap());
    }

    #[test]
    fn a_trashed_file_imported_again_leaves_the_trash() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        let id = FileId::new(lib.import_bytes(b"again".to_vec(), None, &Default::default()).unwrap().id);
        lib.trash(&[id], None).unwrap();
        let opts = crate::ImportOptions { allow_deleted: true, ..Default::default() };
        let r = lib.import_bytes(b"again".to_vec(), None, &opts).unwrap();
        assert_eq!(r.status, hyrust_api_types::ImportStatus::Restored);
        // emptying the trash must not take the file that is back
        assert_eq!(lib.purge(&[id]).unwrap().purged, Vec::<u32>::new());
        let (.., there, _) = lib.recover_target(id).unwrap().unwrap();
        assert!(there);
    }

    #[test]
    fn a_files_folder_that_is_gone_is_an_error_not_a_library_of_lost_files() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        lib.import_bytes(b"kept".to_vec(), None, &Default::default()).unwrap();
        std::fs::remove_dir_all(lib.layout().files_root()).unwrap();
        assert!(lib.scan_files().is_err());
    }
}
