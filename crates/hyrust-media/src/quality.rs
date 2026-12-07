//! How much a picture was blown up: an estimate of the factor between its
//! size in pixels and the size its detail is worth.
//!
//! Two things give an enlargement away, and each has its own measure:
//!
//! - **Pixel doubling** (nearest neighbour, "pixelated"): pixels repeat in
//!   runs, so the places where neighbours differ fall on few columns and
//!   few rows. The share of columns (rows) that see changes at all is one
//!   in `k` for an enlargement by `k`.
//! - **Smooth enlargement** (bilinear, bicubic and the like, "blurry"): no
//!   edge is sharp any more. Across each strong change over eight pixels,
//!   the biggest single step is found; in a picture at its own size the
//!   sharpest edges make most of their change in one step, in one
//!   enlarged by `k` in about a `k`-th of it. The sharpest edges of the
//!   picture (the ninth decile) decide, so a soft background does not
//!   count against a picture with anything in focus.
//!
//! It is an estimate: a picture that is soft everywhere (fog, a blurred
//! photo) reads as enlarged, since it holds no more detail than a smaller
//! one would.

use image::{DynamicImage, GrayImage};

/// The side of the middle part that is looked at.
const WINDOW: u32 = 1024;
/// A change between neighbours that is one, not noise.
const STEP: i32 = 10;
/// A change over [`SPAN`] pixels that is an edge.
const EDGE: i32 = 40;
const SPAN: usize = 8;

/// The estimated enlargement, from 1.0 (the picture's own size) to 8.0.
pub fn blow_up(img: &DynamicImage) -> f32 {
    let (w, h) = (img.width(), img.height());
    let (cw, ch) = (w.min(WINDOW), h.min(WINDOW));
    if cw < 64 || ch < 64 {
        return 1.0;
    }
    let grey = img.crop_imm((w - cw) / 2, (h - ch) / 2, cw, ch).to_luma8();
    doubled(&grey).max(smoothed(&grey)).clamp(1.0, 8.0)
}

/// The same from a file's bytes, with the picture's long side: None when
/// it will not decode.
pub fn blow_up_of(bytes: &[u8]) -> Option<(f32, u32)> {
    let img = image::load_from_memory(bytes).ok()?;
    Some((blow_up(&img), img.width().max(img.height())))
}

/// Pixel doubling: how many columns and rows there are for each one that
/// sees a change.
fn doubled(g: &GrayImage) -> f32 {
    let (w, h) = (g.width() as usize, g.height() as usize);
    let p = g.as_raw();
    let mut across = vec![0u32; w - 1];
    let mut down = vec![0u32; h - 1];
    for y in 0..h {
        for x in 0..w {
            let v = i32::from(p[y * w + x]);
            if x + 1 < w && (i32::from(p[y * w + x + 1]) - v).abs() > STEP {
                across[x] += 1;
            }
            if y + 1 < h && (i32::from(p[(y + 1) * w + x]) - v).abs() > STEP {
                down[y] += 1;
            }
        }
    }
    let lines_per_busy_one = |counts: &[u32], other: usize| -> f32 {
        let total: u64 = counts.iter().map(|c| u64::from(*c)).sum();
        // too flat to say anything
        if total < (counts.len() * other / 200) as u64 {
            return 1.0;
        }
        let floor = total as f32 / counts.len() as f32 * 0.2;
        let busy = counts.iter().filter(|c| **c as f32 >= floor).count().max(1);
        counts.len() as f32 / busy as f32
    };
    let k = lines_per_busy_one(&across, h).min(lines_per_busy_one(&down, w));
    // under this it is a picture with few edges, not a doubled one
    if k >= 1.6 { k } else { 1.0 }
}

/// Smooth enlargement: how many steps the sharpest edges take.
fn smoothed(g: &GrayImage) -> f32 {
    let (w, h) = (g.width() as usize, g.height() as usize);
    let p = g.as_raw();
    // how much of an edge's change its biggest step makes, in hundredths
    let mut shares = [0u32; 101];
    let mut seen = 0u32;
    let mut edge = |at: &dyn Fn(usize) -> i32| {
        let whole = (at(SPAN) - at(0)).abs();
        if whole < EDGE {
            return;
        }
        let biggest = (0..SPAN).map(|i| (at(i + 1) - at(i)).abs()).max().unwrap_or(0);
        let share = (biggest * 100 / whole).min(100) as usize;
        shares[share] += 1;
        seen += 1;
    };
    for y in (0..h).step_by(2) {
        for x in (0..w - SPAN).step_by(3) {
            edge(&|i| i32::from(p[y * w + x + i]));
        }
    }
    for x in (0..w).step_by(2) {
        for y in (0..h - SPAN).step_by(3) {
            edge(&|i| i32::from(p[(y + i) * w + x]));
        }
    }
    if seen < 60 {
        return 1.0;
    }
    // the ninth decile: the sharpest edges there are
    let mut left = seen / 10;
    let mut share = 100usize;
    for (s, n) in shares.iter().enumerate().rev() {
        if *n >= left.max(1) {
            share = s;
            break;
        }
        left -= n;
    }
    // Measured on pictures enlarged by known amounts: the sharpest edge of
    // one doubled still makes two thirds to three quarters of its change in
    // one step (not half), and so on up; this brings the reading back to
    // about the factor.
    let raw = 100.0 / share.max(12) as f32;
    1.0 + (raw - 1.0) * 2.2
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::imageops::FilterType;
    use image::{Luma, Rgb, RgbImage};

    /// A picture with sharp shapes and some grain, at its own size.
    fn drawn(side: u32) -> DynamicImage {
        let mut seed = 0x2545_f491u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let mut img = RgbImage::from_fn(side, side, |x, y| Rgb([(40 + x * 100 / side) as u8, (60 + y * 90 / side) as u8, 120]));
        for _ in 0..40 {
            let (cx, cy, r) = ((next() % side) as i64, (next() % side) as i64, (8 + next() % (side / 8)) as i64);
            let c = Rgb([(next() % 256) as u8, (next() % 256) as u8, (next() % 256) as u8]);
            for y in (cy - r).max(0)..(cy + r).min(i64::from(side)) {
                for x in (cx - r).max(0)..(cx + r).min(i64::from(side)) {
                    if (x - cx).pow(2) + (y - cy).pow(2) <= r * r {
                        img.put_pixel(x as u32, y as u32, c);
                    }
                }
            }
        }
        for p in img.pixels_mut() {
            let n = (next() % 9) as i16 - 4;
            for c in &mut p.0 {
                *c = (i16::from(*c) + n).clamp(0, 255) as u8;
            }
        }
        DynamicImage::ImageRgb8(img)
    }

    #[test]
    fn a_picture_at_its_own_size_is_not_enlarged() {
        let k = blow_up(&drawn(600));
        assert!(k < 1.5, "{k}");
        // made smaller, it still is at its own size
        let k = blow_up(&drawn(900).resize_exact(450, 450, FilterType::Lanczos3));
        assert!(k < 1.6, "{k}");
    }

    #[test]
    fn a_smooth_enlargement_is_found_and_about_how_much() {
        let small = drawn(300);
        let twice = blow_up(&small.resize_exact(600, 600, FilterType::Triangle));
        let thrice = blow_up(&small.resize_exact(900, 900, FilterType::CatmullRom));
        let four = blow_up(&small.resize_exact(1200, 1200, FilterType::Triangle));
        assert!((1.6..3.2).contains(&twice), "{twice}");
        assert!((2.0..4.5).contains(&thrice), "{thrice}");
        assert!(four >= 3.0 && four > twice, "{four} {twice}");
    }

    #[test]
    fn pixel_doubling_is_found_and_how_much() {
        let small = drawn(256);
        let twice = blow_up(&small.resize_exact(512, 512, FilterType::Nearest));
        let four = blow_up(&small.resize_exact(1024, 1024, FilterType::Nearest));
        assert!((1.8..2.4).contains(&twice), "{twice}");
        assert!((3.5..4.6).contains(&four), "{four}");
    }

    #[test]
    fn a_flat_or_tiny_picture_says_nothing() {
        assert_eq!(blow_up(&DynamicImage::ImageLuma8(GrayImage::from_pixel(400, 400, Luma([90])))), 1.0);
        assert_eq!(blow_up(&drawn(40)), 1.0);
    }
}
