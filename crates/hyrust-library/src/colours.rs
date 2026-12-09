//! Each file's colour signature, for the booru's ambient colour
//! (`hyrust_core::colour`): worked out in the background from the
//! thumbnail already on disk, kept in the store, and sent with every post
//! the booru lists. A server that does this says so (`colours` in a
//! listing), and the apps then leave it to it rather than each working it
//! out from the thumbnails they fetch.
//!
//! The daemon runs the passes in the background (`hyrustd`, `colour_worker`).
//! Only thumbnails that are there are read; none is made for this (a
//! video's comes when somebody looks at it, and its colour after that).

use hyrust_core::FileId;
use hyrust_core::colour::ColourSig;

use crate::{Library, Result};

/// The files held (in a file domain or the trash), as the library's stats
/// count them: the store keeps a record of files long gone too, and those
/// have no thumbnail to read.
fn held(read: &hyrust_store::ReadTxn) -> Result<roaring::RoaringBitmap> {
    let mut held = roaring::RoaringBitmap::new();
    for s in read.services()? {
        if s.kind.is_file_domain() {
            held |= &read.domain_bitmap(s.id)?;
        }
    }
    Ok(held)
}

/// How many files one pass looks at.
pub const BATCH: usize = 64;

/// What the daemon's colour worker is doing, for the settings to show:
/// `OFF` (the experiment is off, or no worker runs), `WORKING`, `DONE`
/// (every file with a thumbnail has its colour; new ones are done as
/// they come).
pub static WORKER: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(OFF);
pub const OFF: u8 = 0;
pub const WORKING: u8 = 1;
pub const DONE: u8 = 2;

impl Library {
    /// Work out the colour of up to `batch` files that have a thumbnail on
    /// disk and no colour yet. Gives how many were done; 0 when none is left
    /// (or none of those left has a thumbnail yet).
    pub fn colour_pass(&self, batch: usize) -> Result<usize> {
        let read = self.store.read()?;
        let mut missing = held(&read)?;
        missing -= read.coloured_ids()?;
        let mut done = Vec::new();
        // newest first: what the booru shows first (its listings start
        // with the newest) is done first
        for raw in missing.iter().rev() {
            if done.len() >= batch {
                break;
            }
            let id = FileId::new(raw);
            let Some(rec) = read.file(id)? else { continue };
            let path = self.layout.thumbnail_path(&rec.meta.sha256);
            let Ok(bytes) = std::fs::read(&path) else { continue };
            // a thumbnail that does not decode has no colour: kept as such,
            // so it is not read again on every pass
            done.push((id, hyrust_media::colour_signature(&bytes).unwrap_or_default()));
        }
        drop(read);
        if done.is_empty() {
            return Ok(0);
        }
        let mut w = self.store.write()?;
        for (id, sig) in &done {
            w.set_colour(*id, &sig.encode())?;
        }
        w.commit()?;
        Ok(done.len())
    }

    /// The colour signatures of `ids`, as a listing sends them (twenty hex
    /// digits; None while not worked out).
    pub fn colours(&self, ids: &[u32]) -> Result<Vec<Option<String>>> {
        let read = self.store.read()?;
        ids.iter()
            .map(|&id| Ok(read.colour(FileId::new(id))?.as_deref().and_then(ColourSig::decode).map(|s| s.to_hex())))
            .collect()
    }

    /// How many of the files held have a colour signature, and how many
    /// files are held.
    pub fn colour_progress(&self) -> Result<(u64, u64)> {
        let read = self.store.read()?;
        let held = held(&read)?;
        Ok((read.coloured_ids()?.intersection_len(&held), held.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_colours_files_with_thumbnails_once() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        // a blue picture and a grey one
        let png = |rgb: [u8; 3]| {
            let img = image::RgbImage::from_pixel(64, 64, image::Rgb(rgb));
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let opts = crate::ImportOptions::default();
        let blue = FileId::new(lib.import_bytes(png([30, 80, 220]), None, &opts).unwrap().id);
        let grey = FileId::new(lib.import_bytes(png([120, 120, 120]), None, &opts).unwrap().id);
        assert_eq!(lib.colour_pass(10).unwrap(), 2);
        assert_eq!(lib.colour_pass(10).unwrap(), 0, "each file once");
        let got = lib.colours(&[blue.raw(), grey.raw()]).unwrap();
        let b = ColourSig::from_hex(got[0].as_deref().unwrap()).unwrap();
        assert!(b.swatches[0].is_some());
        let g = ColourSig::from_hex(got[1].as_deref().unwrap()).unwrap();
        assert!(g.swatches[0].is_none(), "grey has no colour");
        assert_eq!(lib.colour_progress().unwrap(), (2, 2));
    }
}
