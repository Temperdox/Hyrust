//! `hyrust.toml`, the optional per-library configuration.

use std::path::{Path, PathBuf};

use hyrust_core::FileStoreLayout;
use serde::{Deserialize, Serialize};

use crate::{LibraryError, Result};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LibraryConfig {
    /// Where files live. Defaults to `<root>/files`.
    pub files_root: Option<PathBuf>,
    /// Where thumbnails live. Defaults to `<root>/thumbnails`.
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
}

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

    pub fn save(&self, root: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self).map_err(|e| LibraryError::Config(e.to_string()))?;
        std::fs::write(Self::path(root), text)?;
        Ok(())
    }

    pub fn layout(&self, root: &Path) -> FileStoreLayout {
        FileStoreLayout::new(
            self.files_root
                .clone()
                .unwrap_or_else(|| root.join("files")),
            self.thumbs_root
                .clone()
                .unwrap_or_else(|| root.join("thumbnails")),
        )
    }
}
