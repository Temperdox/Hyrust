//! Thumbnail generation.
//!
//! Decode with the `image` crate, resize with SIMD via `fast_image_resize`,
//! then hand the RGBA pixels to a [`ThumbnailEncoder`]. Encoders are the first
//! instance of the robust-versus-experimental split: JPEG is always available,
//! lossy WebP comes from `webp-lossy` by default, and the `zenwebp` feature
//! swaps in a faster SIMD encoder at the cost of an AGPL binary.

use std::io::Cursor;

use fast_image_resize as fr;
use hyrust_core::Mime;
use image::codecs::jpeg::JpegEncoder;
use image::{GenericImageView, Rgb, RgbImage, RgbaImage};

use crate::{MediaError, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbnailFormat {
    Jpeg,
    WebP,
}

impl ThumbnailFormat {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "jpeg" | "jpg" => Some(Self::Jpeg),
            "webp" => Some(Self::WebP),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ThumbnailOptions {
    /// The thumbnail fits inside a square of this size.
    pub max_dimension: u32,
    /// 0 to 100 for every encoder.
    pub quality: u8,
    pub format: ThumbnailFormat,
    /// Background for transparent pixels in formats without alpha.
    pub background: [u8; 3],
}

impl ThumbnailOptions {
    /// A copy to look at while the full picture loads: big enough to fill
    /// most screens, a fraction of the bytes.
    pub fn preview() -> Self {
        Self {
            max_dimension: 1600,
            quality: 78,
            ..Self::default()
        }
    }
}

impl Default for ThumbnailOptions {
    fn default() -> Self {
        Self {
            max_dimension: 256,
            quality: 82,
            format: ThumbnailFormat::WebP,
            background: [0x20, 0x20, 0x20],
        }
    }
}

/// An encoded thumbnail and what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumbnail {
    pub bytes: Vec<u8>,
    pub mime: Mime,
    pub width: u32,
    pub height: u32,
}

/// Turns RGBA pixels into an encoded thumbnail.
pub trait ThumbnailEncoder: Send + Sync {
    fn name(&self) -> &'static str;
    fn mime(&self) -> Mime;
    fn encode(&self, image: &RgbaImage, quality: u8, background: [u8; 3]) -> Result<Vec<u8>>;
}

/// Always available. Flattens alpha onto the background.
pub struct JpegThumbnailEncoder;

impl ThumbnailEncoder for JpegThumbnailEncoder {
    fn name(&self) -> &'static str {
        "jpeg"
    }

    fn mime(&self) -> Mime {
        Mime::ImageJpeg
    }

    fn encode(&self, image: &RgbaImage, quality: u8, background: [u8; 3]) -> Result<Vec<u8>> {
        let (w, h) = image.dimensions();
        let mut flat = RgbImage::new(w, h);
        let [br, bg, bb] = background;
        for (x, y, p) in image.enumerate_pixels() {
            let a = p[3] as u32;
            let blend = |c: u8, b: u8| ((c as u32 * a + b as u32 * (255 - a)) / 255) as u8;
            flat.put_pixel(
                x,
                y,
                Rgb([blend(p[0], br), blend(p[1], bg), blend(p[2], bb)]),
            );
        }
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut Cursor::new(&mut out), quality.clamp(1, 100))
            .encode_image(&flat)?;
        Ok(out)
    }
}

/// Pure safe Rust lossy WebP with compressed, exact alpha.
#[cfg(feature = "webp")]
pub struct WebpLossyThumbnailEncoder;

#[cfg(feature = "webp")]
impl ThumbnailEncoder for WebpLossyThumbnailEncoder {
    fn name(&self) -> &'static str {
        "webp-lossy"
    }

    fn mime(&self) -> Mime {
        Mime::ImageWebp
    }

    fn encode(&self, image: &RgbaImage, quality: u8, _background: [u8; 3]) -> Result<Vec<u8>> {
        let (w, h) = image.dimensions();
        let mut config = webp_lossy::Config::new(quality.min(100) as f32);
        config.method = 4;
        webp_lossy::Encoder::new(config)
            .encode_rgba(w, h, image.as_raw())
            .map_err(|e| MediaError::Encode(format!("webp-lossy: {e}")))
    }
}

/// SIMD lossy WebP. AGPL; see the crate features.
#[cfg(feature = "zenwebp")]
pub struct ZenWebpThumbnailEncoder;

#[cfg(feature = "zenwebp")]
impl ThumbnailEncoder for ZenWebpThumbnailEncoder {
    fn name(&self) -> &'static str {
        "zenwebp"
    }

    fn mime(&self) -> Mime {
        Mime::ImageWebp
    }

    fn encode(&self, image: &RgbaImage, quality: u8, _background: [u8; 3]) -> Result<Vec<u8>> {
        let (w, h) = image.dimensions();
        let config = zenwebp::LossyConfig::new()
            .with_quality(quality.min(100) as f32)
            .with_method(4);
        zenwebp::EncodeRequest::lossy(&config, image.as_raw(), zenwebp::PixelLayout::Rgba8, w, h)
            .encode()
            .map_err(|e| MediaError::Encode(format!("zenwebp: {e}")))
    }
}

/// Pick the best available encoder for a format. WebP prefers zenwebp when
/// compiled in, then webp-lossy, and falls back to JPEG if neither is.
pub fn encoder_for(format: ThumbnailFormat) -> Box<dyn ThumbnailEncoder> {
    match format {
        ThumbnailFormat::Jpeg => Box::new(JpegThumbnailEncoder),
        ThumbnailFormat::WebP => {
            #[cfg(feature = "zenwebp")]
            {
                return Box::new(ZenWebpThumbnailEncoder);
            }
            #[cfg(all(feature = "webp", not(feature = "zenwebp")))]
            {
                return Box::new(WebpLossyThumbnailEncoder);
            }
            #[allow(unreachable_code)]
            Box::new(JpegThumbnailEncoder)
        }
    }
}

/// Names of every encoder compiled into this build.
pub fn available_encoders() -> Vec<&'static str> {
    let mut v = vec!["jpeg"];
    if cfg!(feature = "webp") {
        v.push("webp-lossy");
    }
    if cfg!(feature = "zenwebp") {
        v.push("zenwebp");
    }
    v
}

/// Target size that fits `(w, h)` inside the bounding square without upscaling.
pub fn fit(width: u32, height: u32, max_dimension: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (1, 1);
    }
    if width <= max_dimension && height <= max_dimension {
        return (width, height);
    }
    let scale = max_dimension as f64 / width.max(height) as f64;
    let w = ((width as f64 * scale).round() as u32).max(1);
    let h = ((height as f64 * scale).round() as u32).max(1);
    (w, h)
}

/// Resize decoded pixels to fit the bounding square.
pub fn resize_to_fit(img: image::DynamicImage, max_dimension: u32) -> Result<RgbaImage> {
    let (w, h) = img.dimensions();
    let (tw, th) = fit(w, h, max_dimension);
    let rgba = img.into_rgba8();
    if (tw, th) == (w, h) {
        return Ok(rgba);
    }
    let src = fr::images::Image::from_vec_u8(w, h, rgba.into_raw(), fr::PixelType::U8x4)
        .map_err(|e| MediaError::Resize(e.to_string()))?;
    let mut dst = fr::images::Image::new(tw, th, fr::PixelType::U8x4);
    let mut resizer = fr::Resizer::new();
    resizer
        .resize(
            &src,
            &mut dst,
            &fr::ResizeOptions::new()
                .resize_alg(fr::ResizeAlg::Convolution(fr::FilterType::Lanczos3)),
        )
        .map_err(|e| MediaError::Resize(e.to_string()))?;
    RgbaImage::from_raw(tw, th, dst.into_vec())
        .ok_or_else(|| MediaError::Resize("resized buffer has wrong length".into()))
}

pub fn make_thumbnail(bytes: &[u8], mime: Mime, opts: &ThumbnailOptions) -> Result<Thumbnail> {
    if !mime.is_image_like() {
        return Err(MediaError::Unsupported(mime));
    }
    thumbnail_from_image(image::load_from_memory(bytes)?, opts)
}

/// The smaller copy of a picture that a viewer shows while the picture itself
/// loads. A picture with nothing see-through in it becomes a JPEG, which is
/// several times quicker to make; one with transparency keeps it.
pub fn make_preview(bytes: &[u8], mime: Mime) -> Result<Thumbnail> {
    if !mime.is_image_like() {
        return Err(MediaError::Unsupported(mime));
    }
    let opts = ThumbnailOptions::preview();
    let resized = resize_to_fit(image::load_from_memory(bytes)?, opts.max_dimension)?;
    let (width, height) = resized.dimensions();
    let opaque = resized.pixels().all(|p| p[3] == 255);
    let jpeg = JpegThumbnailEncoder;
    let other = encoder_for(opts.format);
    let encoder: &dyn ThumbnailEncoder = if opaque { &jpeg } else { other.as_ref() };
    let bytes = encoder.encode(&resized, opts.quality, opts.background)?;
    Ok(Thumbnail {
        bytes,
        mime: encoder.mime(),
        width,
        height,
    })
}

/// A thumbnail of decoded pixels (a video frame, say).
pub fn thumbnail_from_image(
    img: image::DynamicImage,
    opts: &ThumbnailOptions,
) -> Result<Thumbnail> {
    let resized = resize_to_fit(img, opts.max_dimension)?;
    let (width, height) = resized.dimensions();
    let encoder = encoder_for(opts.format);
    let bytes = encoder.encode(&resized, opts.quality, opts.background)?;
    Ok(Thumbnail {
        bytes,
        mime: encoder.mime(),
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(img: &RgbaImage) -> Vec<u8> {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img.clone())
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    #[test]
    fn a_preview_is_smaller_and_keeps_transparency_only_where_there_is_some() {
        let solid = png_of(&RgbaImage::from_pixel(3200, 1200, image::Rgba([200, 100, 50, 255])));
        let made = make_preview(&solid, Mime::ImagePng).unwrap();
        assert_eq!((made.width, made.height, made.mime), (1600, 600, Mime::ImageJpeg));
        let glass = png_of(&RgbaImage::from_pixel(800, 2000, image::Rgba([200, 100, 50, 90])));
        let made = make_preview(&glass, Mime::ImagePng).unwrap();
        assert_eq!((made.width, made.height), (640, 1600));
        assert_ne!(made.mime, Mime::ImageJpeg);
        // A picture already small enough keeps its size.
        let small = png_of(&RgbaImage::from_pixel(300, 200, image::Rgba([1, 2, 3, 255])));
        let made = make_preview(&small, Mime::ImagePng).unwrap();
        assert_eq!((made.width, made.height), (300, 200));
    }

    fn source_png() -> Vec<u8> {
        let img = RgbaImage::from_pixel(640, 480, image::Rgba([200, 100, 50, 128]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    #[test]
    fn fit_preserves_aspect() {
        assert_eq!(fit(1000, 500, 256), (256, 128));
        assert_eq!(fit(500, 1000, 256), (128, 256));
        assert_eq!(fit(100, 50, 256), (100, 50));
    }

    #[test]
    fn jpeg_thumbnail() {
        let opts = ThumbnailOptions {
            format: ThumbnailFormat::Jpeg,
            ..Default::default()
        };
        let t = make_thumbnail(&source_png(), Mime::ImagePng, &opts).unwrap();
        assert_eq!(t.mime, Mime::ImageJpeg);
        assert_eq!(&t.bytes[..2], &[0xFF, 0xD8]);
        assert_eq!((t.width, t.height), (256, 192));
        let decoded = image::load_from_memory(&t.bytes).unwrap();
        assert_eq!(decoded.dimensions(), (256, 192));
    }

    #[cfg(any(feature = "webp", feature = "zenwebp"))]
    #[test]
    fn webp_thumbnail_keeps_alpha() {
        let opts = ThumbnailOptions::default();
        let t = make_thumbnail(&source_png(), Mime::ImagePng, &opts).unwrap();
        assert_eq!(t.mime, Mime::ImageWebp);
        assert_eq!(&t.bytes[..4], b"RIFF");
        assert_eq!(&t.bytes[8..12], b"WEBP");
        let decoded = image::load_from_memory(&t.bytes).unwrap();
        assert_eq!(decoded.dimensions(), (256, 192));
        let px = decoded.to_rgba8().get_pixel(10, 10).0;
        assert_eq!(px[3], 128, "alpha must survive the round trip");
        // Lossy, so colour is approximate.
        assert!((px[0] as i32 - 200).abs() < 12, "r={}", px[0]);
    }

    #[test]
    fn encoder_list_matches_features() {
        let names = available_encoders();
        assert!(names.contains(&"jpeg"));
        assert_eq!(names.contains(&"webp-lossy"), cfg!(feature = "webp"));
    }
}
