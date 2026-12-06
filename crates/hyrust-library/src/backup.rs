//! Copies of the database kept in another folder, and getting a library
//! back from one.
//!
//! A backup is the database file as it stood between two writes
//! (`hyrust-backup-<date>-<time>.redb`, UTC) and the library's settings
//! beside it (`.toml`, with the files folders written in full so they can
//! be found from wherever the backup is restored to). The media files are
//! not copied: what a database knows of a lost file (its hash and urls) is
//! what `Library::missing_files` and the recover job work from.

use std::path::{Path, PathBuf};

use crate::config::{portable, resolve};
use crate::{Library, LibraryConfig, LibraryError, Result};

const PREFIX: &str = "hyrust-backup-";
const EXT: &str = "redb";

#[derive(Clone, Debug)]
pub struct BackupFile {
    pub path: PathBuf,
    /// When it was made, seconds since 1970.
    pub created_s: u64,
    pub size: u64,
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `20261206-153000` for a time in seconds since 1970.
fn stamp(secs: u64) -> String {
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", rest / 3600, rest % 3600 / 60, rest % 60)
}

fn parse_stamp(s: &str) -> Option<u64> {
    let (date, time) = s.split_once('-')?;
    if date.len() != 8 || time.len() != 6 || !s.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return None;
    }
    let n = |t: &str| t.parse::<i64>().ok();
    let days = days_from_civil(n(&date[..4])?, n(&date[4..6])?, n(&date[6..])?);
    let secs = days * 86_400 + n(&time[..2])? * 3600 + n(&time[2..4])? * 60 + n(&time[4..])?;
    u64::try_from(secs).ok()
}

/// The backups in a folder, newest first.
pub fn list(dir: &Path) -> Vec<BackupFile> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<BackupFile> = read
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let path = e.path();
            let name = path.file_name()?.to_str()?;
            let created_s = parse_stamp(name.strip_prefix(PREFIX)?.strip_suffix(&format!(".{EXT}"))?)?;
            let size = e.metadata().ok().filter(|m| m.is_file())?.len();
            Some(BackupFile { path, created_s, size })
        })
        .collect();
    out.sort_by_key(|b| std::cmp::Reverse(b.created_s));
    out
}

/// True when a folder holds at least one backup.
pub fn is_backup_dir(dir: &Path) -> bool {
    !list(dir).is_empty()
}

impl Library {
    /// Copy the database into `dir` and remove all but the newest `keep`
    /// backups there (0 keeps every one). Writes wait while the copy is
    /// made, so the copy is the database between two writes.
    pub fn backup(&self, dir: &Path, keep: u32) -> Result<BackupFile> {
        std::fs::create_dir_all(dir)?;
        if same_dir(dir, self.root()) {
            return Err(LibraryError::Invalid("the backup folder is the library's own folder; choose another, ideally on another drive".into()));
        }
        let created_s = hyrust_core::now_ms() / 1000;
        let name = format!("{PREFIX}{}", stamp(created_s));
        let path = dir.join(format!("{name}.{EXT}"));
        let part = dir.join(format!("{name}.part"));
        let size = match self.store.copy_to(&part) {
            Ok(n) => n,
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(e.into());
            }
        };
        std::fs::rename(&part, &path)?;
        // The settings beside it, with the files folders in full.
        let live = LibraryConfig::load(self.root()).unwrap_or_else(|_| self.config().clone());
        let full = |p: &Option<PathBuf>| p.as_ref().map(|p| resolve(self.root(), p));
        let settings = LibraryConfig {
            files_root: Some(self.layout().files_root().to_path_buf()),
            thumbs_root: Some(self.layout().thumbs_root().to_path_buf()),
            backup: crate::config::BackupConfig { dir: full(&live.backup.dir), ..live.backup.clone() },
            ..live
        };
        if let Ok(text) = toml::to_string_pretty(&settings) {
            let _ = crate::write::write_atomic(&dir.join(format!("{name}.toml")), text.as_bytes());
        }
        if keep > 0 {
            for old in list(dir).into_iter().skip(keep as usize) {
                let _ = std::fs::remove_file(&old.path);
                let _ = std::fs::remove_file(old.path.with_extension("toml"));
            }
        }
        Ok(BackupFile { path, created_s, size })
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Make a library at `root` (a folder without one) from a backup: the
/// database, and the settings saved with it. The files folders the backup
/// names are kept when they are still there; when they are not (another
/// computer, a drive that died) the library's defaults apply and Settings
/// can point it at the files.
pub fn restore(backup: &Path, root: &Path) -> Result<()> {
    if !backup.is_file() {
        return Err(LibraryError::Invalid(format!("{} is not a backup file", backup.display())));
    }
    let db = Library::db_path(root);
    if db.exists() {
        return Err(LibraryError::AlreadyExists(root.to_path_buf()));
    }
    std::fs::create_dir_all(root)?;
    crate::write::copy_atomic(backup, &db)?;
    let saved: LibraryConfig = std::fs::read_to_string(backup.with_extension("toml"))
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default();
    let keep = |p: Option<PathBuf>| p.filter(|p| p.is_dir()).map(|p| portable(root, &p));
    LibraryConfig {
        files_root: keep(saved.files_root),
        thumbs_root: keep(saved.thumbs_root),
        welcomed: true,
        // Keep backing up to the folder this came from.
        backup: crate::config::BackupConfig {
            dir: backup.parent().map(Path::to_path_buf),
            ..saved.backup
        },
        ffmpeg: saved.ffmpeg,
    }
    .save(root)?;
    // Open it once: a copy made while the library was in use is checked
    // and tidied by the database on its first open.
    let lib = Library::open(root)?;
    lib.layout().create_dirs()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_round_trip() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_796_571_000), "20261206-153000");
        for s in [0u64, 951_782_400, 1_796_571_000, 4_102_444_799] {
            assert_eq!(parse_stamp(&stamp(s)), Some(s));
        }
        assert_eq!(parse_stamp("2026-12-06"), None);
    }

    #[test]
    fn a_backup_of_an_open_library_restores() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib");
        let lib = Library::init(&root).unwrap();
        lib.import_bytes(b"not a picture, but a file".to_vec(), None, &Default::default()).unwrap();
        let backups = dir.path().join("backups");
        let b = lib.backup(&backups, 2).unwrap();
        assert!(b.size > 0 && b.path.is_file());
        assert!(lib.backup(&root, 2).is_err(), "never into the library's own folder");
        // More files after the backup do not reach it.
        lib.import_bytes(b"a second file".to_vec(), None, &Default::default()).unwrap();
        let listed = list(&backups);
        assert_eq!(listed.len(), 1);
        assert!(is_backup_dir(&backups) && !is_backup_dir(&root));

        let other = dir.path().join("restored");
        restore(&listed[0].path, &other).unwrap();
        assert!(restore(&listed[0].path, &other).is_err(), "not over a library");
        let back = Library::open(&other).unwrap();
        assert_eq!(back.store.read().unwrap().file_count().unwrap(), 1);
        // The files stayed where they were, and the restored library uses them.
        assert_eq!(back.layout().files_root(), lib.layout().files_root());
        assert_eq!(back.config().backup.dir.as_deref(), Some(backups.as_path()));
    }

    #[test]
    fn old_backups_are_pruned() {
        let dir = tempfile::tempdir().unwrap();
        for s in [100u64, 200, 300] {
            std::fs::write(dir.path().join(format!("{PREFIX}{}.{EXT}", stamp(s))), b"x").unwrap();
        }
        std::fs::write(dir.path().join("notes.txt"), b"x").unwrap();
        let lib = Library::init(dir.path().join("lib")).unwrap();
        lib.backup(dir.path(), 2).unwrap();
        let left = list(dir.path());
        assert_eq!(left.len(), 2);
        assert_eq!(left[1].created_s, 300);
        assert!(dir.path().join("notes.txt").exists());
    }
}
