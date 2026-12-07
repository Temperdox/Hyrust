//! Rebuild every derived table from the canonical ones.
//!
//! This is the Hyrust answer to Hydrus's hours-long cache regeneration: drop
//! the derived tables, replay the mappings log once, scan the file records
//! once, and write the results.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use hyrust_core::{FileId, FileMeta, MappingEvent, MappingOp};
use redb::ReadableTable;
use roaring::RoaringBitmap;

use crate::meta_index::index_file_meta;
use crate::tables::{self, decode, encode, encode_bitmap};
use crate::{Result, Store};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RebuildReport {
    pub events_replayed: u64,
    pub tag_bitmaps_written: u64,
    pub deleted_tag_bitmaps_written: u64,
    pub file_tag_lists_written: u64,
    pub domain_bitmaps_written: u64,
    pub files_indexed: u64,
    pub elapsed_ms: u128,
}

impl Store {
    pub fn rebuild_index(&self) -> Result<RebuildReport> {
        let started = Instant::now();
        let mut report = RebuildReport::default();
        let txn = self.db.begin_write()?;

        tables::delete_derived(&txn)?;
        tables::create_derived(&txn)?;

        // Replay the log.
        let mut tag_bitmaps: BTreeMap<(u16, u32), RoaringBitmap> = BTreeMap::new();
        let mut deleted_bitmaps: BTreeMap<(u16, u32), RoaringBitmap> = BTreeMap::new();
        let mut file_tags: BTreeMap<(u16, u32), BTreeSet<u32>> = BTreeMap::new();
        {
            let log = txn.open_table(tables::MAPPINGS_LOG)?;
            for entry in log.iter()? {
                let (_, v) = entry?;
                let ev: MappingEvent = decode(v.value())?;
                report.events_replayed += 1;
                let key = (ev.service.raw(), ev.tag.raw());
                let bm = tag_bitmaps.entry(key).or_default();
                let del = deleted_bitmaps.entry(key).or_default();
                let set = file_tags
                    .entry((ev.service.raw(), ev.file.raw()))
                    .or_default();
                match ev.op {
                    MappingOp::Add => {
                        bm.insert(ev.file.raw());
                        del.remove(ev.file.raw());
                        set.insert(ev.tag.raw());
                    }
                    MappingOp::Remove => {
                        bm.remove(ev.file.raw());
                        del.insert(ev.file.raw());
                        set.remove(&ev.tag.raw());
                    }
                }
            }
        }
        {
            let mut t = txn.open_table(tables::TAG_BITMAPS)?;
            for (key, bm) in &tag_bitmaps {
                if !bm.is_empty() {
                    t.insert(key, encode_bitmap(bm)?.as_slice())?;
                    report.tag_bitmaps_written += 1;
                }
            }
        }
        {
            let mut t = txn.open_table(tables::DELETED_TAG_BITMAPS)?;
            for (key, bm) in &deleted_bitmaps {
                if !bm.is_empty() {
                    t.insert(key, encode_bitmap(bm)?.as_slice())?;
                    report.deleted_tag_bitmaps_written += 1;
                }
            }
        }
        {
            let mut t = txn.open_table(tables::FILE_TAGS)?;
            for (key, set) in &file_tags {
                if !set.is_empty() {
                    let v: Vec<u32> = set.iter().copied().collect();
                    t.insert(key, encode(&v)?.as_slice())?;
                    report.file_tag_lists_written += 1;
                }
            }
        }

        // Domain bitmaps from membership rows.
        let mut domains: BTreeMap<u16, RoaringBitmap> = BTreeMap::new();
        {
            let t = txn.open_table(tables::FILE_DOMAIN)?;
            for entry in t.iter()? {
                let (k, _) = entry?;
                let (svc, file) = k.value();
                domains.entry(svc).or_default().insert(file);
            }
        }
        {
            let mut t = txn.open_table(tables::DOMAIN_BITMAPS)?;
            for (svc, bm) in &domains {
                t.insert(*svc, encode_bitmap(bm)?.as_slice())?;
                report.domain_bitmaps_written += 1;
            }
        }

        // Metadata indexes from the file records.
        let files: Vec<(FileId, FileMeta)> = {
            let t = txn.open_table(tables::FILES)?;
            let mut v = Vec::new();
            for entry in t.iter()? {
                let (k, val) = entry?;
                v.push((FileId::new(k.value()), decode(val.value())?));
            }
            v
        };
        for (id, meta) in &files {
            index_file_meta(&txn, *id, meta, true)?;
            report.files_indexed += 1;
        }

        use std::sync::atomic::Ordering::SeqCst;
        self.generation.fetch_add(1, SeqCst);
        let done = txn.commit();
        self.generation.fetch_add(1, SeqCst);
        done?;
        report.elapsed_ms = started.elapsed().as_millis();
        Ok(report)
    }
}
