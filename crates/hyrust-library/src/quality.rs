//! The quality scan: which pictures hold little detail, because they are
//! small, or because they are large but were blown up from something
//! small.
//!
//! The scan looks at each picture once and keeps two numbers for it: the
//! enlargement it estimates (see `hyrust_media::quality`) and the long
//! side the picture's detail is worth, which is its long side divided by
//! that. A 4000 px picture enlarged four times and a 1000 px picture at
//! its own size both hold a 1000 px picture's detail. Two search terms
//! read them:
//!
//! - `system:detail<600` (also `<=`, `>`, `>=`): by the long side the
//!   detail is worth, so small pictures and blown-up ones come together;
//! - `system:enlarged>=2` (also `>`, `<`, `<=`): by the estimated
//!   enlargement alone.
//!
//! Only scanned files match either. Videos and files that will not decode
//! are marked as looked at and match nothing.

use std::sync::atomic::{AtomicBool, Ordering};

use hyrust_api_types::QualityStats;
use hyrust_core::FileId;
use roaring::RoaringBitmap;

use crate::{Library, LibraryError, Result};

/// One scan at a time, and a way to stop it.
static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

/// The scan's own threads: half the cores.
fn scan_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let n = std::thread::available_parallelism().map(|n| n.get() / 2).unwrap_or(1).max(1);
        rayon::ThreadPoolBuilder::new().num_threads(n).thread_name(|i| format!("quality-{i}")).build().expect("a thread pool")
    })
}

fn pack(detail: u32, factor10: u32) -> u32 {
    detail.min(0x00ff_ffff) | (factor10.min(255) << 24)
}

fn unpack(v: u32) -> (u32, u32) {
    (v & 0x00ff_ffff, v >> 24)
}

/// A comparison in a search term: `<600`, `>=2`.
fn comparison(rest: &str) -> Option<(&str, f64)> {
    let rest = rest.trim();
    let op = ["<=", ">=", "<", ">", "="].into_iter().find(|op| rest.starts_with(op))?;
    let n: f64 = rest[op.len()..].trim().trim_end_matches("px").trim_end_matches('x').trim().parse().ok()?;
    Some((op, n))
}

fn holds(op: &str, value: f64, n: f64) -> bool {
    match op {
        "<" => value < n,
        "<=" => value <= n,
        ">" => value > n,
        ">=" => value >= n,
        _ => (value - n).abs() < 1e-9,
    }
}

impl Library {
    /// The files a quality term names, or None when the term is not one.
    pub(crate) fn quality_term(&self, body: &str) -> Result<Option<RoaringBitmap>> {
        let body = body.trim();
        let (rest, by_detail) = match (body.strip_prefix("system:detail"), body.strip_prefix("system:enlarged")) {
            (Some(r), _) => (r, true),
            (_, Some(r)) => (r, false),
            _ => return Ok(None),
        };
        let (op, n) = comparison(rest).ok_or_else(|| LibraryError::Invalid(format!("{body:?}: write it as system:detail<600 or system:enlarged>=2")))?;
        let mut out = RoaringBitmap::new();
        for (file, found) in self.store.read()?.quality_all()? {
            let (detail, factor10) = unpack(found);
            if factor10 == 0 {
                continue;
            }
            let value = if by_detail { f64::from(detail) } else { f64::from(factor10) / 10.0 };
            if holds(op, value, n) {
                out.insert(file);
            }
        }
        Ok(Some(out))
    }

    pub fn quality_stats(&self) -> Result<QualityStats> {
        let read = self.store.read()?;
        let mine = read.domain_bitmap(self.my_files()?.id)?;
        let (mut scanned, mut enlarged) = (0u64, 0u64);
        for (file, found) in read.quality_all()? {
            if mine.contains(file) {
                scanned += 1;
                if unpack(found).1 >= 15 {
                    enlarged += 1;
                }
            }
        }
        Ok(QualityStats { files: mine.len(), scanned, enlarged, running: RUNNING.load(Ordering::Relaxed) })
    }

    /// Look at up to `limit` files the scan has not seen. Returns how many
    /// it looked at; 0 when none are left.
    pub fn quality_scan_step(&self, limit: usize) -> Result<usize> {
        let todo: Vec<u32> = {
            let read = self.store.read()?;
            let mut left = read.domain_bitmap(self.my_files()?.id)?;
            for (file, _) in read.quality_all()? {
                left.remove(file);
            }
            left.iter().take(limit).collect()
        };
        // Reading and measuring is the work, and each picture is its own:
        // done on half the cores, so the rest of Hyrust stays quick.
        use rayon::prelude::*;
        let found: Vec<(u32, u32)> = scan_pool().install(|| todo.par_iter().map(|id| (*id, self.quality_of(FileId::new(*id)).unwrap_or(0))).collect());
        let mut w = self.store.write()?;
        for (id, v) in &found {
            w.set_quality(*id, *v)?;
        }
        w.commit()?;
        Ok(found.len())
    }

    /// One file's finding, packed; 0 when there is nothing to say.
    fn quality_of(&self, id: FileId) -> Result<u32> {
        let Some((path, mime)) = self.content_path(id)? else {
            return Ok(0);
        };
        if !mime.is_image() {
            return Ok(0);
        }
        let Ok(bytes) = std::fs::read(&path) else {
            return Ok(0);
        };
        let Some((factor, long)) = hyrust_media::quality::blow_up_of(&bytes) else {
            return Ok(0);
        };
        let detail = (long as f32 / factor).round() as u32;
        Ok(pack(detail.max(1), ((factor * 10.0).round() as u32).max(10)))
    }

    /// Scan until nothing is left or [`Library::quality_scan_stop`] is
    /// called. False when a scan was already running. `again` forgets what
    /// was found before.
    pub fn quality_scan(&self, again: bool) -> Result<bool> {
        if RUNNING.swap(true, Ordering::SeqCst) {
            return Ok(false);
        }
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                RUNNING.store(false, Ordering::SeqCst);
            }
        }
        let _reset = Reset;
        STOP.store(false, Ordering::SeqCst);
        if again {
            let mut w = self.store.write()?;
            w.clear_quality()?;
            w.commit()?;
        }
        while !STOP.load(Ordering::SeqCst) && self.quality_scan_step(96)? > 0 {}
        Ok(true)
    }

    pub fn quality_scan_stop(&self) {
        STOP.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn findings_pack_and_terms_compare() {
        assert_eq!(unpack(pack(1000, 40)), (1000, 40));
        assert_eq!(comparison("<600"), Some(("<", 600.0)));
        assert_eq!(comparison(" >= 2x"), Some((">=", 2.0)));
        assert_eq!(comparison("600"), None);
        assert!(holds("<", 599.0, 600.0) && !holds("<", 600.0, 600.0) && holds(">=", 2.0, 2.0));
    }
}
