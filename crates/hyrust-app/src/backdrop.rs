//! The app's background as a slow show of pictures from the archive
//! (`Backdrop.tsx`, `state/backdrop.ts`): one fading into the next behind
//! the pages, under a veil of the ground colour. Opt in, and kept with
//! the app's settings: it is about this screen, not the library.
//!
//! Stream mode is obeyed: a file it blurs or hides is never shown, and
//! one that is showing when it comes on is taken away at once and
//! another shown, whatever the interval.

use std::collections::VecDeque;
use std::sync::{OnceLock, RwLock, mpsc};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Context, Painter, Rect, TextureHandle, Vec2, pos2, vec2};
use hyrust_api_types::{InboxScope, SearchRequest, SortField};
use hyrust_client::Client;
use serde::{Deserialize, Serialize};

/// Never faster than this: each change downloads a whole picture.
pub const SHORTEST: Duration = Duration::from_secs(5);
/// How long one picture takes to fade into the next, in seconds; and
/// how long one stream mode forbids takes to go.
const FADE: f32 = 1.8;
const GONE: f32 = 0.2;
/// How many random pictures are asked for at a time.
const BATCH: usize = 200;
/// No picture is made larger than this a side: it is a background.
const LARGEST: u32 = 2048;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    Seconds,
    #[default]
    Minutes,
    Hours,
}

pub const UNITS: [(Unit, &str, f64); 3] = [(Unit::Seconds, "seconds", 1.0), (Unit::Minutes, "minutes", 60.0), (Unit::Hours, "hours", 3600.0)];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// How long each picture stays, in `unit`s.
    pub every: f64,
    pub unit: Unit,
    /// How strongly the pictures show, 0 to 100: 0 is only the theme's
    /// ground colour, 100 the picture as it is.
    pub strength: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { enabled: false, every: 5.0, unit: Unit::Minutes, strength: 38 }
    }
}

impl Settings {
    fn sound(mut self) -> Self {
        if !(self.every.is_finite() && self.every > 0.0) {
            self.every = Self::default().every;
        }
        self.strength = self.strength.min(100);
        self
    }

    /// How long each picture stays.
    pub fn interval(&self) -> Duration {
        let unit = UNITS.iter().find(|u| u.0 == self.unit).map_or(60.0, |u| u.2);
        Duration::from_secs_f64((self.every * unit).min(1e9)).max(SHORTEST)
    }
}

fn kept() -> &'static RwLock<Settings> {
    static KEPT: OnceLock<RwLock<Settings>> = OnceLock::new();
    KEPT.get_or_init(RwLock::default)
}

pub fn get() -> Settings {
    kept().read().expect("backdrop").clone()
}

pub fn set(settings: Settings) {
    *kept().write().expect("backdrop") = settings.sound();
}

/// What to paint behind the pages this frame: each picture with its
/// size and how much of it shows, and how thick the veil over them is.
pub struct Drawn {
    layers: Vec<(egui::TextureId, Vec2, f32)>,
    veil: f32,
}

impl Drawn {
    /// Over `rect`, each picture covering it (`object-fit: cover`), then
    /// the veil of the ground colour.
    pub fn paint(&self, painter: &Painter, rect: Rect, canvas: Color32) {
        let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        for (texture, size, alpha) in &self.layers {
            if size.x <= 0.0 || size.y <= 0.0 {
                continue;
            }
            let scale = (rect.width() / size.x).max(rect.height() / size.y);
            let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(rect.width() / (size.x * scale), rect.height() / (size.y * scale)));
            painter.image(*texture, rect, uv, Color32::from_white_alpha((alpha.clamp(0.0, 1.0) * 255.0) as u8));
        }
        painter.rect_filled(rect, 0.0, canvas.gamma_multiply(self.veil));
    }
}

struct Layer {
    id: u32,
    texture: TextureHandle,
    /// When it came, or when it began to go.
    since: Instant,
    /// Going at once, because stream mode says it must not show.
    quick: bool,
}

enum Msg {
    Pool(Vec<(u32, String)>),
    Picture(u32, Option<egui::ColorImage>),
}

/// Where the pictures come from: the management API's archive. (The
/// booru view has none: it has the web booru's ambient colour instead.)
#[derive(Clone)]
pub enum Source {
    Library(Client),
}

impl Source {
    /// A random batch of still pictures: their ids, and for the booru
    /// their hashes (what it serves files by).
    fn batch(&self, seed: u64) -> Vec<(u32, String)> {
        match self {
            Source::Library(client) => {
                // still pictures only, and none so large it would hold the app up
                let request = SearchRequest { scope: InboxScope::Archive, terms: vec!["system:filetype=image".to_string(), "system:size<30mb".to_string()], file_domain: None, tag_domain: None, sort: SortField::Random, descending: false, offset: 0, limit: BATCH, seed: Some(seed), ids_only: true };
                let mut ids = client.search(&request).map(|found| found.result.ids).unwrap_or_default();
                if ids.is_empty() {
                    // nothing archived yet (a new library is all inbox): any of the files
                    ids = client.search(&SearchRequest { scope: InboxScope::All, ..request }).map(|found| found.result.ids).unwrap_or_default();
                }
                ids.into_iter().map(|id| (id, String::new())).collect()
            }
        }
    }

    /// One picture's bytes: the file, or the booru's reduced copy (a
    /// background needs no more).
    fn bytes(&self, id: u32, _sha256: &str) -> Option<Vec<u8>> {
        match self {
            Source::Library(client) => {
                let mut bytes = Vec::new();
                client.content(id, &mut bytes).ok().map(|_| bytes)
            }
        }
    }
}

/// Whether stream mode keeps a picture from the background: they are the
/// library's files, so it is the files' lists that say.
fn not_now(id: u32) -> bool {
    crate::stream::Scope::Files.covered(id)
}

/// The show on one server.
pub struct Show {
    source: Source,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    /// What is left of the last random batch.
    pool: VecDeque<(u32, String)>,
    /// A batch or a picture is being fetched.
    busy: bool,
    /// The batch just fetched has not given a picture yet: if it gives
    /// none, there is nothing to show for now.
    fresh: bool,
    current: Option<Layer>,
    leaving: Vec<Layer>,
    next_at: Instant,
}

impl Show {
    pub fn new(source: Source) -> Self {
        let (tx, rx) = mpsc::channel();
        Self { source, tx, rx, pool: VecDeque::new(), busy: false, fresh: false, current: None, leaving: Vec::new(), next_at: Instant::now() }
    }

    fn leave(&mut self, quick: bool) {
        if let Some(layer) = self.current.take() {
            self.leaving.push(Layer { since: Instant::now(), quick, ..layer });
        }
    }

    /// Show the next picture stream mode allows: from what is left of
    /// the last random batch, else ask for a new one.
    fn advance(&mut self, ctx: &Context, every: Duration) {
        let showing = self.current.as_ref().map(|l| l.id);
        let (source, tx, wake) = (self.source.clone(), self.tx.clone(), ctx.clone());
        while let Some((id, sha256)) = self.pool.pop_front() {
            if not_now(id) || Some(id) == showing {
                continue;
            }
            (self.busy, self.fresh) = (true, false);
            let most = ctx.input(|i| i.max_texture_side as u32).min(LARGEST);
            std::thread::spawn(move || {
                let picture = source.bytes(id, &sha256).and_then(|bytes| crate::viewer::decode_full(&bytes, most).ok()).and_then(|frames| frames.into_iter().next()).map(|frame| frame.0);
                let _ = tx.send(Msg::Picture(id, picture));
                wake.request_repaint();
            });
            return;
        }
        if self.fresh {
            // a whole batch with nothing to show: what is there stays, and the next turn asks again
            (self.fresh, self.next_at) = (false, Instant::now() + every);
            return;
        }
        (self.busy, self.fresh) = (true, true);
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Pool(source.batch(seed)));
            wake.request_repaint();
        });
    }

    /// Move the show on and say what to paint this frame, if anything.
    pub fn frame(&mut self, ctx: &Context) -> Option<Drawn> {
        let settings = get();
        let (now, every) = (Instant::now(), settings.interval());
        while let Ok(msg) = self.rx.try_recv() {
            self.busy = false;
            match msg {
                Msg::Pool(ids) => self.pool = ids.into(),
                // stream mode may have come on while it was fetched
                Msg::Picture(id, Some(image)) if settings.enabled && !not_now(id) => {
                    self.leave(false);
                    self.current = Some(Layer { id, texture: ctx.load_texture("backdrop", image, egui::TextureOptions::LINEAR), since: now, quick: false });
                    self.next_at = now + every;
                }
                Msg::Picture(..) => {}
            }
        }
        if !settings.enabled {
            // turned off: fade to none
            self.pool.clear();
            self.leave(false);
            // turned on again: a picture at once
            self.next_at = now;
        } else {
            if self.current.as_ref().is_some_and(|l| not_now(l.id)) {
                self.leave(true);
            }
            // a window nobody is looking at does not download pictures
            let away = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
            if !self.busy && !away && (now >= self.next_at || (self.current.is_none() && (self.fresh || !self.pool.is_empty()))) {
                self.advance(ctx, every);
            }
        }
        self.leaving.retain(|l| l.since.elapsed().as_secs_f32() < if l.quick { GONE } else { FADE });
        let mut layers: Vec<(egui::TextureId, Vec2, f32)> = self.leaving.iter().map(|l| (l.texture.id(), l.texture.resolution_vec2(), 1.0 - l.since.elapsed().as_secs_f32() / if l.quick { GONE } else { FADE })).collect();
        let mut fading = !layers.is_empty();
        if let Some(l) = &self.current {
            let shown = (l.since.elapsed().as_secs_f32() / FADE).min(1.0);
            fading |= shown < 1.0;
            layers.push((l.texture.id(), l.texture.resolution_vec2(), shown));
        }
        if fading {
            ctx.request_repaint();
        } else if settings.enabled {
            ctx.request_repaint_after(self.next_at.saturating_duration_since(now).max(Duration::from_millis(200)));
        }
        (!layers.is_empty()).then(|| Drawn { layers, veil: 1.0 - settings.strength as f32 / 100.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_stays_no_less_than_five_seconds() {
        let s = |every, unit| Settings { every, unit, ..Settings::default() }.sound();
        assert_eq!(s(1.0, Unit::Seconds).interval(), SHORTEST);
        assert_eq!(s(90.0, Unit::Seconds).interval(), Duration::from_secs(90));
        assert_eq!(s(2.0, Unit::Hours).interval(), Duration::from_secs(7200));
        // nonsense is the default again
        assert_eq!(s(f64::NAN, Unit::Minutes).interval(), Duration::from_secs(300));
        assert_eq!(Settings { strength: 400, ..Settings::default() }.sound().strength, 100);
    }
}
