//! The database's file, shared between redb and the store.
//!
//! redb locks the file while it is open, and on Windows a lock on a file
//! keeps every other handle from reading it, so the open database cannot
//! be copied with an ordinary file copy. The store keeps hold of the same
//! backend redb uses and reads the file through it for backups.

use std::ops::Bound;
use std::sync::Arc;

use redb::backends::FileBackend;
use redb::{BackendError, StorageBackend};

#[derive(Clone, Debug)]
pub(crate) struct SharedFile(pub Arc<FileBackend>);

type R<T> = std::result::Result<T, BackendError>;

impl StorageBackend for SharedFile {
    fn len(&self) -> R<u64> {
        self.0.len()
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> R<()> {
        self.0.read(offset, out)
    }
    fn set_len(&self, len: u64) -> R<()> {
        self.0.set_len(len)
    }
    fn sync_data(&self) -> R<()> {
        self.0.sync_data()
    }
    fn write(&self, offset: u64, data: &[u8]) -> R<()> {
        self.0.write(offset, data)
    }
    fn close(&self) -> R<()> {
        self.0.close()
    }
    fn try_lock_range(&self, start: Bound<u64>, end: Bound<u64>) -> R<bool> {
        self.0.try_lock_range(start, end)
    }
    fn try_lock_shared_range(&self, start: Bound<u64>, end: Bound<u64>) -> R<bool> {
        self.0.try_lock_shared_range(start, end)
    }
    fn lock_range(&self, start: Bound<u64>, end: Bound<u64>) -> R<()> {
        self.0.lock_range(start, end)
    }
    fn lock_shared_range(&self, start: Bound<u64>, end: Bound<u64>) -> R<()> {
        self.0.lock_shared_range(start, end)
    }
    fn unlock_range(&self, start: Bound<u64>, end: Bound<u64>) -> R<()> {
        self.0.unlock_range(start, end)
    }
    fn query_lock_range(&self, start: Bound<u64>, end: Bound<u64>) -> R<bool> {
        self.0.query_lock_range(start, end)
    }
}
