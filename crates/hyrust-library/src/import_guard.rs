//! What may be read as a file to import.
//!
//! A path can name things that are no media at all: the system's own
//! made-up files, some of which say they are 0 bytes and never end (one
//! filled the server's memory and, its job kept, ended it again at every
//! start, 2026-12-17), or Hyrust's own database. So a file is opened only
//! when it is an ordinary one, its first bytes must be those of media, and
//! no more is read than it said it holds.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use hyrust_core::{Mime, MimeGroup};
use hyrust_media::detect_mime;

use crate::{LibraryError, Result};

/// The largest file taken into the library, which is read whole.
pub const LARGEST_FILE: u64 = 4 * 1024 * 1024 * 1024;

/// Enough of a file to tell what it is.
const HEAD: usize = 64 * 1024;

/// Folders whose files are the system's own, not data on a disk.
fn of_the_system(path: &Path) -> bool {
    cfg!(unix) && ["/proc", "/sys", "/dev"].iter().any(|d| path.starts_with(d))
}

/// Whether a folder is the whole computer: `/`, or the drive Windows is on.
fn whole_computer(path: &Path) -> bool {
    if path.parent().is_some() {
        return false;
    }
    if cfg!(windows) {
        let shown = path.to_string_lossy().trim_start_matches(r"\\?\").to_lowercase();
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).to_lowercase();
        return shown.starts_with(&system);
    }
    true
}

/// Why a folder is no place to keep backups in, if it is not: the top of a
/// drive that holds the system, the system's own, or not to be written to.
/// It is made when it is not there.
pub fn check_keep_in(dir: &Path) -> std::result::Result<(), String> {
    let no = |why: String| Err(format!("{}: {why}", dir.display()));
    if whole_computer(dir) || of_the_system(dir) {
        return no("choose a folder of its own for the backups".into());
    }
    if dir.exists() && !dir.is_dir() {
        return no("this is a file, not a folder".into());
    }
    if let Err(e) = std::fs::create_dir_all(dir) {
        return no(format!("the folder cannot be made ({e})"));
    }
    let probe = dir.join(format!(".hyrust-write-test-{}", std::process::id()));
    if let Err(e) = std::fs::write(&probe, b"") {
        return no(format!("Hyrust may not write there ({e})"));
    }
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// Whether a folder is worth going into when looking for files.
pub(crate) fn may_enter(path: &Path) -> bool {
    !of_the_system(path)
}

/// Refuse folders no one means: the whole computer, or the system's own.
pub(crate) fn check_start(path: &Path) -> Result<()> {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if real.is_dir() && whole_computer(&real) {
        return Err(LibraryError::Invalid(format!("{} is the whole computer: choose the folder your files are in", path.display())));
    }
    if of_the_system(&real) {
        return Err(LibraryError::NotMedia(format!("{} belongs to the system and holds no files to import", path.display())));
    }
    Ok(())
}

fn is_media(mime: Mime) -> bool {
    !matches!(mime.group(), MimeGroup::Unknown | MimeGroup::Internal)
}

/// Whether the file is media: by its first bytes, or, for the kinds those
/// do not tell (a drawing program's own files, svg), by its name.
fn looks_like_media(head: &[u8], path: &Path) -> bool {
    let by_name = || path.extension().and_then(|e| Mime::from_extension(&e.to_string_lossy()));
    match detect_mime(head) {
        Mime::ApplicationOctetStream | Mime::TextPlain => by_name().is_some_and(is_media),
        m => is_media(m),
    }
}

/// Read a file to import. `library` is the library's own folder and
/// `store` the folder in it (or elsewhere) that holds its files.
pub(crate) fn read(path: &Path, library: &Path, store: &Path) -> Result<Vec<u8>> {
    let no = |why: String| LibraryError::NotMedia(format!("{}: {why}", path.display()));
    let real = std::fs::canonicalize(path)?;
    if of_the_system(&real) {
        return Err(no("belongs to the system".into()));
    }
    let within = |dir: &Path| std::fs::canonicalize(dir).is_ok_and(|d| real.starts_with(d));
    if within(library) && !within(store) {
        return Err(no("is part of Hyrust's own library".into()));
    }
    // asked before opening: opening a pipe waits for whoever writes to it
    if !std::fs::metadata(&real)?.is_file() {
        return Err(no("not an ordinary file".into()));
    }
    let mut file = File::open(&real)?;
    let says = file.metadata()?.len();
    if says == 0 {
        return Err(no("empty".into()));
    }
    if says > LARGEST_FILE {
        return Err(no(format!("{:.1} GB; files over {} GB are not imported", says as f64 / (1u64 << 30) as f64, LARGEST_FILE >> 30)));
    }
    let mut bytes = Vec::with_capacity(HEAD.min(says as usize));
    file.by_ref().take(HEAD as u64).read_to_end(&mut bytes)?;
    if !looks_like_media(&bytes, &real) {
        return Err(no("not a picture, video, sound or another kind of file Hyrust keeps".into()));
    }
    bytes.reserve_exact((says as usize).saturating_sub(bytes.len()));
    let left = (says + 1).saturating_sub(bytes.len() as u64);
    file.take(left).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > says {
        return Err(no("holds more than it says, or is still being written".into()));
    }
    Ok(bytes)
}

/// Where [`Library`](crate::Library) reads an import from.
impl crate::Library {
    pub(crate) fn read_import(&self, path: &Path) -> Result<Vec<u8>> {
        read(path, self.root(), self.layout().files_root())
    }
}

/// Files over this size are prepared one at a time, so a folder of large
/// videos does not hold one in memory per processor.
pub(crate) fn is_large(path: &PathBuf) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() > 256 * 1024 * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";

    fn said(r: Result<Vec<u8>>) -> String {
        match r {
            Err(LibraryError::NotMedia(s)) => s,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn media_is_read_whole_and_nothing_else_is() {
        let dir = tempfile::tempdir().unwrap();
        let (lib, store) = (dir.path().join("lib"), dir.path().join("lib/files"));
        std::fs::create_dir_all(&store).unwrap();
        let put = |name: &str, bytes: &[u8]| {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };
        let mut big = PNG.to_vec();
        big.resize(HEAD * 3 + 7, 1);
        assert_eq!(read(&put("a.png", &big), &lib, &store).unwrap(), big);
        // the kinds only a name tells
        assert!(read(&put("drawing.svg", b"<svg xmlns='x'/>"), &lib, &store).is_ok());
        for (name, bytes) in [("passwd", &b"root:x:0:0\n"[..]), ("notes.txt", b"hello"), ("state.redb", b"redb\x1a\x0a\xa9\x0d\x0a\0\0"), ("page.html", b"<!DOCTYPE html><html></html>")] {
            assert!(said(read(&put(name, bytes), &lib, &store)).contains("not a picture"), "{name}");
        }
        assert!(said(read(&put("none.png", b""), &lib, &store)).contains("empty"));
        assert!(said(read(dir.path(), &lib, &store)).contains("ordinary"));
        // Hyrust's own folder, whatever the file; its store is media already
        assert!(said(read(&put("lib/cover.png", PNG), &lib, &store)).contains("own library"));
        assert!(read(&put("lib/files/x.png", PNG), &lib, &store).is_ok());
    }

    #[test]
    fn a_file_over_the_limit_is_refused_by_its_size() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("huge.mp4");
        // a hole, not 4 GB on the disk, where the disk can
        let f = File::create(&p).unwrap();
        if f.set_len(LARGEST_FILE + 1).is_ok() {
            assert!(said(read(&p, Path::new("/none"), Path::new("/none"))).contains("over 4 GB"));
        }
    }

    #[test]
    fn the_whole_computer_is_not_a_folder_to_import() {
        let root = if cfg!(windows) { std::env::var("SystemDrive").unwrap() + "\\" } else { "/".into() };
        assert!(matches!(check_start(Path::new(&root)), Err(LibraryError::Invalid(_))));
        assert!(check_start(tempfile::tempdir().unwrap().path()).is_ok());
    }

    #[test]
    fn backups_need_a_folder_that_can_be_written() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a-file");
        std::fs::write(&file, b"x").unwrap();
        assert!(check_keep_in(&file).unwrap_err().contains("is a file"));
        assert!(check_keep_in(&file.join("below")).is_err());
        let root = if cfg!(windows) { std::env::var("SystemDrive").unwrap() + "\\" } else { "/".into() };
        assert!(check_keep_in(Path::new(&root)).unwrap_err().contains("of its own"));
        let new = dir.path().join("new/backups");
        check_keep_in(&new).unwrap();
        assert_eq!(std::fs::read_dir(&new).unwrap().count(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_systems_files_are_never_opened() {
        for p in ["/proc/self/pagemap", "/proc/self/environ", "/dev/zero"] {
            assert!(said(read(Path::new(p), Path::new("/none"), Path::new("/none"))).contains("system"), "{p}");
        }
        assert!(crate::Library::collect_paths(&[PathBuf::from("/proc/self")]).is_err());
    }
}
