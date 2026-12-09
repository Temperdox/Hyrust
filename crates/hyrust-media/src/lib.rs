//! Media handling: hashing, type detection, probing, thumbnails and
//! perceptual hashes.
//!
//! Everything here is pure Rust. Video goes through an ffmpeg sidecar
//! (`video`): the binaries run as child processes, nothing is linked.

pub mod colour;
pub mod hash;
pub mod phash;
pub mod quality;
pub mod sniff;
pub mod thumb;
pub mod video;

use hyrust_core::Mime;
use thiserror::Error;

pub use colour::colour_signature;
pub use hash::{FileHashes, MultiHasher, hash_bytes, hash_file, hash_reader};
pub use phash::{phash_from_bytes, phash_image};
pub use sniff::{detect_mime, probe};
pub use thumb::{
    Thumbnail, ThumbnailEncoder, ThumbnailFormat, ThumbnailOptions, available_encoders,
    encoder_for, make_thumbnail, thumbnail_from_image,
};
pub use video::VideoTools;

#[derive(Debug, Error)]
pub enum MediaError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("image decode failed: {0}")]
    Image(#[from] image::ImageError),
    #[error("resize failed: {0}")]
    Resize(String),
    #[error("encode failed: {0}")]
    Encode(String),
    #[error("video: {0}")]
    Video(String),
    #[error("no thumbnail support for {0}")]
    Unsupported(Mime),
}

pub type Result<T> = std::result::Result<T, MediaError>;

/// Dimensions and frame count discovered by probing a file header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProbeInfo {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub num_frames: Option<u32>,
    pub duration_ms: Option<u64>,
    pub has_audio: Option<bool>,
}
