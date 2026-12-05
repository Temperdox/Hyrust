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
