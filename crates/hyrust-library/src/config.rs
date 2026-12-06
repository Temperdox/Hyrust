//! `hyrust.toml`, the optional per-library configuration.

use std::path::{Component, Path, PathBuf};

use hyrust_core::FileStoreLayout;
use serde::{Deserialize, Serialize};

use crate::{LibraryError, Result};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LibraryConfig {
    /// Where files live. Defaults to `<root>/files`. A relative path is
    /// read from the library's folder, so a library and its files on one
    /// external drive keep working when the drive's letter changes.
    pub files_root: Option<PathBuf>,
    /// Where thumbnails live. Defaults to `<root>/thumbnails`. Relative
    /// paths as for `files_root`.
    pub thumbs_root: Option<PathBuf>,
    /// The ffmpeg binary (or the folder holding ffmpeg and ffprobe) used
    /// for video thumbnails. Defaults to beside the running executable,
    /// then `PATH`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ffmpeg: Option<PathBuf>,
    /// The owner has been past the welcome screen (an empty library then
    /// stays empty without asking again).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub welcomed: bool,
    /// Copies of the database kept elsewhere.
    #[serde(default, skip_serializing_if = "BackupConfig::is_unset")]
    pub backup: BackupConfig,
}

/// `[backup]`: where copies of the database go and how many are kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupConfig {
    /// The folder backups are written to; none: no backups.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// A new backup when the newest is older than this. 0: only by hand.
    pub every_hours: u32,
    /// How many backups to keep; older ones are removed.
    pub keep: u32,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self { dir: None, every_hours: 24, keep: 7 }
    }
}

impl BackupConfig {
    fn is_unset(&self) -> bool {
        *self == Self::default()
    }
}

/// The keys of `hyrust.toml` this struct owns; every other key or table
/// (`[network]`, read by the daemon) is left as it is on save.
const OWN_KEYS: [&str; 5] = ["files_root", "thumbs_root", "ffmpeg", "welcomed", "backup"];

impl LibraryConfig {
    pub fn path(root: &Path) -> PathBuf {
        root.join("hyrust.toml")
    }

    pub fn load(root: &Path) -> Result<Self> {
        let p = Self::path(root);
        if !p.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&p)?;
        toml::from_str(&text).map_err(|e| LibraryError::Config(format!("{}: {e}", p.display())))
    }

    /// Write these settings, keeping what else the file holds (the
    /// daemon's `[network]` table). Comments are not kept.
    pub fn save(&self, root: &Path) -> Result<()> {
        let p = Self::path(root);
        let bad = |e: &dyn std::fmt::Display| LibraryError::Config(format!("{}: {e}", p.display()));
        let mut doc: toml::Table = match std::fs::read_to_string(&p) {
            Ok(text) => toml::from_str(&text).map_err(|e| bad(&e))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
            Err(e) => return Err(e.into()),
        };
        let own = toml::Table::try_from(self).map_err(|e| bad(&e))?;
        for k in OWN_KEYS {
            doc.remove(k);
        }
        // Plain values first: a key written after a table would belong to it.
        let mut out = toml::Table::new();
        for (k, v) in own.into_iter().chain(doc) {
            out.insert(k, v);
        }
        let text = toml::to_string_pretty(&out).map_err(|e| bad(&e))?;
        crate::write::write_atomic(&p, text.as_bytes())?;
        Ok(())
    }

    pub fn layout(&self, root: &Path) -> FileStoreLayout {
        let at = |p: &Option<PathBuf>, default: &str| match p {
            Some(p) => resolve(root, p),
            None => root.join(default),
        };
        FileStoreLayout::new(at(&self.files_root, "files"), at(&self.thumbs_root, "thumbnails"))
    }
}

/// `path` as it is when absolute, else read from `root`, with `..` folded
/// away so it shows as a plain path.
pub fn resolve(root: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    let mut out = root.to_path_buf();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// How to write `target` in a library at `root` so both can move together:
/// relative to `root` when they share a drive (Windows) or a folder below
/// `/` (elsewhere), else as it is.
pub fn portable(root: &Path, target: &Path) -> PathBuf {
    if !root.is_absolute() || !target.is_absolute() {
        return target.to_path_buf();
    }
    let same = |a: &Component, b: &Component| {
        if cfg!(windows) {
            a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
        } else {
            a == b
        }
    };
    let (r, t): (Vec<Component>, Vec<Component>) = (root.components().collect(), target.components().collect());
    let shared = r.iter().zip(&t).take_while(|(a, b)| same(a, b)).count();
    // The drive and its root on Windows; `/` and one folder elsewhere.
    if shared < 2 {
        return target.to_path_buf();
    }
    let mut out = PathBuf::new();
    for _ in shared..r.len() {
        out.push("..");
    }
    for c in &t[shared..] {
        out.push(c);
    }
    if out.as_os_str().is_empty() { PathBuf::from(".") } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_keeps_the_daemons_tables() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(LibraryConfig::path(dir.path()), "welcomed = false\n\n[network]\nproxy = \"socks5h://127.0.0.1:1080\"\n").unwrap();
        let mut c = LibraryConfig::load(dir.path()).unwrap();
        c.welcomed = true;
        c.backup.dir = Some(PathBuf::from("backups"));
        c.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(LibraryConfig::path(dir.path())).unwrap();
        let doc: toml::Table = toml::from_str(&text).unwrap();
        assert_eq!(doc["network"]["proxy"].as_str(), Some("socks5h://127.0.0.1:1080"), "{text}");
        assert_eq!(doc["welcomed"].as_bool(), Some(true));
        let back = LibraryConfig::load(dir.path()).unwrap();
        assert_eq!(back.backup.dir, Some(PathBuf::from("backups")));
        assert_eq!(back.backup.keep, 7);
        // Clearing a setting takes its key out again.
        LibraryConfig::default().save(dir.path()).unwrap();
        let doc: toml::Table = toml::from_str(&std::fs::read_to_string(LibraryConfig::path(dir.path())).unwrap()).unwrap();
        assert!(!doc.contains_key("welcomed") && !doc.contains_key("backup") && doc.contains_key("network"));
    }

    #[cfg(windows)]
    #[test]
    fn paths_on_one_drive_are_kept_relative() {
        let root = Path::new(r"E:\Hydrus\db\hyrust");
        assert_eq!(portable(root, Path::new(r"E:\Hydrus\db\client_files")), Path::new(r"..\client_files"));
        assert_eq!(portable(root, Path::new(r"e:\media")), Path::new(r"..\..\..\media"));
        assert_eq!(portable(root, Path::new(r"E:\Hydrus\db\hyrust\files")), Path::new("files"));
        assert_eq!(portable(root, Path::new(r"D:\media")), Path::new(r"D:\media"));
        // The same library on another letter finds its files.
        let moved = Path::new(r"F:\Hydrus\db\hyrust");
        assert_eq!(resolve(moved, Path::new(r"..\client_files")), Path::new(r"F:\Hydrus\db\client_files"));
        assert_eq!(resolve(moved, Path::new(r"D:\media")), Path::new(r"D:\media"));
        let c = LibraryConfig { files_root: Some(PathBuf::from(r"..\client_files")), ..Default::default() };
        assert_eq!(c.layout(moved).files_root(), Path::new(r"F:\Hydrus\db\client_files"));
    }

    #[cfg(not(windows))]
    #[test]
    fn paths_under_one_folder_are_kept_relative() {
        let root = Path::new("/Volumes/SSD/Hydrus/hyrust");
        assert_eq!(portable(root, Path::new("/Volumes/SSD/Hydrus/client_files")), Path::new("../client_files"));
        assert_eq!(portable(root, Path::new("/home/me/media")), Path::new("/home/me/media"));
        assert_eq!(resolve(Path::new("/mnt/x/Hydrus/hyrust"), Path::new("../client_files")), Path::new("/mnt/x/Hydrus/client_files"));
    }
}
