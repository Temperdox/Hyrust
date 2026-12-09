//! Writing files into the store: to a temporary name beside the target,
//! then renamed over it. A reader never sees half a file, a crash leaves
//! no partial file that a later import would take for the real one, and
//! replacing a file needs write access to its folder only, so a daemon
//! running as its own user can replace thumbnails another program (Hydrus)
//! made in a shared file store.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A name in the same folder, so the rename never crosses filesystems.
fn temp_beside(path: &Path) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!(".{name}.tmp-{}-{n}", std::process::id()))
}

fn finish(tmp: &Path, path: &Path, written: std::io::Result<()>) -> std::io::Result<()> {
    match written.and_then(|()| std::fs::rename(tmp, path)) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(tmp);
            Err(e)
        }
    }
}

/// A temporary file `temp_beside` names, left by another run of the
/// program (one stopped hard, or by a power cut, between writing and
/// renaming). Only that exact pattern: nothing else in a shared store.
fn stale_temp(name: &str, own_pid: u32) -> bool {
    let Some(rest) = name.strip_prefix('.') else { return false };
    let Some((_, tail)) = rest.rsplit_once(".tmp-") else { return false };
    let Some((pid, n)) = tail.split_once('-') else { return false };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    digits(pid) && digits(n) && pid.parse::<u32>().is_ok_and(|p| p != own_pid)
}

/// Remove the stale temporary files (`stale_temp`) in `dirs`, when they
/// are older than `min_age` too. Gives how many went.
pub fn clear_stale_temps(dirs: impl IntoIterator<Item = PathBuf>, min_age: std::time::Duration) -> usize {
    let pid = std::process::id();
    let mut cleared = 0;
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.filter_map(|e| e.ok()) {
            let name = e.file_name().to_string_lossy().into_owned();
            if !stale_temp(&name, pid) {
                continue;
            }
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= min_age);
            if old && e.file_type().is_ok_and(|t| t.is_file()) && std::fs::remove_file(e.path()).is_ok() {
                cleared += 1;
            }
        }
    }
    cleared
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = temp_beside(path);
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    finish(&tmp, path, written)
}

pub fn copy_atomic(src: &Path, path: &Path) -> std::io::Result<()> {
    let tmp = temp_beside(path);
    // flushing needs a handle open for writing (Windows insists)
    let written = std::fs::copy(src, &tmp)
        .and_then(|_| std::fs::OpenOptions::new().write(true).open(&tmp)?.sync_all());
    finish(&tmp, path, written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_another_runs_own_temporary_files_are_stale() {
        let me = 4242;
        assert!(stale_temp(".abc.thumbnail.tmp-17-3", me));
        assert!(stale_temp(".f00abc.jpg.tmp-99999-0", me));
        // this run's own, still being written
        assert!(!stale_temp(".abc.thumbnail.tmp-4242-3", me));
        // anything else, as Hydrus or a person might name it
        for name in ["abc.thumbnail", "abc.tmp", ".abc.tmp", ".abc.tmp-17", ".abc.tmp-x-3", "abc.thumbnail.tmp-17-3", ".hidden", "notes.txt"] {
            assert!(!stale_temp(name, me), "{name}");
        }
    }

    #[test]
    fn stale_temporary_files_are_cleared_when_old_enough() {
        let dir = tempfile::tempdir().unwrap();
        let stale = dir.path().join(".abc.thumbnail.tmp-1-0");
        let kept = [dir.path().join("abc.thumbnail"), dir.path().join(format!(".abc.thumbnail.tmp-{}-0", std::process::id()))];
        std::fs::write(&stale, b"half").unwrap();
        for k in &kept {
            std::fs::write(k, b"whole").unwrap();
        }
        // too young: a write of another program that may still be going on
        assert_eq!(clear_stale_temps([dir.path().to_path_buf()], std::time::Duration::from_secs(600)), 0);
        assert!(stale.exists());
        assert_eq!(clear_stale_temps([dir.path().to_path_buf()], std::time::Duration::ZERO), 1);
        assert!(!stale.exists());
        assert!(kept.iter().all(|k| k.exists()));
    }

    #[test]
    fn replaces_in_place_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t0").join("abc.thumbnail");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        write_atomic(&p, b"first").unwrap();
        write_atomic(&p, b"second").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"second");
        let src = dir.path().join("src.bin");
        std::fs::write(&src, b"copied").unwrap();
        let q = dir.path().join("t0").join("def.png");
        copy_atomic(&src, &q).unwrap();
        assert_eq!(std::fs::read(&q).unwrap(), b"copied");
        let names: Vec<_> = std::fs::read_dir(p.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        // a failed write cleans up after itself
        assert!(write_atomic(&dir.path().join("missing").join("x"), b"x").is_err());
    }
}
