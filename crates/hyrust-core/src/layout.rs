//! On-disk layout of the content-addressed file store.
//!
//! Identical to Hydrus: files live in `f00` through `fff` and thumbnails in
//! `t00` through `tff`, selected by the first two hex characters of the SHA256.
//! A Hydrus `client_files` directory can therefore be adopted in place.

use std::io;
use std::path::{Path, PathBuf};

use crate::{Mime, Sha256};

#[derive(Clone, Debug)]
pub struct FileStoreLayout {
    files_root: PathBuf,
    thumbs_root: PathBuf,
}

impl FileStoreLayout {
    /// Files and thumbnails under one root, as Hydrus does by default.
    pub fn single_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            files_root: root.clone(),
            thumbs_root: root,
        }
    }

    pub fn new(files_root: impl Into<PathBuf>, thumbs_root: impl Into<PathBuf>) -> Self {
        Self {
            files_root: files_root.into(),
            thumbs_root: thumbs_root.into(),
        }
    }

    pub fn files_root(&self) -> &Path {
        &self.files_root
    }

    pub fn thumbs_root(&self) -> &Path {
        &self.thumbs_root
    }

    pub fn file_path(&self, hash: &Sha256, mime: Mime) -> PathBuf {
        let hex = hash.to_hex();
        let mut path = self.files_root.join(format!("f{}", &hex[..2]));
        let ext = mime.extension();
        if ext.is_empty() {
            path.push(hex);
        } else {
            path.push(format!("{hex}.{ext}"));
        }
        path
    }

    pub fn thumbnail_path(&self, hash: &Sha256) -> PathBuf {
        let hex = hash.to_hex();
        self.thumbs_root
            .join(format!("t{}", &hex[..2]))
            .join(format!("{hex}.thumbnail"))
    }

    /// The smaller copy of a large picture that a viewer shows while the
    /// picture itself is still on its way. Kept beside the thumbnail.
    pub fn preview_path(&self, hash: &Sha256) -> PathBuf {
        let hex = hash.to_hex();
        self.thumbs_root
            .join(format!("t{}", &hex[..2]))
            .join(format!("{hex}.preview"))
    }

    /// All 256 file prefixes, `f00` to `fff`.
    pub fn file_prefixes() -> impl Iterator<Item = String> {
        (0u16..256).map(|i| format!("f{i:02x}"))
    }

    /// All 256 thumbnail prefixes, `t00` to `tff`.
    pub fn thumb_prefixes() -> impl Iterator<Item = String> {
        (0u16..256).map(|i| format!("t{i:02x}"))
    }

    /// Create every fan-out directory.
    pub fn create_dirs(&self) -> io::Result<()> {
        for p in Self::file_prefixes() {
            std::fs::create_dir_all(self.files_root.join(p))?;
        }
        for p in Self::thumb_prefixes() {
            std::fs::create_dir_all(self.thumbs_root.join(p))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_follow_hydrus_layout() {
        let layout = FileStoreLayout::single_root("/store");
        let hash = Sha256([0xab; 32]);
        let file = layout.file_path(&hash, Mime::ImageJpeg);
        assert!(file.ends_with(Path::new("fab").join(format!("{}.jpg", hash.to_hex()))));
        let thumb = layout.thumbnail_path(&hash);
        assert!(thumb.ends_with(Path::new("tab").join(format!("{}.thumbnail", hash.to_hex()))));
    }
}
