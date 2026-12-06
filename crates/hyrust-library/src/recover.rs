//! Putting a library and its files folder back in step after a loss.
//!
//! * Files the database knows that are gone from disk (a drive that died,
//!   a folder deleted): `scan_files` lists them, and the recover job
//!   downloads each again from the urls recorded for it, keeping only
//!   bytes whose hash is the file's own.
//! * Files on disk the database does not know (a database restored from
//!   a backup older than they are): `scan_files` lists those too, and an
//!   ordinary path import brings them in where they lie.

use std::collections::HashSet;
use std::path::PathBuf;

use hyrust_core::{FileId, FileRecord, FileStoreLayout, Mime, Sha256};
use roaring::RoaringBitmap;

use crate::{Library, LibraryError, Result};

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
    fn a_files_folder_that_is_gone_is_an_error_not_a_library_of_lost_files() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        lib.import_bytes(b"kept".to_vec(), None, &Default::default()).unwrap();
        std::fs::remove_dir_all(lib.layout().files_root()).unwrap();
        assert!(lib.scan_files().is_err());
    }
}
