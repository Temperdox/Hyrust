//! Hydrus-compatible 64-bit perceptual hash.
//!
//! Hydrus computes its "shape perceptual hash" with OpenCV and NumPy:
//!
//! 1. Load as RGB, or RGBA when the alpha channel carries information.
//! 2. RGBA only: `INTER_AREA` resize to at most 256 on each side, convert to
//!    grey, then composite onto white with `uint8(grey * a/255 + (255 - a))`.
//! 3. Convert to grey with `COLOR_RGB2GRAY` (fixed-point 4899/9617/1868 >> 14).
//! 4. `INTER_AREA` resize to 32x32.
//! 5. Orthonormal DCT-II in double precision, keep the top-left 8x8.
//! 6. Median of the 63 coefficients excluding the DC term.
//! 7. Bit `(u, v)` is set when coefficient `> median`; row `u` is byte `u`,
//!    column 0 is the most significant bit.
//!
//! Every step here reproduces OpenCV's integer and rounding behaviour, so
//! hashes already stored by Hydrus compare directly against new ones.

use std::io::Cursor;

use hyrust_core::Phash;
use image::metadata::Orientation;
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageFormat, ImageReader};

use crate::Result;

/// Decode an image file and hash it as Hydrus would.
pub fn phash_from_bytes(bytes: &[u8]) -> Result<Phash> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let format = reader.format();
    let mut decoder = reader.into_decoder()?;
    // Hydrus ignores EXIF orientation on PNGs and applies it everywhere else.
    let orientation = if format == Some(ImageFormat::Png) {
        Orientation::NoTransforms
    } else {
        decoder.orientation().unwrap_or(Orientation::NoTransforms)
    };
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    Ok(phash_image(&img))
}

/// Hash an already decoded image.
pub fn phash_image(img: &DynamicImage) -> Phash {
    let (w, h) = img.dimensions();
    let (grey, gw, gh) = if img.color().has_alpha() {
        let rgba = img.to_rgba8();
        if has_useful_alpha(rgba.as_raw(), w, h) {
            let nw = w.min(256);
            let nh = h.min(256);
            let small = area_resize(rgba.as_raw(), w, h, 4, nw, nh);
            (grey_over_white(&small), nw, nh)
        } else {
            (grey_from(rgba.as_raw(), 4), w, h)
        }
    } else {
        let rgb = img.to_rgb8();
        (grey_from(rgb.as_raw(), 3), w, h)
    };
    let tiny = area_resize(&grey, gw, gh, 1, 32, 32);
    phash_from_tiny(&tiny)
}

/// Steps 5 to 7 on a 32x32 grey image.
pub fn phash_from_tiny(tiny: &[u8]) -> Phash {
    debug_assert_eq!(tiny.len(), 32 * 32);
    let dct = dct_top_left_8x8(tiny);
    let mut rest: Vec<f64> = dct.iter().flatten().copied().skip(1).collect();
    rest.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = rest[31];
    let mut out = [0u8; 8];
    for (u, row) in dct.iter().enumerate() {
        let mut byte = 0u8;
        for &c in row {
            byte = (byte << 1) | u8::from(c > median);
        }
        out[u] = byte;
    }
    Phash(out)
}

/// Hydrus's `NumPyImageHasHumanPerceptibleAlphaChannel`: an alpha channel only
/// counts when enough pixels are clearly translucent. Anti-aliased edges and
/// near-opaque noise (alpha 251 to 254) are ignored, as is a channel that is
/// almost entirely transparent.
pub fn has_useful_alpha(rgba: &[u8], width: u32, height: u32) -> bool {
    let circumference = 2 * (width as usize + height as usize);
    let weight = ((width as usize * height as usize) / 200).max(1);
    let needed = circumference.min(weight);
    let alphas = rgba.as_chunks::<4>().0.iter().map(|p| p[3]);
    let (mut below_251, mut above_4) = (0usize, 0usize);
    for a in alphas {
        if a < 251 {
            below_251 += 1;
        }
        if a > 4 {
            above_4 += 1;
        }
    }
    below_251 >= needed && above_4 >= needed
}

/// OpenCV `COLOR_RGB2GRAY` for 8-bit input.
#[inline]
pub fn grey_cv(r: u8, g: u8, b: u8) -> u8 {
    const R2Y: u32 = 4899;
    const G2Y: u32 = 9617;
    const B2Y: u32 = 1868;
    ((r as u32 * R2Y + g as u32 * G2Y + b as u32 * B2Y + (1 << 13)) >> 14) as u8
}

fn grey_from(data: &[u8], channels: usize) -> Vec<u8> {
    data.chunks_exact(channels)
        .map(|p| grey_cv(p[0], p[1], p[2]))
        .collect()
}

/// Hydrus's RGBA path: grey, then `uint8(grey * (a / 255.0) + (255.0 - a))`.
fn grey_over_white(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            let g = grey_cv(p[0], p[1], p[2]) as f64;
            let a = p[3] as f64;
            (g * (a / 255.0) + (255.0 - a)) as u8
        })
        .collect()
}

#[derive(Clone, Copy)]
struct Weight {
    si: usize,
    di: usize,
    alpha: f32,
}

/// OpenCV `computeResizeAreaTab`.
fn area_tab(ssize: usize, dsize: usize, scale: f64) -> Vec<Weight> {
    let mut tab = Vec::with_capacity(ssize * 2);
    for dx in 0..dsize {
        let fsx1 = dx as f64 * scale;
        let fsx2 = fsx1 + scale;
        let cell_width = scale.min(ssize as f64 - fsx1);
        let mut sx1 = fsx1.ceil() as isize;
        let mut sx2 = fsx2.floor() as isize;
        sx2 = sx2.min(ssize as isize - 1);
        sx1 = sx1.min(sx2);
        if sx1 as f64 - fsx1 > 1e-3 {
            tab.push(Weight {
                si: (sx1 - 1) as usize,
                di: dx,
                alpha: ((sx1 as f64 - fsx1) / cell_width) as f32,
            });
        }
        for sx in sx1..sx2 {
            tab.push(Weight {
                si: sx as usize,
                di: dx,
                alpha: (1.0 / cell_width) as f32,
            });
        }
        if fsx2 - sx2 as f64 > 1e-3 {
            tab.push(Weight {
                si: sx2 as usize,
                di: dx,
                alpha: ((fsx2 - sx2 as f64).min(1.0).min(cell_width) / cell_width) as f32,
            });
        }
    }
    tab
}

#[inline]
fn saturate_u8(v: f32) -> u8 {
    v.round_ties_even().clamp(0.0, 255.0) as u8
}

/// Emulates `cv2.resize(..., interpolation=cv2.INTER_AREA)` on 8-bit data
/// with `channels` interleaved channels. Downscaling follows OpenCV's area
/// tables and rounding exactly; the rare upscale falls back to bilinear.
pub fn area_resize(src: &[u8], sw: u32, sh: u32, channels: usize, dw: u32, dh: u32) -> Vec<u8> {
    let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
    debug_assert_eq!(src.len(), sw * sh * channels);
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return vec![0u8; dw * dh * channels];
    }
    if sw == dw && sh == dh {
        return src.to_vec();
    }
    let scale_x = sw as f64 / dw as f64;
    let scale_y = sh as f64 / dh as f64;
    if scale_x < 1.0 || scale_y < 1.0 {
        return bilinear_resize(src, sw, sh, channels, dw, dh);
    }
    let isx = scale_x.round_ties_even() as usize;
    let isy = scale_y.round_ties_even() as usize;
    let is_fast =
        (scale_x - isx as f64).abs() < f64::EPSILON && (scale_y - isy as f64).abs() < f64::EPSILON;
    let mut out = vec![0u8; dw * dh * channels];
    if is_fast {
        let area = isx * isy;
        let scale = 1.0f32 / (scale_x * scale_y) as f32;
        for dy in 0..dh {
            for dx in 0..dw {
                for c in 0..channels {
                    let mut sum: u32 = 0;
                    for ky in 0..isy {
                        let row = (dy * isy + ky) * sw * channels;
                        for kx in 0..isx {
                            sum += src[row + (dx * isx + kx) * channels + c] as u32;
                        }
                    }
                    out[(dy * dw + dx) * channels + c] = if area == 4 {
                        ((sum + 2) >> 2) as u8
                    } else {
                        saturate_u8(sum as f32 * scale)
                    };
                }
            }
        }
        return out;
    }
    let xtab = area_tab(sw, dw, scale_x);
    let ytab = area_tab(sh, dh, scale_y);
    let width = dw * channels;
    let mut buf = vec![0f32; width];
    let mut sum = vec![0f32; width];
    let mut prev_dy: Option<usize> = None;
    for y in &ytab {
        buf.fill(0.0);
        let row = &src[y.si * sw * channels..(y.si + 1) * sw * channels];
        for x in &xtab {
            for c in 0..channels {
                buf[x.di * channels + c] += row[x.si * channels + c] as f32 * x.alpha;
            }
        }
        if prev_dy != Some(y.di) {
            if let Some(p) = prev_dy {
                for (o, s) in out[p * width..(p + 1) * width].iter_mut().zip(&sum) {
                    *o = saturate_u8(*s);
                }
            }
            for (s, b) in sum.iter_mut().zip(&buf) {
                *s = y.alpha * b;
            }
            prev_dy = Some(y.di);
        } else {
            for (s, b) in sum.iter_mut().zip(&buf) {
                *s += y.alpha * b;
            }
        }
    }
    if let Some(p) = prev_dy {
        for (o, s) in out[p * width..(p + 1) * width].iter_mut().zip(&sum) {
            *o = saturate_u8(*s);
        }
    }
    out
}

/// Plain bilinear with half-pixel centres. Only reached for images smaller
/// than the target, which a perceptual hash hardly ever sees.
fn bilinear_resize(
    src: &[u8],
    sw: usize,
    sh: usize,
    channels: usize,
    dw: usize,
    dh: usize,
) -> Vec<u8> {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return vec![0u8; dw * dh * channels];
    }
    let mut out = vec![0u8; dw * dh * channels];
    let sx = sw as f32 / dw as f32;
    let sy = sh as f32 / dh as f32;
    for dy in 0..dh {
        let fy = ((dy as f32 + 0.5) * sy - 0.5).max(0.0);
        let y0 = (fy.floor() as usize).min(sh - 1);
        let y1 = (y0 + 1).min(sh - 1);
        let wy = fy - y0 as f32;
        for dx in 0..dw {
            let fx = ((dx as f32 + 0.5) * sx - 0.5).max(0.0);
            let x0 = (fx.floor() as usize).min(sw - 1);
            let x1 = (x0 + 1).min(sw - 1);
            let wx = fx - x0 as f32;
            for c in 0..channels {
                let p = |x: usize, y: usize| src[(y * sw + x) * channels + c] as f32;
                let top = p(x0, y0) * (1.0 - wx) + p(x1, y0) * wx;
                let bottom = p(x0, y1) * (1.0 - wx) + p(x1, y1) * wx;
                out[(dy * dw + dx) * channels + c] = saturate_u8(top * (1.0 - wy) + bottom * wy);
            }
        }
    }
    out
}

/// Orthonormal 2-D DCT-II of a 32x32 block, returning only the 8x8 low
/// frequencies. Matches `cv2.dct` on float input up to rounding noise.
///
/// Every non-DC coefficient of `f` equals that of `f - mean`, and working on
/// the centred data makes a flat image produce exact zeros (as NumPy's FFT
/// does) instead of rounding noise that would set random bits.
fn dct_top_left_8x8(tiny: &[u8]) -> [[f64; 8]; 8] {
    const N: usize = 32;
    let mut cos = [[0f64; N]; 8];
    for (k, row) in cos.iter_mut().enumerate() {
        for (n, v) in row.iter_mut().enumerate() {
            *v = (std::f64::consts::PI * (2 * n + 1) as f64 * k as f64 / (2 * N) as f64).cos();
        }
    }
    let scale = |k: usize| -> f64 {
        if k == 0 {
            (1.0 / N as f64).sqrt()
        } else {
            (2.0 / N as f64).sqrt()
        }
    };
    let total: f64 = tiny.iter().map(|&p| p as f64).sum();
    let mean = total / (N * N) as f64;
    // Rows first: for each image row r, the 8 column frequencies v.
    let mut partial = [[0f64; 8]; N];
    for r in 0..N {
        for v in 0..8 {
            let mut acc = 0.0;
            for c in 0..N {
                acc += (tiny[r * N + c] as f64 - mean) * cos[v][c];
            }
            partial[r][v] = acc;
        }
    }
    let mut out = [[0f64; 8]; 8];
    for u in 0..8 {
        for v in 0..8 {
            let mut acc = 0.0;
            for r in 0..N {
                acc += partial[r][v] * cos[u][r];
            }
            out[u][v] = acc * scale(u) * scale(v);
        }
    }
    out[0][0] = total * scale(0) * scale(0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    fn gradient(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| {
            let v = ((x * 7 + y * 13) % 256) as u8;
            let circle = ((x as i32 - w as i32 / 2).pow(2) + (y as i32 - h as i32 / 2).pow(2))
                < (w as i32 / 3).pow(2);
            Rgb([v, if circle { 255 - v } else { v / 2 }, (x % 256) as u8])
        })
    }

    #[test]
    fn alpha_usefulness_follows_hydrus() {
        // 100x100: needs min(400, 50) = 50 interesting pixels.
        let mut px = vec![255u8; 100 * 100 * 4];
        assert!(!has_useful_alpha(&px, 100, 100));
        for i in 0..49 {
            px[i * 4 + 3] = 200;
        }
        assert!(
            !has_useful_alpha(&px, 100, 100),
            "49 translucent pixels are noise"
        );
        px[49 * 4 + 3] = 200;
        assert!(
            has_useful_alpha(&px, 100, 100),
            "50 translucent pixels count"
        );
        // Near-opaque values 251..=254 never count.
        let mut px = vec![255u8; 100 * 100 * 4];
        for p in px.as_chunks_mut::<4>().0 {
            p[3] = 253;
        }
        assert!(!has_useful_alpha(&px, 100, 100));
        // Fully transparent everywhere is useless too.
        let px = vec![0u8; 100 * 100 * 4];
        assert!(!has_useful_alpha(&px, 100, 100));
    }

    #[test]
    fn grey_matches_opencv_constants() {
        assert_eq!(grey_cv(255, 255, 255), 255);
        assert_eq!(grey_cv(0, 0, 0), 0);
        assert_eq!(grey_cv(255, 0, 0), 76);
        assert_eq!(grey_cv(0, 255, 0), 150);
        assert_eq!(grey_cv(0, 0, 255), 29);
    }

    #[test]
    fn area_tab_weights_sum_to_one() {
        let tab = area_tab(3, 2, 1.5);
        let w0: f32 = tab.iter().filter(|t| t.di == 0).map(|t| t.alpha).sum();
        let w1: f32 = tab.iter().filter(|t| t.di == 1).map(|t| t.alpha).sum();
        assert!((w0 - 1.0).abs() < 1e-5 && (w1 - 1.0).abs() < 1e-5);
        assert_eq!(
            tab.iter()
                .filter(|t| t.di == 0)
                .map(|t| t.si)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
        assert_eq!(
            tab.iter()
                .filter(|t| t.di == 1)
                .map(|t| t.si)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
    }

    #[test]
    fn area_resize_fast_path_averages() {
        let src = [
            10u8, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160,
        ];
        let out = area_resize(&src, 4, 4, 1, 2, 2);
        // (10+20+50+60+2)>>2 = 35, (30+40+70+80+2)>>2 = 55, ...
        assert_eq!(out, vec![35, 55, 115, 135]);
    }

    #[test]
    fn area_resize_general_path() {
        let src = [0u8, 90, 180];
        let out = area_resize(&src, 3, 1, 1, 2, 1);
        // dst0 = 0*2/3 + 90*1/3 = 30; dst1 = 90*1/3 + 180*2/3 = 150
        assert_eq!(out, vec![30, 150]);
    }

    #[test]
    fn flat_image_is_blank() {
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(100, 80, Rgb([120, 130, 140])));
        assert_eq!(phash_image(&img), Phash::BLANK);
        let black = DynamicImage::ImageRgb8(RgbImage::from_pixel(50, 50, Rgb([0, 0, 0])));
        assert!(phash_image(&black).is_blank());
    }

    #[test]
    fn hash_is_stable_under_rescale_and_alpha_free_rgba() {
        let base = gradient(400, 300);
        let h1 = phash_image(&DynamicImage::ImageRgb8(base.clone()));
        assert!(!h1.is_blank());
        let small = image::imageops::resize(&base, 200, 150, image::imageops::FilterType::Triangle);
        let h2 = phash_image(&DynamicImage::ImageRgb8(small));
        assert!(
            h1.hamming(&h2) <= 6,
            "rescale changed too many bits: {}",
            h1.hamming(&h2)
        );
        // Opaque RGBA must take the RGB path and match exactly.
        let rgba = RgbaImage::from_fn(400, 300, |x, y| {
            let p = base.get_pixel(x, y);
            Rgba([p[0], p[1], p[2], 255])
        });
        assert_eq!(h1, phash_image(&DynamicImage::ImageRgba8(rgba)));
    }

    #[test]
    fn decodes_from_bytes() {
        let img = DynamicImage::ImageRgb8(gradient(120, 90));
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        assert_eq!(phash_from_bytes(&png).unwrap(), phash_image(&img));
    }

    #[test]
    fn zero_dimension_resize_does_not_panic() {
        assert_eq!(area_resize(&[], 0, 0, 3, 4, 4), vec![0u8; 4 * 4 * 3]);
    }
}
