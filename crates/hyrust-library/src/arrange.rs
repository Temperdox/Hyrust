//! Arranging files: moving them in the newest-first order.
//!
//! The user's case: a subscription fetches a comic out of order, and every
//! view sorted by import time, in this interface and in any viewer that
//! reads the library, shows it out of order. Dragging the pages into place
//! must fix it everywhere, so arranging is not a page-local list: it edits
//! the moved files' import times so they sit between their new neighbours.
//! Files imported in one burst share a millisecond, so when there is no room
//! between the anchor and its neighbour the files on the far side are nudged
//! by a millisecond each until a gap appears. Import dates stay honest to
//! within the burst; moving a file across years changes its date, which is
//! what putting it there in a newest-first list means.

use hyrust_api_types::{Change, ChangedField, Place};
use hyrust_core::FileId;
use roaring::RoaringBitmap;

use crate::{Library, LibraryError, Result};

/// The most files one drag may move.
pub const MAX_MOVE: usize = 10_000;
/// Spacing used when there is no neighbour on the far side.
const OPEN_STEP_MS: u64 = 1000;

impl Library {
    /// Place `ids` (given newest first) immediately newer or older than
    /// `anchor`, keeping their relative order. Returns every file whose
    /// import time changed, with its new time.
    pub fn arrange_files(
        &self,
        ids: &[FileId],
        anchor: FileId,
        place: Place,
    ) -> Result<Vec<(FileId, u64)>> {
        let mut moved: Vec<FileId> = Vec::with_capacity(ids.len());
        let mut set = RoaringBitmap::new();
        for id in ids {
            if *id != anchor && set.insert(id.raw()) {
                moved.push(*id);
            }
        }
        if moved.is_empty() {
            return Ok(Vec::new());
        }
        if moved.len() > MAX_MOVE {
            return Err(LibraryError::Invalid(format!(
                "at most {MAX_MOVE} files can be arranged at once"
            )));
        }
        let n = moved.len() as u64;
        let read = self.store.read()?;
        let t = read
            .file(anchor)?
            .ok_or_else(|| LibraryError::NoSuchFile(anchor.to_string()))?
            .meta
            .import_time_ms;
        for id in &moved {
            if read.file(*id)?.is_none() {
                return Err(LibraryError::NoSuchFile(id.to_string()));
            }
        }

        // The window the block must fit in, exclusive on both ends, and the
        // files beyond it that may have to make room.
        let mut changes: Vec<(FileId, u64)> = Vec::new();
        let (lo, hi) = match place {
            Place::Newer => {
                let next = read.import_time_neighbour(t, true, &set)?.map(|(_, v)| v);
                (t, next.unwrap_or(t + OPEN_STEP_MS * (n + 1)))
            }
            Place::Older => {
                let prev = read.import_time_neighbour(t, false, &set)?.map(|(_, v)| v);
                (prev.unwrap_or(t.saturating_sub(OPEN_STEP_MS * (n + 1))), t)
            }
        };
        let gap = hi.saturating_sub(lo);
        let block: Vec<u64> = if gap > n {
            let step = gap / (n + 1);
            (1..=n).map(|k| lo + step * k).collect()
        } else {
            match place {
                Place::Newer => {
                    // Block takes t+1..=t+n; everything at or above t+1 on
                    // the newer side shifts up until a gap appears.
                    let mut prev = t + n;
                    for (f, v) in read.files_by_import_time(t + 1, true, &set)? {
                        if v > prev {
                            break;
                        }
                        prev += 1;
                        changes.push((f, prev));
                    }
                    (1..=n).map(|k| t + k).collect()
                }
                Place::Older => {
                    let mut prev = t.saturating_sub(n);
                    for (f, v) in read.files_by_import_time(t.saturating_sub(1), false, &set)? {
                        if v < prev {
                            break;
                        }
                        prev = prev.saturating_sub(1);
                        changes.push((f, prev));
                    }
                    (1..=n).map(|k| t.saturating_sub(k)).collect()
                }
            }
        };
        drop(read);
        // `block` is oldest first; `moved` is newest first.
        for (id, time) in moved.iter().zip(block.iter().rev()) {
            changes.push((*id, *time));
        }

        let mut w = self.store.write()?;
        for (id, time) in &changes {
            w.set_import_time(*id, *time)?;
        }
        w.commit()?;
        self.emit(Change::FilesChanged {
            ids: changes.iter().map(|(id, _)| id.raw()).collect(),
            field: ChangedField::Times,
        });
        Ok(changes)
    }
}
