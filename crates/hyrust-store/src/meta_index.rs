//! Derived indexes over file metadata: mime bitmaps, flag bitmaps and the
//! numeric range index. Shared by the write path and the rebuild.

use hyrust_core::{FileId, FileMeta, NumericField};
use redb::{ReadableTable, WriteTransaction};

use crate::Result;
use crate::modify_bitmap;
use crate::tables::{self, FLAG_HAS_AUDIO, FLAG_NO_AUDIO};

/// Add (or remove) every derived metadata entry for one file.
pub fn index_file_meta(
    txn: &WriteTransaction,
    id: FileId,
    meta: &FileMeta,
    add: bool,
) -> Result<()> {
    {
        let mut mimes = txn.open_table(tables::MIME_BITMAPS)?;
        modify_bitmap!(mimes, meta.mime.hydrus_id(), |bm| {
            if add {
                bm.insert(id.raw());
            } else {
                bm.remove(id.raw());
            }
        });
    }
    {
        let mut range = txn.open_table(tables::RANGE_INDEX)?;
        for field in NumericField::ALL {
            if let Some(v) = field.value_of(meta) {
                let key = (field.tag(), v, id.raw());
                if add {
                    range.insert(&key, ())?;
                } else {
                    range.remove(&key)?;
                }
            }
        }
    }
    if let Some(has_audio) = meta.has_audio {
        let name = if has_audio {
            FLAG_HAS_AUDIO
        } else {
            FLAG_NO_AUDIO
        };
        let mut flags = txn.open_table(tables::FLAG_BITMAPS)?;
        modify_bitmap!(flags, name, |bm| {
            if add {
                bm.insert(id.raw());
            } else {
                bm.remove(id.raw());
            }
        });
    }
    Ok(())
}
