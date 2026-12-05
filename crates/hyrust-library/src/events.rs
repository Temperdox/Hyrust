//! Change notifications.
//!
//! Every mutation the library commits is announced to subscribers as a
//! [`LibraryEvent`]. The daemon forwards them to `GET /events`, so the web
//! UI, agents and external viewers (a booru front end, say) update the
//! moment something changes instead of polling or copying the database.
//! Hydrus needed its database backed up and the client locked before another
//! program could read it; here the daemon is the only process touching the
//! store and everyone else reads through the API and listens.

use std::sync::atomic::{AtomicU64, Ordering};

use hyrust_api_types::{Change, ChangedField, LibraryEvent};
use hyrust_core::{FileId, now_ms};
use tokio::sync::broadcast;

use crate::Library;

/// How many events a slow subscriber may fall behind before it is told to
/// resynchronise.
const CAPACITY: usize = 4096;

pub struct EventBus {
    tx: broadcast::Sender<LibraryEvent>,
    seq: AtomicU64,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(CAPACITY);
        Self {
            tx,
            seq: AtomicU64::new(0),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<LibraryEvent> {
        self.tx.subscribe()
    }

    /// The sequence number of the last event sent.
    pub fn seq(&self) -> u64 {
        self.seq.load(Ordering::Relaxed)
    }

    pub fn send(&self, change: Change, client: Option<String>) -> LibraryEvent {
        let ev = LibraryEvent {
            seq: self.seq.fetch_add(1, Ordering::Relaxed) + 1,
            at_ms: now_ms(),
            client,
            change,
        };
        // No subscribers is not an error.
        let _ = self.tx.send(ev.clone());
        ev
    }
}

impl Library {
    /// Listen for changes. The receiver reports `Lagged` if it falls more
    /// than a few thousand events behind; refetch everything then.
    pub fn subscribe(&self) -> broadcast::Receiver<LibraryEvent> {
        self.events.subscribe()
    }

    pub fn event_seq(&self) -> u64 {
        self.events.seq()
    }

    pub fn emit(&self, change: Change) {
        self.events.send(change, None);
    }

    /// Announce a change made on behalf of `client`, so that client can
    /// ignore the echo.
    pub fn emit_by(&self, change: Change, client: Option<&str>) {
        self.events.send(change, client.map(str::to_string));
    }

    pub(crate) fn emit_files_changed(&self, ids: &[FileId], field: ChangedField) {
        if !ids.is_empty() {
            self.emit(Change::FilesChanged {
                ids: ids.iter().map(|f| f.raw()).collect(),
                field,
            });
        }
    }
}
