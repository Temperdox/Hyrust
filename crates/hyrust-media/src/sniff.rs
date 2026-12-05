//! File type detection and header probing without full decodes.

use std::io::Cursor;

use hyrust_core::Mime;
use image::ImageReader;

use crate::{ProbeInfo, Result};

/// Determine the mime type from content, refining container formats that
/// share a signature (static vs animated gif, png vs apng, webp).
pub fn detect_mime(bytes: &[u8]) -> Mime {
    let Some(kind) = infer::get(bytes) else {
        return if looks_like_text(bytes) {
            Mime::TextPlain
        } else {
            Mime::ApplicationOctetStream
        };
    };
    match kind.mime_type() {
        "image/png" => {
            if png_is_animated(bytes) {
                Mime::AnimationApng
            } else {
                Mime::ImagePng
            }
        }
        "image/gif" => {
            if gif_frame_count(bytes, 2) > 1 {
                Mime::AnimationGif
            } else {
                Mime::ImageGif
            }
        }
        "image/webp" => {
            if webp_is_animated(bytes) {
                Mime::AnimationWebp
            } else {
                Mime::ImageWebp
            }
        }
        other => alias(other)
            .or_else(|| Mime::from_mime_type(other))
            .unwrap_or(Mime::ApplicationOctetStream),
    }
}

/// `infer` uses a few mime strings that differ from Hydrus's.
fn alias(mime_type: &str) -> Option<Mime> {
    Some(match mime_type {
        "image/vnd.microsoft.icon" | "image/x-icon" => Mime::ImageIcon,
        "audio/mpeg" => Mime::AudioMp3,
        "audio/x-flac" => Mime::AudioFlac,
        "audio/m4a" | "audio/x-m4a" => Mime::AudioM4a,
        "audio/x-wav" | "audio/wav" => Mime::AudioWave,
        "video/x-m4v" => Mime::VideoMp4,
        "application/x-msdownload" | "application/vnd.microsoft.portable-executable" => {
            Mime::ApplicationWindowsExe
        }
        "application/x-rar-compressed" => Mime::ApplicationRar,
        "application/x-ole-storage" | "application/x-cfb" => Mime::UndeterminedOle,
        "image/heif" => Mime::ImageHeif,
        "image/heic" => Mime::ImageHeic,
        "image/avif" => Mime::ImageAvif,
        "image/jxl" => Mime::ImageJxl,
        _ => return None,
    })
}

fn looks_like_text(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    !head.is_empty() && !head.contains(&0) && std::str::from_utf8(head).is_ok()
}

/// Probe dimensions and frame count from the header. Falls back gracefully:
/// anything the image crate cannot read yields `None` fields.
pub fn probe(bytes: &[u8], mime: Mime) -> Result<ProbeInfo> {
    let mut info = ProbeInfo::default();
    if !mime.is_image_like() {
        return Ok(info);
    }
    if let Ok(reader) = ImageReader::new(Cursor::new(bytes)).with_guessed_format()
        && let Ok((w, h)) = reader.into_dimensions()
    {
        info.width = Some(w);
        info.height = Some(h);
    }
    info.num_frames = match mime {
        Mime::AnimationGif => Some(gif_frame_count(bytes, u32::MAX)),
        Mime::AnimationApng => apng_frame_count(bytes),
        Mime::AnimationWebp => Some(webp_frame_count(bytes)),
        m if m.is_image() => Some(1),
        _ => None,
    };
    Ok(info)
}

// PNG

fn png_chunks(bytes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut offset = 8usize;
    std::iter::from_fn(move || {
        if bytes.len() < offset + 8 {
            return None;
        }
        let len = u32::from_be_bytes(bytes[offset..offset + 4].try_into().ok()?) as usize;
        let kind = &bytes[offset + 4..offset + 8];
        let data_start = offset + 8;
        let data_end = data_start.checked_add(len)?;
        if data_end > bytes.len() {
            return None;
        }
        offset = data_end + 4;
        Some((kind, &bytes[data_start..data_end]))
    })
}

fn png_is_animated(bytes: &[u8]) -> bool {
    for (kind, _) in png_chunks(bytes) {
        match kind {
            b"acTL" => return true,
            b"IDAT" => return false,
            _ => {}
        }
    }
    false
}

fn apng_frame_count(bytes: &[u8]) -> Option<u32> {
    png_chunks(bytes)
        .find(|(kind, _)| *kind == b"acTL")
        .and_then(|(_, data)| data.get(..4))
        .map(|d| u32::from_be_bytes([d[0], d[1], d[2], d[3]]))
}

// GIF

/// Count image descriptors, stopping once `limit` is reached.
fn gif_frame_count(bytes: &[u8], limit: u32) -> u32 {
    if bytes.len() < 13 || &bytes[..3] != b"GIF" {
        return 0;
    }
    let mut pos = 13usize;
    let flags = bytes[10];
    if flags & 0x80 != 0 {
        let table_size = 3usize << ((flags & 0x07) as usize + 1);
        pos += table_size;
    }
    let mut frames = 0u32;
    while pos < bytes.len() && frames < limit {
        match bytes[pos] {
            0x21 => {
                // extension: introducer, label, then sub-blocks
                pos += 2;
                pos = match skip_sub_blocks(bytes, pos) {
                    Some(p) => p,
                    None => break,
                };
            }
            0x2C => {
                frames += 1;
                if pos + 10 > bytes.len() {
                    break;
                }
                let local_flags = bytes[pos + 9];
                pos += 10;
                if local_flags & 0x80 != 0 {
                    pos += 3usize << ((local_flags & 0x07) as usize + 1);
                }
                pos += 1; // LZW minimum code size
                pos = match skip_sub_blocks(bytes, pos) {
                    Some(p) => p,
                    None => break,
                };
            }
            0x3B => break,
            _ => break,
        }
    }
    frames
}

fn skip_sub_blocks(bytes: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let len = *bytes.get(pos)? as usize;
        pos += 1;
        if len == 0 {
            return Some(pos);
        }
        pos += len;
    }
}

// WebP

fn webp_is_animated(bytes: &[u8]) -> bool {
    bytes.len() > 20 && &bytes[12..16] == b"VP8X" && bytes[20] & 0x02 != 0
}

fn webp_frame_count(bytes: &[u8]) -> u32 {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return 0;
    }
    let mut pos = 12usize;
    let mut frames = 0u32;
    while pos + 8 <= bytes.len() {
        let fourcc = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        if fourcc == b"ANMF" {
            frames += 1;
        }
        pos += 8 + size + (size & 1);
    }
    frames.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn detects_png_and_probes_size() {
        let bytes = tiny_png();
        assert_eq!(detect_mime(&bytes), Mime::ImagePng);
        let info = probe(&bytes, Mime::ImagePng).unwrap();
        assert_eq!(
            (info.width, info.height, info.num_frames),
            (Some(3), Some(2), Some(1))
        );
    }

    #[test]
    fn text_and_binary_fallbacks() {
        assert_eq!(detect_mime(b"hello world\n"), Mime::TextPlain);
        assert_eq!(
            detect_mime(&[0u8, 1, 2, 3, 4, 5, 6, 7]),
            Mime::ApplicationOctetStream
        );
    }

    #[test]
    fn gif_frames_counted_from_header() {
        let mut gif = Vec::new();
        for frame in 0..3u8 {
            let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([frame, 0, 0, 255]));
            let _ = img;
        }
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut gif);
            for frame in 0..3u8 {
                let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([frame, 0, 0, 255]));
                enc.encode_frame(image::Frame::new(img)).unwrap();
            }
        }
        assert_eq!(detect_mime(&gif), Mime::AnimationGif);
        assert_eq!(gif_frame_count(&gif, u32::MAX), 3);
    }
}
