use std::path::PathBuf;

use hyrust_core::{FileId, ServiceId, TagId};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error(transparent)]
    Database(#[from] redb::DatabaseError),
    #[error(transparent)]
    Transaction(#[from] redb::TransactionError),
    #[error(transparent)]
    Table(#[from] redb::TableError),
    #[error(transparent)]
    Storage(#[from] redb::StorageError),
    #[error(transparent)]
    Commit(#[from] redb::CommitError),
    #[error("record encoding failed: {0}")]
    Codec(#[from] postcard::Error),
    #[error("record encoding failed: {0}")]
    Json(#[from] serde_json::Error),
    #[error("bitmap encoding failed: {0}")]
    Bitmap(#[from] std::io::Error),
    #[error("{0}")]
    File(String),
    #[error("a store already exists at {0}")]
    AlreadyExists(PathBuf),
    #[error("store schema version {found} is newer than this build supports ({supported})")]
    SchemaTooNew { found: u64, supported: u64 },
    #[error("unknown service {0}")]
    UnknownService(ServiceId),
    #[error("unknown file {0}")]
    UnknownFile(FileId),
    #[error("unknown tag {0}")]
    UnknownTag(TagId),
    #[error("stored tag is malformed: {0}")]
    Tag(#[from] hyrust_core::TagError),
    #[error("store is corrupt: {0}")]
    Corrupt(String),
}
