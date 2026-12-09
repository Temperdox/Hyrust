//! Playing video and audio in the viewer (the `video` feature).
//!
//! FFmpeg's libraries read and decode the file on a thread of the player's
//! own; `cpal` plays the sound. The sound is the clock: a picture is shown
//! when the sound has reached its time, so the two stay together. A file
//! with no sound, or a computer with nothing to play it on, goes by the
//! wall clock. A file plays round and round, as the web app's does.
//!
//! The file is not fetched first: FFmpeg reads it through [`Remote`],
//! which asks the server for the bytes from wherever FFmpeg is reading
//! (a range request over the app's own connection, so the sign-in and a
//! pinned certificate work as everywhere else). A file starts as soon as
//! its first part has come, and moving along it asks from the new place.
//!
//! The interface never waits for any of it: it asks for the newest
//! picture each frame and tells the thread what to do (pause, seek, stop)
//! through [`Shared`].

use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use eframe::egui::{self, Context};
use ffmpeg_next as ffmpeg;
use hyrust_client::Client;

/// Pictures decoded ahead of the clock, and the most ever kept (sound
/// packets lie between picture packets, so reading on for sound can run
/// pictures up).
const AHEAD: usize = 6;
const AHEAD_MOST: usize = 90;
/// Seconds of sound kept ready.
const SOUND_AHEAD: f64 = 0.6;

/// The start of a file, fetched before it is played (while a neighbour
/// is on show) so that it starts at once: empty until it has come.
pub type Head = Arc<OnceLock<Vec<u8>>>;

/// How much of a file's start is fetched ahead: a few seconds of most
/// video. The rest is read as it plays.
pub const HEAD_BYTES: u64 = 4 * 1024 * 1024;

/// Fetch a file's start into a [`Head`]. Blocks; for another thread.
pub fn fetch_head(client: &Client, id: u32, head: &Head) {
    let mut bytes = Vec::new();
    if let Ok(body) = client.content_from(id, 0) {
        // what came before a failure is still the file's start
        let _ = body.take(HEAD_BYTES).read_to_end(&mut bytes);
    }
    let _ = head.set(bytes);
}

/// No sound comes out, whatever the volume: set for the scripted runs
/// that take pictures of the app (`--screenshot`), which must never be
/// heard (the owner, 2026-12-08). The sound is still decoded and still
/// the clock, so a muted run plays exactly as a heard one.
pub static MUTED: AtomicBool = AtomicBool::new(false);

/// The volume, 0 to 1, as the bits of an `f32`: one setting for every
/// file played, kept with the app's settings and so the same the next
/// time the app opens.
static VOLUME: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

pub fn volume() -> f32 {
    f32::from_bits(VOLUME.load(Ordering::Relaxed))
}

pub fn set_volume(volume: f32) {
    VOLUME.store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

/// As far ahead of an open answer as a read may be for the answer to be
/// read on to there; further, or behind, and the server is asked afresh.
const READ_ON: u64 = 512 * 1024;

/// Opens a file on a server from a byte on: the library's
/// (`/files/{id}/content`) or the booru's (`/files/f{sha}`).
pub type Opener = Arc<dyn Fn(u64) -> io::Result<Box<dyn Read + Send>> + Send + Sync>;

/// A file on the server, read as FFmpeg asks: from anywhere, in order
/// from there.
struct Remote {
    open: Opener,
    len: u64,
    /// Where the next read is from.
    at: u64,
    /// An answer still arriving, and where in the file its next byte is.
    body: Option<(u64, Box<dyn Read + Send>)>,
    /// The file's start, if it was fetched ahead.
    head: Option<Head>,
}

impl Read for Remote {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.len || buf.is_empty() {
            return Ok(0);
        }
        // from what was fetched ahead, as far as that goes
        if let Some(head) = self.head.as_ref().and_then(|h| h.get())
            && let Some(rest) = usize::try_from(self.at).ok().and_then(|at| head.get(at..)).filter(|rest| !rest.is_empty())
        {
            let n = rest.len().min(buf.len());
            buf[..n].copy_from_slice(&rest[..n]);
            self.at += n as u64;
            return Ok(n);
        }
        // twice: an answer that has gone stale (a long pause, a dropped
        // connection) is asked for again once
        for last in [false, true] {
            if let Some((pos, body)) = &mut self.body
                && *pos != self.at
            {
                let ahead = self.at.checked_sub(*pos).filter(|n| *n <= READ_ON);
                match ahead.map(|n| io::copy(&mut body.take(n), &mut io::sink()).is_ok_and(|read| read == n)) {
                    Some(true) => *pos = self.at,
                    _ => self.body = None,
                }
            }
            if self.body.is_none() {
                let body = (self.open)(self.at)?;
                self.body = Some((self.at, body));
            }
            let Some((pos, body)) = &mut self.body else { continue };
            match body.read(buf) {
                Ok(n) if n > 0 => {
                    *pos += n as u64;
                    self.at += n as u64;
                    return Ok(n);
                }
                Ok(_) if last => return Ok(0),
                Err(e) if last => return Err(e),
                _ => self.body = None,
            }
        }
        Ok(0)
    }
}

impl Seek for Remote {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = at.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a place before the file's start"))?;
        Ok(self.at)
    }
}

/// What the interface and the player's thread tell each other.
#[derive(Default)]
struct Ctl {
    /// Asked for by the interface: go to this second.
    seek: Option<f64>,
    /// The newest picture, until the interface takes it.
    picture: Option<egui::ColorImage>,
    position: f64,
    duration: f64,
    error: Option<String>,
}

struct Shared {
    ctl: Mutex<Ctl>,
    /// Sound waiting to be played: left and right, in turn.
    sound: Mutex<VecDeque<f32>>,
    /// Pairs of samples played since the clock was last set.
    played: AtomicU64,
    paused: AtomicBool,
    /// A move along the file is under way: no sound until the picture
    /// from the new place is showing. Without this the sound from the new
    /// place starts, stops for the pictures to catch up, and starts again.
    holding: AtomicBool,
    /// This file is never heard, whatever the volume: one of a pair being
    /// compared, where two at once would only be noise.
    silent: AtomicBool,
    quit: AtomicBool,
}

/// A file being played. Dropping it stops the thread and the sound.
pub struct Player {
    shared: Arc<Shared>,
    texture: Option<egui::TextureHandle>,
    /// The picture on show, shared with its texture (no copy is made):
    /// what Ctrl+C copies.
    last: Option<Arc<egui::ColorImage>>,
    /// Kept so the sound goes on; never read.
    _stream: Option<cpal::Stream>,
}

impl Player {
    /// Start playing the server's file `id`, `len` bytes long. `name`
    /// (the file's name with its ending) helps FFmpeg tell what it is;
    /// `head` is its start, if that was fetched ahead. `fit` is the space
    /// it will be shown in, in pixels: pictures are made no larger than
    /// that as they are decoded (a 4K video in a small stage would
    /// otherwise cost tens of megabytes a frame to convert and draw).
    pub fn open(client: Client, id: u32, len: u64, name: String, head: Option<Head>, fit: [u32; 2], ctx: &Context) -> Self {
        let open: Opener = Arc::new(move |at| client.content_from(id, at).map_err(io::Error::other));
        Self::stream(open, len, name, head, fit, ctx)
    }

    /// Start playing what `open` reads, `len` bytes long; otherwise as
    /// [`Player::open`].
    pub fn stream(open: Opener, len: u64, name: String, head: Option<Head>, fit: [u32; 2], ctx: &Context) -> Self {
        let shared = Arc::new(Shared {
            ctl: Mutex::new(Ctl::default()),
            sound: Mutex::new(VecDeque::new()),
            played: AtomicU64::new(0),
            paused: AtomicBool::new(false),
            holding: AtomicBool::new(false),
            silent: AtomicBool::new(false),
            quit: AtomicBool::new(false),
        });
        let (stream, rate) = match speaker(&shared) {
            Some((stream, rate)) => (Some(stream), rate),
            None => (None, 0),
        };
        let (theirs, wake) = (Arc::clone(&shared), ctx.clone());
        std::thread::spawn(move || {
            let remote = Remote { open, len, at: 0, body: None, head };
            if let Err(e) = play(remote, &name, fit, &theirs, &wake, rate) {
                theirs.ctl.lock().expect("player").error = Some(e);
                wake.request_repaint();
            }
        });
        Self { shared, texture: None, last: None, _stream: stream }
    }

    /// The same player, never heard.
    pub fn silent(self) -> Self {
        self.shared.silent.store(true, Ordering::Relaxed);
        self
    }

    /// The picture to draw now, if the file has pictures and one has come.
    pub fn texture(&mut self, ctx: &Context) -> Option<&egui::TextureHandle> {
        // the picture was made ready on the player's thread: here it is only handed on
        if let Some(image) = self.shared.ctl.lock().expect("player").picture.take() {
            let image = Arc::new(image);
            self.last = Some(Arc::clone(&image));
            match &mut self.texture {
                Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                None => self.texture = Some(ctx.load_texture("hyrust-video", image, egui::TextureOptions::LINEAR)),
            }
        }
        self.texture.as_ref()
    }

    /// The picture on show now, as pixels (to copy it).
    pub fn frame(&self) -> Option<egui::ColorImage> {
        self.last.as_deref().cloned()
    }

    /// Where it is and how long the file is, in seconds (0 when the file
    /// does not say).
    pub fn times(&self) -> (f64, f64) {
        let ctl = self.shared.ctl.lock().expect("player");
        // a move that has been asked for and not yet made is where it is going
        (ctl.seek.unwrap_or(ctl.position), ctl.duration)
    }

    pub fn error(&self) -> Option<String> {
        self.shared.ctl.lock().expect("player").error.clone()
    }

    pub fn paused(&self) -> bool {
        self.shared.paused.load(Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Relaxed);
    }

    pub fn seek(&self, seconds: f64) {
        // silent from this moment, not from when the thread gets to it
        self.shared.holding.store(true, Ordering::Relaxed);
        self.shared.ctl.lock().expect("player").seek = Some(seconds.max(0.0));
    }

}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Relaxed);
    }
}

/// Open the computer's speakers: the stream that plays what is in
/// `shared.sound`, and how many samples a second it wants. `None` when
/// there is nothing to play sound on.
fn speaker(shared: &Arc<Shared>) -> Option<(cpal::Stream, u32)> {
    let device = cpal::default_host().default_output_device()?;
    let config = device.default_output_config().ok()?.config();
    let (channels, rate) = (config.channels as usize, config.sample_rate);
    let theirs = Arc::clone(shared);
    let stream = device
        .build_output_stream::<f32, _, _>(
            config,
            move |out: &mut [f32], _| {
                if theirs.paused.load(Ordering::Relaxed) || theirs.holding.load(Ordering::Relaxed) || channels == 0 {
                    out.fill(0.0);
                    return;
                }
                let volume = if MUTED.load(Ordering::Relaxed) || theirs.silent.load(Ordering::Relaxed) { 0.0 } else { volume() };
                let mut sound = theirs.sound.lock().expect("sound");
                let mut played = 0;
                for frame in out.chunks_mut(channels) {
                    let (left, right) = match (sound.pop_front(), sound.pop_front()) {
                        (Some(l), Some(r)) => {
                            played += 1;
                            (l * volume, r * volume)
                        }
                        _ => (0.0, 0.0),
                    };
                    if frame.len() == 1 {
                        frame[0] = (left + right) / 2.0;
                    } else {
                        frame.fill(0.0);
                        (frame[0], frame[1]) = (left, right);
                    }
                }
                theirs.played.fetch_add(played, Ordering::Relaxed);
            },
            |_| {},
            None,
        )
        .ok()?;
    stream.play().ok()?;
    Some((stream, rate))
}

/// A stream's unit of time in seconds.
fn seconds(base: ffmpeg::Rational) -> f64 {
    if base.denominator() == 0 { 0.0 } else { base.numerator() as f64 / base.denominator() as f64 }
}

struct Pictures {
    index: usize,
    unit: f64,
    decoder: ffmpeg::decoder::Video,
    scaler: ffmpeg::software::scaling::Context,
    size: [u32; 2],
}

struct Sound {
    index: usize,
    unit: f64,
    decoder: ffmpeg::decoder::Audio,
    resampler: ffmpeg::software::resampling::Context,
}

/// The player's thread: read, decode, and show each picture at its time,
/// until told to stop. `rate` is what the speakers want; 0 is no sound.
fn play(remote: Remote, name: &str, fit: [u32; 2], shared: &Shared, wake: &Context, rate: u32) -> Result<(), String> {
    let say = |e: ffmpeg::Error| e.to_string();
    ffmpeg::init().map_err(say)?;
    ffmpeg::util::log::set_level(ffmpeg::util::log::Level::Error);
    let io = ffmpeg::format::context::StreamIo::from_read_seek(remote).map_err(say)?;
    let mut input = ffmpeg::format::input_from_stream(io, Some(name), None).map_err(say)?;
    let duration = (input.duration() as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE)).max(0.0);

    let mut pictures = match input.streams().best(ffmpeg::media::Type::Video) {
        Some(stream) => {
            let mut context = ffmpeg::codec::context::Context::from_parameters(stream.parameters()).map_err(say)?;
            // every core decodes (0 lets FFmpeg choose how many): one alone cannot keep up with large video
            let mut threads = ffmpeg::codec::threading::Config::kind(ffmpeg::codec::threading::Type::Frame);
            threads.count = 0;
            context.set_threading(threads);
            let decoder = context.decoder().video().map_err(say)?;
            let (w, h) = (decoder.width().max(2), decoder.height().max(2));
            // no larger than the space it is shown in, the sides even
            let k = (f64::from(fit[0].max(160)) / f64::from(w)).min(f64::from(fit[1].max(160)) / f64::from(h)).min(1.0);
            let size = [((f64::from(w) * k) as u32).max(2) & !1, ((f64::from(h) * k) as u32).max(2) & !1];
            let scaler = ffmpeg::software::scaling::Context::get(decoder.format(), w, h, ffmpeg::format::Pixel::RGBA, size[0], size[1], ffmpeg::software::scaling::Flags::FAST_BILINEAR).map_err(say)?;
            Some(Pictures { index: stream.index(), unit: seconds(stream.time_base()), decoder, scaler, size })
        }
        None => None,
    };
    let mut sound = match input.streams().best(ffmpeg::media::Type::Audio).filter(|_| rate > 0) {
        Some(stream) => {
            let decoder = ffmpeg::codec::context::Context::from_parameters(stream.parameters()).map_err(say)?.decoder().audio().map_err(say)?;
            // a file that does not say how its channels lie gets the usual for their number
            let layout = if decoder.channel_layout().is_empty() { ffmpeg::ChannelLayout::default(i32::from(decoder.channels())) } else { decoder.channel_layout() };
            let packed = ffmpeg::format::Sample::F32(ffmpeg::format::sample::Type::Packed);
            let resampler = ffmpeg::software::resampling::Context::get(decoder.format(), layout, decoder.rate(), packed, ffmpeg::ChannelLayout::STEREO, rate).map_err(say)?;
            Some(Sound { index: stream.index(), unit: seconds(stream.time_base()), decoder, resampler })
        }
        None => None,
    };
    shared.ctl.lock().expect("player").duration = duration;
    if pictures.is_none() && sound.is_none() {
        return Err("nothing in this file can be played here".to_string());
    }

    // decoded pictures not yet due, each with its time
    let mut ahead: VecDeque<(f64, egui::ColorImage)> = VecDeque::new();
    // the clock: `base` is its value when `played` (or `ran`) was 0
    let mut base = 0.0;
    let mut ran = 0.0;
    let mut last = Instant::now();
    // set from the first sound after a start or a seek
    let mut sound_base: Option<f64> = None;
    // nothing is shown or played from before this (a seek lands on the
    // key frame before where it was asked to go)
    let mut from = 0.0;
    // the first picture after a start or a seek shows even while paused
    let mut first = true;
    let mut ended = false;

    while !shared.quit.load(Ordering::Relaxed) {
        let paused = shared.paused.load(Ordering::Relaxed);
        let now = Instant::now();
        if !paused {
            ran += now.duration_since(last).as_secs_f64();
        }
        last = now;

        let seek = shared.ctl.lock().expect("player").seek.take();
        if let Some(to) = seek {
            let to = if duration > 0.0 { to.min((duration - 0.05).max(0.0)) } else { to };
            let at = (to * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;
            if input.seek(at, ..at + 1).is_ok() {
                if let Some(p) = &mut pictures {
                    p.decoder.flush();
                }
                if let Some(s) = &mut sound {
                    s.decoder.flush();
                }
                ahead.clear();
                shared.sound.lock().expect("sound").clear();
                shared.played.store(0, Ordering::Relaxed);
                (base, ran, from, sound_base, first, ended) = (to, 0.0, to, None, true, false);
            }
        }

        let clock = match (&sound, sound_base) {
            (Some(_), Some(start)) => start + shared.played.load(Ordering::Relaxed) as f64 / f64::from(rate),
            (Some(_), None) => base,
            (None, _) => base + ran,
        };
        // show the newest picture that is due
        let mut due = None;
        while ahead.front().is_some_and(|(at, _)| *at <= clock || first) {
            due = ahead.pop_front().map(|(_, picture)| picture);
            first = false;
        }
        {
            let mut ctl = shared.ctl.lock().expect("player");
            ctl.position = clock;
            if let Some(picture) = due {
                ctl.picture = Some(picture);
                wake.request_repaint();
            }
        }

        let waiting = shared.sound.lock().expect("sound").len() as f64 / 2.0 / f64::from(rate.max(1));
        // a move along the file is over when the picture from the new place
        // is showing (or there are no pictures) and some sound is ready
        if shared.holding.load(Ordering::Relaxed) && (pictures.is_none() || !first) && (sound.is_none() || waiting > 0.15 || ended) {
            shared.holding.store(false, Ordering::Relaxed);
        }
        if ended {
            // round again once everything decoded has been shown and heard
            if ahead.is_empty() && (sound.is_none() || waiting < 0.02) && !paused {
                shared.ctl.lock().expect("player").seek = Some(0.0);
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let want_pictures = pictures.is_some() && ahead.len() < AHEAD;
        let want_sound = sound.is_some() && waiting < SOUND_AHEAD;
        if !(want_pictures || want_sound) || ahead.len() >= AHEAD_MOST || (paused && !first) {
            std::thread::sleep(Duration::from_millis(4));
            continue;
        }

        let mut packet = ffmpeg::Packet::empty();
        let at_end = match packet.read(&mut input) {
            Ok(()) => false,
            Err(ffmpeg::Error::Eof) => true,
            Err(e) => return Err(e.to_string()),
        };
        if let Some(p) = &mut pictures
            && (at_end || packet.stream() == p.index)
        {
            let sent = if at_end { p.decoder.send_eof() } else { p.decoder.send_packet(&packet) };
            if sent.is_ok() {
                let mut frame = ffmpeg::frame::Video::empty();
                while p.decoder.receive_frame(&mut frame).is_ok() {
                    let at = frame.timestamp().or(frame.pts()).map_or(clock, |t| t as f64 * p.unit);
                    if at < from - 0.001 {
                        continue;
                    }
                    // one that is already late is not worth converting: when
                    // decoding cannot keep up, pictures are dropped and the
                    // sound and the rest of the app go on
                    if !first && at < clock - 0.08 {
                        continue;
                    }
                    let mut rgba = ffmpeg::frame::Video::empty();
                    if p.scaler.run(&frame, &mut rgba).is_err() {
                        continue;
                    }
                    let (w, h) = (p.size[0] as usize, p.size[1] as usize);
                    let (data, stride) = (rgba.data(0), rgba.stride(0));
                    // video has no see-through, so its bytes are colours as egui keeps them
                    let image = if stride == w * 4 {
                        egui::ColorImage::from_rgba_premultiplied([w, h], &data[..w * h * 4])
                    } else {
                        let mut bytes = Vec::with_capacity(w * h * 4);
                        for row in 0..h {
                            bytes.extend_from_slice(&data[row * stride..row * stride + w * 4]);
                        }
                        egui::ColorImage::from_rgba_premultiplied([w, h], &bytes)
                    };
                    ahead.push_back((at, image));
                }
            }
        }
        if let Some(s) = &mut sound
            && (at_end || packet.stream() == s.index)
        {
            let sent = if at_end { s.decoder.send_eof() } else { s.decoder.send_packet(&packet) };
            if sent.is_ok() {
                let mut frame = ffmpeg::frame::Audio::empty();
                while s.decoder.receive_frame(&mut frame).is_ok() {
                    let at = frame.timestamp().or(frame.pts()).map(|t| t as f64 * s.unit);
                    if at.is_some_and(|at| at < from - 0.05) {
                        continue;
                    }
                    let mut out = ffmpeg::frame::Audio::empty();
                    if s.resampler.run(&frame, &mut out).is_err() || out.samples() == 0 {
                        continue;
                    }
                    if sound_base.is_none() {
                        sound_base = Some(at.unwrap_or(base));
                    }
                    let bytes = &out.data(0)[..out.samples() * 2 * 4];
                    shared.sound.lock().expect("sound").extend(bytes.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)));
                }
            }
        }
        ended = at_end;
    }
    Ok(())
}

/// Seconds as a player shows them: `1:05`, or `1:02:03` from an hour up.
pub fn clock_words(seconds: f64) -> String {
    let whole = seconds.max(0.0).round() as u64;
    let (h, m, s) = (whole / 3600, whole / 60 % 60, whole % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_a_player_shows_them() {
        assert_eq!(clock_words(0.0), "0:00");
        assert_eq!(clock_words(65.2), "1:05");
        assert_eq!(clock_words(3723.0), "1:02:03");
    }
}
