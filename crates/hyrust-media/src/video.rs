//! Video through an ffmpeg sidecar: `ffprobe` for dimensions, duration and
//! audio, `ffmpeg` for one frame to thumbnail. Nothing is linked; the
//! binaries are child processes, found by configuration, next to the
//! running executable, or on `PATH`. Without them videos simply have no
//! thumbnail, as before.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::{MediaError, ProbeInfo, Result};

/// How far into a video its thumbnail frame is taken, as Hydrus does by
/// default (35%), so a fade-in or title card is skipped.
pub const THUMBNAIL_POSITION: f64 = 0.35;

/// The most ffmpeg processes run at once: a grid of fresh videos asks for
/// many thumbnails together, and each decode is a whole process.
const MAX_RUNNING: usize = 2;

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const FRAME_TIMEOUT: Duration = Duration::from_secs(60);

pub struct VideoTools {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    running: Mutex<usize>,
    freed: Condvar,
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// `name` in `dir`, if it is a file there.
fn in_dir(dir: &Path, name: &str) -> Option<PathBuf> {
    let p = dir.join(exe(name));
    p.is_file().then_some(p)
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")
        .and_then(|paths| std::env::split_paths(&paths).find_map(|d| in_dir(&d, name)))
}

impl VideoTools {
    /// Finds ffmpeg and ffprobe: `configured` (the ffmpeg binary, or the
    /// folder holding both), else beside the running executable, else on
    /// `PATH`. `None` when either is missing.
    pub fn locate(configured: Option<&Path>) -> Option<Self> {
        let find = |name: &str| -> Option<PathBuf> {
            if let Some(c) = configured {
                let dir = if c.is_dir() { c } else { c.parent()? };
                return in_dir(dir, name);
            }
            std::env::current_exe()
                .ok()
                .and_then(|e| e.parent().and_then(|d| in_dir(d, name)))
                .or_else(|| on_path(name))
        };
        Some(Self {
            ffmpeg: find("ffmpeg")?,
            ffprobe: find("ffprobe")?,
            running: Mutex::new(0),
            freed: Condvar::new(),
        })
    }

    pub fn ffmpeg(&self) -> &Path {
        &self.ffmpeg
    }

    /// Runs a command for its stdout, one of at most `MAX_RUNNING`, killed
    /// after `timeout`.
    fn run(&self, cmd: &mut Command, timeout: Duration) -> Result<Vec<u8>> {
        struct Slot<'a>(&'a VideoTools);
        impl Drop for Slot<'_> {
            fn drop(&mut self) {
                let mut n = self.0.running.lock().unwrap_or_else(|e| e.into_inner());
                *n = n.saturating_sub(1);
                self.0.freed.notify_one();
            }
        }
        {
            let mut n = self.running.lock().unwrap_or_else(|e| e.into_inner());
            while *n >= MAX_RUNNING {
                n = self.freed.wait(n).unwrap_or_else(|e| e.into_inner());
            }
            *n += 1;
        }
        let _slot = Slot(self);
        run_with_timeout(cmd, timeout)
    }

    /// Dimensions, duration, frame count and audio of a video file.
    pub fn probe(&self, path: &Path) -> Result<ProbeInfo> {
        let out = self.run(
            Command::new(&self.ffprobe)
                .args([
                    "-v",
                    "error",
                    "-print_format",
                    "json",
                    "-show_format",
                    "-show_streams",
                ])
                .arg(path),
            PROBE_TIMEOUT,
        )?;
        parse_probe(&out)
    }

    /// One frame at `at_ms`, decoded. Falls back to the first frame when
    /// nothing comes back from that point (a very short clip).
    pub fn frame(&self, path: &Path, at_ms: u64) -> Result<image::DynamicImage> {
        let grab = |at: u64| -> Result<Vec<u8>> {
            let mut cmd = Command::new(&self.ffmpeg);
            cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
            if at > 0 {
                cmd.args(["-ss", &format!("{}.{:03}", at / 1000, at % 1000)]);
            }
            cmd.arg("-i").arg(path).args([
                "-an",
                "-sn",
                "-frames:v",
                "1",
                "-f",
                "image2pipe",
                "-c:v",
                "png",
                "-",
            ]);
            self.run(&mut cmd, FRAME_TIMEOUT)
        };
        let mut png = grab(at_ms)?;
        if png.is_empty() && at_ms > 0 {
            png = grab(0)?;
        }
        if png.is_empty() {
            return Err(MediaError::Video("ffmpeg produced no frame".into()));
        }
        Ok(image::load_from_memory(&png)?)
    }

    /// A still picture ffmpeg can read and this crate cannot (AVIF), as a
    /// JPEG at quality 90.
    pub fn still_as_jpeg(&self, path: &Path) -> Result<Vec<u8>> {
        let picture = self.frame(path, 0)?;
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90).encode_image(&image::DynamicImage::ImageRgb8(picture.to_rgb8()))?;
        Ok(out)
    }

    /// The thumbnail frame of a video, with what the probe learned.
    pub fn thumbnail_frame(&self, path: &Path) -> Result<(image::DynamicImage, ProbeInfo)> {
        let info = self.probe(path).unwrap_or_default();
        let at = info
            .duration_ms
            .map(|d| (d as f64 * THUMBNAIL_POSITION) as u64)
            .unwrap_or(0);
        Ok((self.frame(path, at)?, info))
    }
}

fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Result<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Read both pipes on threads so a chatty process cannot fill one and
    // stall while it is waited on.
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let out = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = stdout.read_to_end(&mut v);
        v
    });
    let err = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = stderr.read_to_end(&mut v);
        v
    });
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(MediaError::Video(format!(
                "timed out after {}s",
                timeout.as_secs()
            )));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    if !status.success() {
        let msg = String::from_utf8_lossy(&err);
        let msg = msg.lines().last().unwrap_or("").trim();
        return Err(MediaError::Video(format!("{status}: {msg}")));
    }
    Ok(out)
}

/// Reads ffprobe's JSON: the first video stream's size (turned when the
/// stream says it is rotated a quarter), the duration, the frame count and
/// whether any audio stream exists.
pub fn parse_probe(json: &[u8]) -> Result<ProbeInfo> {
    let v: serde_json::Value = serde_json::from_slice(json)
        .map_err(|e| MediaError::Video(format!("ffprobe output: {e}")))?;
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let mut info = ProbeInfo::default();
    let secs = |x: &serde_json::Value| {
        x.as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|s| s.is_finite() && *s > 0.0)
    };
    if let Some(s) = streams.iter().find(|s| {
        s["codec_type"] == "video" && s["disposition"]["attached_pic"].as_i64() != Some(1)
    }) {
        let (w, h) = (
            s["width"].as_u64().map(|w| w as u32),
            s["height"].as_u64().map(|h| h as u32),
        );
        let rotation = s["side_data_list"]
            .as_array()
            .and_then(|l| l.iter().find_map(|d| d["rotation"].as_i64()))
            .or_else(|| s["tags"]["rotate"].as_str().and_then(|r| r.parse().ok()))
            .unwrap_or(0);
        if rotation.rem_euclid(180) == 90 {
            (info.width, info.height) = (h, w);
        } else {
            (info.width, info.height) = (w, h);
        }
        info.num_frames = s["nb_frames"].as_str().and_then(|n| n.parse().ok());
        info.duration_ms = secs(&s["duration"]).map(|d| (d * 1000.0).round() as u64);
    }
    if info.duration_ms.is_none() {
        info.duration_ms = secs(&v["format"]["duration"]).map(|d| (d * 1000.0).round() as u64);
    }
    info.has_audio = Some(streams.iter().any(|s| s["codec_type"] == "audio"));
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_json_is_read() {
        let json = br#"{
          "streams": [
            {"codec_type": "video", "width": 1280, "height": 720, "nb_frames": "150", "duration": "5.005000"},
            {"codec_type": "audio"}
          ],
          "format": {"duration": "5.040000"}
        }"#;
        let p = parse_probe(json).unwrap();
        assert_eq!((p.width, p.height), (Some(1280), Some(720)));
        assert_eq!(p.duration_ms, Some(5005));
        assert_eq!(p.num_frames, Some(150));
        assert_eq!(p.has_audio, Some(true));
    }

    #[test]
    fn webm_duration_comes_from_the_format_and_rotation_turns_the_size() {
        // webm streams carry no duration or frame count of their own
        let json = br#"{
          "streams": [
            {"codec_type": "video", "width": 1920, "height": 1080, "side_data_list": [{"rotation": -90}]}
          ],
          "format": {"duration": "12.5"}
        }"#;
        let p = parse_probe(json).unwrap();
        assert_eq!((p.width, p.height), (Some(1080), Some(1920)));
        assert_eq!(p.duration_ms, Some(12500));
        assert_eq!(p.num_frames, None);
        assert_eq!(p.has_audio, Some(false));
    }
}
