//! Core domain types shared by every Hyrust crate.
//!
//! This crate has no I/O and no heavy dependencies. It defines the vocabulary
//! the rest of the system speaks: content hashes, dense integer ids, tags with
//! namespaces, the mime enumeration (kept numerically identical to Hydrus so
//! migrated metadata maps one to one), and the on-disk file store layout.

pub mod colour;
pub mod games;
pub mod hash;
pub mod ids;
pub mod layout;
pub mod mime;
pub mod model;
pub mod tag;

pub use hash::{Blake3, HashParseError, Md5, Phash, Sha1, Sha256};
pub use ids::{FileId, ServiceId, TagId};
pub use layout::FileStoreLayout;
pub use mime::{Mime, MimeGroup};
pub use model::{
    AccessKeyRecord, DeletedFileRecord, DuplicateGroup, FileMeta, FileRecord, JobItemRecord,
    JobItemStatus, JobKind, JobLogLine, JobRecord, JobState, LogLevel, MappingChange, MappingEvent,
    MappingOp, NumericField, PageRecord, Permission, RatingValue, Role, ServiceKind, ServiceRecord,
    now_ms,
    InviteRecord, SessionRecord, UserRecord, UserSource, UserStatus,
};
pub use tag::{Tag, TagError};

/// The version this build calls itself, in the user agent and wherever a
/// version is reported: the release line of Cargo.toml and the day of the
/// commit it was built from (see build.rs).
pub const VERSION: &str = env!("HYRUST_VERSION");
