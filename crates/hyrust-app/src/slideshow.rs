//! The booru's slideshow, as the web booru has it (`apps/booru/index.html`,
//! "slideshow"): a page to set it up (tags, the places to draw from, how
//! often pictures with some tag come up, the timing), and the show itself
//! over the whole window: pictures crossfading on black, a settings panel
//! on the left that folds away, the keys and the stop button at the bottom
//! right, all of which fade out half a cycle after the mouse last moved.
//!
//! The keys: the arrows go back and on (through what was shown, then to
//! new pictures), space pauses, Esc stops. While paused the wheel zooms
//! about the pointer and a drag moves the zoomed picture.
//!
//! The show draws at random, as the web's does: each place is asked once
//! per frequency line how many pictures it has, a line is chosen by weight
//! times count, then a random page of it and a picture on that page, so a
//! large library is never read whole. One picture is always loaded ahead.
//! Videos and animations are shown too unless the setting leaves them
//! out: they play muted and round and round, as the web's do.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, ColorImage, Context, CursorIcon, Event, Id, Key, Order, Rect, Sense, Shape, Stroke, StrokeKind, TextureHandle, Ui, Vec2, pos2, vec2};
use hyrust_client::booru::{Booru, Collection, Place, Post};
use serde::{Deserialize, Serialize};

use crate::kit::icon::{Icon, Part};
use crate::kit::paint::{self, corner};
use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::{Shade, Tokens};
use crate::kit::{self, Button, Field};
use crate::suggest::{Sep, Suggest};

// ------------------------------------------------------------- settings

/// How often pictures with a tag come up against the rest (`SS_W`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weight {
    #[default]
    High,
    Medium,
    Low,
    Rare,
}

impl Weight {
    const ALL: [Weight; 4] = [Weight::High, Weight::Medium, Weight::Low, Weight::Rare];
    const NAMES: [&'static str; 4] = ["high", "medium", "low", "rare"];

    fn factor(self) -> f64 {
        match self {
            Weight::High => 4.0,
            Weight::Medium => 1.0,
            Weight::Low => 0.3,
            Weight::Rare => 0.06,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Frequency {
    pub tag: String,
    pub weight: Weight,
}

/// What the show shows and how (`SS_DEF`), kept with the app's settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Tags every picture must have, `-tag` to leave pictures out.
    pub tags: String,
    /// `feed` (home), `all` (posts), `favs`, `c<id>` (a collection).
    pub places: Vec<String>,
    pub frequency: Vec<Frequency>,
    /// Seconds a picture stays.
    pub interval: f32,
    pub fade_out: f32,
    pub fade_in: f32,
    /// Fill the window, cutting the picture's edges.
    pub fill: bool,
    /// Videos and animations too (videos play without sound).
    pub moving: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { tags: String::new(), places: vec!["all".to_string()], frequency: Vec::new(), interval: 8.0, fade_out: 1.5, fade_in: 1.5, fill: false, moving: true }
    }
}

static KEPT: LazyLock<Mutex<Settings>> = LazyLock::new(|| Mutex::new(Settings::default()));

/// The settings as the app keeps them.
pub fn get() -> Settings {
    KEPT.lock().map(|s| s.clone()).unwrap_or_default()
}

/// Taken from the app's settings as it starts.
pub fn set(settings: Settings) {
    if let Ok(mut kept) = KEPT.lock() {
        *kept = settings;
    }
}

fn place_of(key: &str) -> Option<Place> {
    match key {
        "all" => Some(Place::All),
        "feed" => Some(Place::Feed),
        "favs" => Some(Place::Favourites),
        _ => key.strip_prefix('c').and_then(|n| n.parse().ok()).map(Place::Collection),
    }
}

fn secs(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 { format!("{} s", v.round()) } else { format!("{v:.1} s") }
}

// ------------------------------------------------------------ the draw

/// One search in one place, with how many pictures it has and the pages
/// of it read so far.
struct Source {
    query: String,
    weight: f64,
    place: Place,
    total: u64,
    page_size: usize,
    pages: HashMap<usize, Vec<Post>>,
}

type Sources = Arc<Mutex<Vec<Source>>>;

/// A cheap random number: good enough to pick pictures.
fn random() -> u64 {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
    let mut z = nanos ^ COUNT.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// One search per frequency line, each without the tags of the lines
/// before it, and one for the rest, in every place ticked: a picture goes
/// by the first line it matches, so a line's weight is exactly its
/// pictures'. Those with nothing in them are left out.
fn build(booru: &Booru, s: &Settings) -> Result<Vec<Source>, String> {
    let mut tags: Vec<(String, f64)> = Vec::new();
    for f in &s.frequency {
        let tag = f.tag.trim().trim_start_matches('-').split_whitespace().collect::<Vec<_>>().join("_");
        if !tag.is_empty() && !tags.iter().any(|t| t.0 == tag) {
            tags.push((tag, f.weight.factor()));
        }
    }
    let base = s.tags.trim().to_string();
    let join = |parts: Vec<String>| parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
    let mut lines: Vec<(String, f64)> = tags.iter().enumerate().map(|(i, (tag, w))| (join(std::iter::once(base.clone()).chain([tag.clone()]).chain(tags[..i].iter().map(|t| format!("-{}", t.0))).collect()), *w)).collect();
    lines.push((join(std::iter::once(base.clone()).chain(tags.iter().map(|t| format!("-{}", t.0))).collect()), 1.0));
    let mut out = Vec::new();
    for key in &s.places {
        let Some(place) = place_of(key) else { continue };
        for (query, weight) in &lines {
            let got = booru.listing(query, 0, place, None, "art").map_err(|e| e.to_string())?;
            if got.total > 0 {
                out.push(Source { query: query.clone(), weight: *weight, place, total: got.total, page_size: got.page_size.max(1), pages: HashMap::from([(0, got.posts)]) });
            }
        }
    }
    Ok(out)
}

/// A picture not shown yet this round, by weight. `None` when every try
/// lands on shown ones (the caller starts the round over) or nothing is
/// there.
fn pick(booru: &Booru, sources: &Sources, shown: &HashSet<u32>, moving: bool) -> Option<Post> {
    for _ in 0..14 {
        let (query, place, page, cached) = {
            let list = sources.lock().ok()?;
            let total: f64 = list.iter().map(|s| s.weight * s.total as f64).sum();
            if total <= 0.0 {
                return None;
            }
            let mut r = (random() % 1_000_000) as f64 / 1_000_000.0 * total;
            let i = list.iter().position(|s| {
                r -= s.weight * s.total as f64;
                r < 0.0
            });
            let s = &list[i.unwrap_or(0)];
            let pages = s.total.div_ceil(s.page_size as u64).max(1);
            let page = (random() % pages) as usize;
            (s.query.clone(), s.place, page, s.pages.get(&page).cloned())
        };
        let posts = match cached {
            Some(posts) => posts,
            None => {
                let posts = booru.listing(&query, page, place, None, "art").map(|p| p.posts).unwrap_or_default();
                if let Ok(mut list) = sources.lock()
                    && let Some(s) = list.iter_mut().find(|s| s.query == query && s.place == place)
                {
                    s.pages.insert(page, posts.clone());
                }
                posts
            }
        };
        let fresh: Vec<&Post> = posts.iter().filter(|p| (moving || !p.is_moving()) && !shown.contains(&p.id) && !crate::stream::Scope::Booru.hidden(p.id)).collect();
        if !fresh.is_empty() {
            return Some(fresh[(random() % fresh.len() as u64) as usize].clone());
        }
    }
    None
}

/// The picture, at most `most` on a side; a large file comes as its
/// preview, a video as its thumbnail (shown until the player's first
/// frame).
/// A picture loaded, and stream mode's blurred copy of it.
type Pic = (ColorImage, ColorImage);

fn load(booru: &Booru, post: &Post, most: u32) -> Option<Pic> {
    // the booru keeps no preview of a video: its thumbnail
    let bytes = if post.is_video() {
        booru.thumbnail(&post.sha256)
    } else if post.size >= 4 * 1024 * 1024 {
        booru.preview(&post.sha256)
    } else {
        booru.file(&post.sha256)
    }
    .ok()?;
    let image = crate::viewer::decode_full(&bytes, most).ok()?.into_iter().next()?.0;
    let veil = crate::stream::Scope::Booru.veil(&image);
    Some((image, veil))
}

enum Msg {
    /// What to draw from, gathered: to start the show, or again while it
    /// runs (the tags or places changed).
    Built { n: u64, start: bool, result: Result<Vec<Source>, String> },
    /// The picture loaded ahead (`None`: nothing could be drawn or loaded).
    Ahead { n: u64, got: Option<(Post, Pic)>, round_over: bool },
    /// One from the history, loaded again.
    Again { n: u64, at: usize, image: Option<Pic>, manual: bool },
}

enum Ahead {
    None,
    Loading,
    Ready(Box<(Post, Pic)>),
}

/// A picture and its blurred copy (stream mode's).
#[derive(Clone)]
struct Slide {
    picture: TextureHandle,
    veil: TextureHandle,
}

/// A picture on the screen, fading in or out.
struct Layer {
    /// The post's id: stream mode asks by it.
    id: u32,
    texture: Slide,
    since: Instant,
    seconds: f32,
    /// A video or an animation playing (muted, round and round, as the
    /// web's `<video muted loop>`): its frames are drawn once they come.
    #[cfg(feature = "video")]
    player: Option<Box<crate::video::Player>>,
}

impl Layer {
    /// What to draw now: blurred while stream mode catches it, else the
    /// newest frame of a playing post, else the still.
    fn picture(&mut self, ctx: &Context) -> TextureHandle {
        if crate::stream::Scope::Booru.blurred(self.id) {
            return self.texture.veil.clone();
        }
        #[cfg(feature = "video")]
        if let Some(frame) = self.player.as_mut().and_then(|p| p.texture(ctx).cloned()) {
            return frame;
        }
        #[cfg(not(feature = "video"))]
        let _ = ctx;
        self.texture.picture.clone()
    }

    fn playing(&self) -> bool {
        #[cfg(feature = "video")]
        return self.player.is_some() && !crate::stream::Scope::Booru.blurred(self.id);
        #[cfg(not(feature = "video"))]
        false
    }
}

impl Layer {
    fn done(&self) -> f32 {
        if self.seconds <= 0.0 { 1.0 } else { (self.since.elapsed().as_secs_f32() / self.seconds).clamp(0.0, 1.0) }
    }
}

// -------------------------------------------------------------- the show

pub struct Show {
    booru: Booru,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    pub s: Settings,
    running: bool,
    starting: bool,
    /// Said on the setup page: why it would not start.
    refusal: Option<String>,
    paused: bool,
    began: Instant,
    sources: Sources,
    /// Bumped as the show stops or what it draws from changes: what was
    /// on its way is then dropped.
    draw_n: u64,
    /// Bumped as a picture is shown: a history picture still loading is
    /// dropped.
    show_n: u64,
    build_n: u64,
    rebuild_at: Option<Instant>,
    hist: Vec<Post>,
    at: Option<usize>,
    shown: HashSet<u32>,
    ahead: Ahead,
    /// The next picture is wanted as soon as it is loaded (by hand or not).
    want: Option<bool>,
    /// The pictures held, each with its blurred copy, by post.
    textures: Vec<(u32, Slide)>,
    /// Stream mode's changes as last seen (`stream::epochs`).
    stream_seen: (u64, u64),
    current: Option<Layer>,
    leaving: Vec<Layer>,
    next_at: Option<Instant>,
    empty: bool,
    note: String,
    panel_open: bool,
    panel_body: f32,
    woke: Instant,
    zoom: f32,
    pan: Vec2,
    /// When each key on the guide was last pressed, to light it.
    hit: [Option<Instant>; 4],
    add: String,
    find: Suggest,
    adding: Suggest,
    lines: Suggest,
}

const PANEL_W: f32 = 268.0;
const DARK: Color32 = Color32::from_rgba_premultiplied(5, 7, 10, 209);
const LIGHT: Color32 = Color32::from_rgb(0xee, 0xf2, 0xf8);

impl Show {
    pub fn new(booru: Booru) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            find: Suggest::booru(booru.clone()),
            adding: Suggest::booru(booru.clone()),
            lines: Suggest::booru(booru.clone()),
            booru,
            tx,
            rx,
            s: get(),
            running: false,
            starting: false,
            refusal: None,
            paused: false,
            began: Instant::now(),
            sources: Arc::new(Mutex::new(Vec::new())),
            draw_n: 0,
            show_n: 0,
            build_n: 0,
            rebuild_at: None,
            hist: Vec::new(),
            at: None,
            shown: HashSet::new(),
            ahead: Ahead::None,
            want: None,
            textures: Vec::new(),
            stream_seen: crate::stream::Scope::Booru.epochs(),
            current: None,
            leaving: Vec::new(),
            next_at: None,
            empty: false,
            note: String::new(),
            panel_open: false,
            panel_body: 0.0,
            woke: Instant::now(),
            zoom: 1.0,
            pan: Vec2::ZERO,
            hit: [None; 4],
            add: String::new(),
        }
    }

    pub fn running(&self) -> bool {
        self.running
    }

    fn keep(&self) {
        if get() != self.s {
            set(self.s.clone());
        }
    }

    fn spawn(&self, ctx: &Context, work: impl FnOnce(&Booru) -> Msg + Send + 'static) {
        let (booru, tx, wake) = (self.booru.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&booru));
            wake.request_repaint();
        });
    }

    fn gather(&mut self, ctx: &Context, start: bool) {
        self.build_n += 1;
        let (n, settings) = (self.build_n, self.s.clone());
        self.spawn(ctx, move |b| Msg::Built { n, start, result: build(b, &settings) });
    }

    fn start(&mut self, ctx: &Context) {
        if self.starting {
            return;
        }
        self.keep();
        if self.s.places.is_empty() {
            self.refusal = Some("tick at least one place to show pictures from".to_string());
            return;
        }
        (self.starting, self.refusal) = (true, None);
        self.gather(ctx, true);
    }

    pub fn stop(&mut self) {
        if !self.running && !self.starting {
            return;
        }
        (self.running, self.starting, self.paused) = (false, false, false);
        self.draw_n += 1;
        self.show_n += 1;
        self.build_n += 1;
        (self.ahead, self.want, self.next_at, self.rebuild_at) = (Ahead::None, None, None, None);
        (self.current, self.leaving) = (None, Vec::new());
        self.textures.clear();
        self.zoom_reset();
    }

    fn zoom_reset(&mut self) {
        (self.zoom, self.pan) = (1.0, Vec2::ZERO);
    }

    fn most(ctx: &Context) -> u32 {
        ctx.input(|i| i.max_texture_side as u32).min(4096)
    }

    /// Load the next new picture ahead of time.
    fn load_ahead(&mut self, ctx: &Context) {
        if !matches!(self.ahead, Ahead::None) {
            return;
        }
        self.ahead = Ahead::Loading;
        let (n, sources, shown, most, moving) = (self.draw_n, self.sources.clone(), self.shown.clone(), Self::most(ctx), self.s.moving);
        self.spawn(ctx, move |b| {
            let mut round_over = false;
            let mut shown = shown;
            for _ in 0..4 {
                let post = match pick(b, &sources, &shown, moving) {
                    Some(p) => p,
                    None if !round_over && !shown.is_empty() => {
                        // every try landed on shown ones: the round starts over
                        round_over = true;
                        shown.clear();
                        match pick(b, &sources, &shown, moving) {
                            Some(p) => p,
                            None => break,
                        }
                    }
                    None => break,
                };
                if let Some(image) = load(b, &post, most) {
                    return Msg::Ahead { n, got: Some((post, image)), round_over };
                }
                shown.insert(post.id);
            }
            Msg::Ahead { n, got: None, round_over }
        });
    }

    fn texture_of(&mut self, ctx: &Context, post: &Post, (image, veil): Pic) -> Slide {
        let texture = Slide {
            picture: ctx.load_texture(format!("slideshow-{}", post.id), image, egui::TextureOptions::LINEAR),
            veil: ctx.load_texture(format!("slideshow-veil-{}", post.id), veil, egui::TextureOptions::LINEAR),
        };
        self.textures.retain(|(id, _)| *id != post.id);
        self.textures.push((post.id, texture.clone()));
        if self.textures.len() > 16 {
            drop(self.textures.remove(0));
        }
        texture
    }

    /// A crossfade: the new picture fades in over the one on the screen
    /// while that fades out, never by way of black; by hand in half the
    /// time.
    fn put(&mut self, ctx: &Context, post: &Post, texture: Slide, manual: bool) {
        self.show_n += 1;
        self.zoom_reset();
        let k = if manual { 0.5 } else { 1.0 };
        let (out, inn) = (self.s.fade_out * k, self.s.fade_in * k);
        let had = self.current.is_some();
        if let Some(mut old) = self.current.take() {
            (old.since, old.seconds) = (Instant::now(), out);
            self.leaving.push(old);
        }
        #[cfg(feature = "video")]
        let player = post.is_moving().then(|| {
            let (booru, sha) = (self.booru.clone(), post.sha256.clone());
            let open: crate::video::Opener = Arc::new(move |at| booru.file_from(&sha, at).map_err(std::io::Error::other));
            let name = format!("{}.{}", post.sha256, post.extension.trim_start_matches('.'));
            let screen = ctx.content_rect().size() * ctx.pixels_per_point();
            Box::new(crate::video::Player::stream(open, post.size, name, None, [screen.x as u32, screen.y as u32], ctx).silent())
        });
        #[cfg(not(feature = "video"))]
        let _ = (ctx, post);
        self.current = Some(Layer {
            id: post.id,
            texture,
            since: Instant::now(),
            seconds: inn,
            #[cfg(feature = "video")]
            player,
        });
        self.empty = false;
        self.next_at = (!self.paused).then(|| Instant::now() + Duration::from_secs_f32(inn.max(if had { out } else { 0.0 }) + self.s.interval));
    }

    fn next(&mut self, ctx: &Context, manual: bool) {
        if !self.running {
            return;
        }
        self.next_at = None;
        // on through what was shown before
        if let Some(at) = self.at
            && at + 1 < self.hist.len()
        {
            self.goto(ctx, at + 1, manual);
            return;
        }
        match std::mem::replace(&mut self.ahead, Ahead::None) {
            Ahead::Ready(got) => {
                let (post, image) = *got;
                let texture = self.texture_of(ctx, &post, image);
                self.shown.insert(post.id);
                self.hist.push(post);
                if self.hist.len() > 400 {
                    self.hist.remove(0);
                }
                self.at = Some(self.hist.len() - 1);
                self.want = None;
                let post = self.hist[self.hist.len() - 1].clone();
                self.put(ctx, &post, texture, manual);
                self.load_ahead(ctx);
            }
            other => {
                self.ahead = other;
                self.want = Some(manual);
                self.load_ahead(ctx);
            }
        }
    }

    fn previous(&mut self, ctx: &Context) {
        if let Some(at) = self.at
            && at > 0
        {
            self.goto(ctx, at - 1, true);
        }
    }

    /// Show the history's picture `at`, loading it again if it is no
    /// longer held.
    fn goto(&mut self, ctx: &Context, at: usize, manual: bool) {
        let Some(post) = self.hist.get(at).cloned() else { return };
        if let Some(texture) = self.textures.iter().find(|(id, _)| *id == post.id).map(|t| t.1.clone()) {
            self.at = Some(at);
            self.put(ctx, &post, texture, manual);
            return;
        }
        let (n, most) = (self.show_n, Self::most(ctx));
        self.spawn(ctx, move |b| Msg::Again { n, at, image: load(b, &post, most), manual });
    }

    fn pause(&mut self) {
        self.paused = !self.paused;
        if self.paused {
            self.next_at = None;
        } else {
            self.next_at = Some(Instant::now() + Duration::from_secs_f32(self.s.interval));
            self.zoom_reset();
        }
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Built { n, start, result } => {
                    if n != self.build_n {
                        continue;
                    }
                    match (start, result) {
                        (true, Ok(sources)) if sources.is_empty() => {
                            (self.starting, self.refusal) = (false, Some("nothing to show: no picture in those places has those tags".to_string()));
                        }
                        (true, Ok(sources)) => {
                            self.starting = false;
                            self.sources = Arc::new(Mutex::new(sources));
                            (self.running, self.paused, self.began) = (true, false, Instant::now());
                            (self.hist, self.at, self.ahead, self.want) = (Vec::new(), None, Ahead::None, None);
                            self.shown.clear();
                            (self.panel_open, self.note, self.empty, self.woke) = (false, String::new(), false, Instant::now());
                            self.draw_n += 1;
                            // nothing in the app under the show keeps a key
                            ctx.memory_mut(|m| {
                                if let Some(id) = m.focused() {
                                    m.surrender_focus(id);
                                }
                            });
                            self.next(ctx, false);
                        }
                        (true, Err(e)) => (self.starting, self.refusal) = (false, Some(format!("could not start: {e}"))),
                        (false, Ok(sources)) if sources.is_empty() => self.note = "Nothing has those tags in those places: still showing the pictures chosen before.".to_string(),
                        (false, Ok(sources)) => {
                            self.sources = Arc::new(Mutex::new(sources));
                            self.shown.clear();
                            self.draw_n += 1;
                            self.ahead = Ahead::None;
                            self.note.clear();
                            self.load_ahead(ctx);
                        }
                        (false, Err(e)) => self.note = format!("could not gather the pictures: {e}"),
                    }
                }
                Msg::Ahead { n, got, round_over } => {
                    if n != self.draw_n || !self.running {
                        continue;
                    }
                    if round_over {
                        self.shown.clear();
                    }
                    match got {
                        Some((post, image)) => {
                            self.ahead = Ahead::Ready(Box::new((post, image)));
                            if let Some(manual) = self.want.take() {
                                self.next(ctx, manual);
                            }
                        }
                        None => {
                            // nothing could be drawn or loaded: said when the
                            // screen is empty, and tried again a cycle later
                            self.ahead = Ahead::None;
                            self.empty = self.current.is_none();
                            self.want = None;
                            self.next_at = (!self.paused).then(|| Instant::now() + Duration::from_secs_f32(self.s.interval));
                        }
                    }
                }
                Msg::Again { n, at, image, manual } => {
                    if n != self.show_n || !self.running {
                        continue;
                    }
                    let Some(post) = self.hist.get(at).cloned() else { continue };
                    self.at = Some(at);
                    match image {
                        Some(image) => {
                            let texture = self.texture_of(ctx, &post, image);
                            self.put(ctx, &post, texture, manual);
                        }
                        // gone from the booru since: on past it
                        None => {
                            self.hist.remove(at);
                            self.at = at.checked_sub(1);
                            self.next(ctx, manual);
                        }
                    }
                }
            }
        }
    }

    // ----------------------------------------------------- the setup page

    /// The slideshow page: what to show, how often, the timing.
    pub fn setup_ui(&mut self, ui: &mut Ui, t: &Tokens, someone: bool, collections: &[Collection]) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let before = self.s.clone();
        // a place that is gone (a deleted collection, signed out since) is not asked for
        let mut there: Vec<(String, String, Option<u64>)> = Vec::new();
        if someone {
            there.push(("feed".into(), "home".into(), None));
        }
        there.push(("all".into(), "posts".into(), None));
        if someone {
            there.push(("favs".into(), "favourites".into(), None));
        }
        let colls: Vec<(String, String, Option<u64>)> = collections.iter().map(|c| (format!("c{}", c.id), c.name.clone(), Some(c.count))).collect();
        if !collections.is_empty() || !someone {
            self.s.places.retain(|p| there.iter().chain(&colls).any(|(k, _, _)| k == p));
        }
        ui.spacing_mut().item_spacing.y = 16.0;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            kit::say(ui, "what to show", 14.0, BOLD, t.text);
            kit::say_wrapped(ui, "Tags every picture must have. Put - in front of a tag to leave its pictures out. Empty shows everything in the places ticked below.", 12.5, REGULAR, t.muted);
            let r = Field::new(&mut self.s.tags).hint("tags, and -tags to leave out").id(Id::unique("slideshow-tags")).show(ui);
            self.find.under(&ctx, &r, &mut self.s.tags, Sep::Space, true);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 22.0;
                for (key, label, _) in &there {
                    let mut on = self.s.places.contains(key);
                    if kit::checkbox(ui, &mut on, label).changed() {
                        toggle(&mut self.s.places, key, on);
                    }
                }
            });
            kit::say(ui, "collections", 12.0, BOLD, t.muted);
            if colls.is_empty() {
                kit::say(ui, "no collections yet", 12.5, REGULAR, t.muted);
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(18.0, 6.0);
                    for (key, label, count) in &colls {
                        let mut on = self.s.places.contains(key);
                        let words = format!("{label}  {}", count.unwrap_or(0));
                        if kit::checkbox(ui, &mut on, &words).changed() {
                            toggle(&mut self.s.places, key, on);
                        }
                    }
                });
            }
        });
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            kit::say(ui, "frequency", 14.0, BOLD, t.text);
            kit::say_wrapped(ui, "How often pictures with a tag come up, against the rest: high shows them more, low less, rare once in a long while. A picture goes by the first line it matches; everything else counts as medium.", 12.5, REGULAR, t.muted);
            let mut drop = None;
            let width = ui.available_width();
            for (i, f) in self.s.frequency.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let r = Field::new(&mut f.tag).hint("a tag").id(Id::unique(("slideshow-freq", i))).width((width - 330.0).max(160.0)).show(ui);
                    self.lines.under(&ctx, &r, &mut f.tag, Sep::Space, false);
                    let mut chosen = Weight::ALL.iter().position(|w| *w == f.weight).unwrap_or(0);
                    if kit::segmented(ui, &format!("slideshow-weight-{i}"), &mut chosen, &Weight::NAMES) {
                        f.weight = Weight::ALL[chosen];
                    }
                    if ui.add(Button::new("").icon(&kit::icon::TRASH_CAN).small()).on_hover_text("take this line away").clicked() {
                        drop = Some(i);
                    }
                });
            }
            if let Some(i) = drop {
                self.s.frequency.remove(i);
            }
            if ui.add(Button::new("+ add a tag").small()).clicked() {
                self.s.frequency.push(Frequency::default());
                ctx.memory_mut(|m| m.request_focus(Id::unique(("slideshow-freq", self.s.frequency.len() - 1))));
            }
        });
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 12.0);
            kit::say(ui, "timing", 14.0, BOLD, t.text);
            kit::say_wrapped(ui, "How long each picture stays, and how long the old one takes to fade out and the new one to fade in over it. Skipping with the arrow keys fades in half the time; space pauses.", 12.5, REGULAR, t.muted);
            for (label, value, range, step) in [("cycle interval", &mut self.s.interval, 2.0..=120.0, 1.0), ("fade out", &mut self.s.fade_out, 0.0..=10.0, 0.1), ("fade in", &mut self.s.fade_in, 0.0..=10.0, 0.1)] {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(118.0, 20.0), Sense::hover());
                    ui.painter().galley(pos2(r.left(), r.center().y - 8.0), text::line(&ctx, label, 12.5, SEMIBOLD, t.muted, text::NORMAL), t.muted);
                    kit::slider(ui, value, range, Some(260.0));
                    *value = (*value / step).round() * step;
                    kit::say(ui, &secs(*value), 12.5, SEMIBOLD, t.text);
                });
            }
            kit::checkbox(ui, &mut self.s.moving, "videos and animations too (videos play without sound)");
            kit::checkbox(ui, &mut self.s.fill, "fill the screen (the edges of a picture may be cut)");
        });
        if self.s != before {
            self.keep();
        }
    }

    /// The start button, where the web booru keeps it: the bottom right.
    pub fn start_button(&mut self, ctx: &Context, space: Rect, t: &Tokens) {
        let label = if self.starting { "gathering\u{2026}" } else { "start slideshow" };
        let mut press = false;
        egui::Area::new(Id::unique("slideshow-start")).order(Order::Foreground).fixed_pos(space.right_bottom() - vec2(22.0 + 170.0, 24.0 + 44.0)).show(ctx, |ui| {
            press = gradient_button(ui, t, label, None, vec2(170.0, 44.0), !self.starting).clicked();
            if let Some(why) = &self.refusal {
                let g = text::line(ctx, why, 12.5, SEMIBOLD, t.danger, text::NORMAL);
                let at = pos2(space.right() - 22.0 - g.size().x, space.bottom() - 24.0 - 44.0 - 10.0 - g.size().y);
                ctx.layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("slideshow-start-why"))).galley(at, g, t.danger);
            }
        });
        if press {
            self.start(ctx);
        }
        if self.starting {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    // --------------------------------------------------- the running show

    pub fn running_ui(&mut self, ctx: &Context, t: &Tokens, someone: bool, collections: &[Collection]) {
        self.poll(ctx);
        if !self.running {
            return;
        }
        // `ssStream`: what stream mode hides changed. The picture on the
        // screen, if now hidden, gives way to the next, the history forgets
        // the hidden ones, and the one loaded ahead is picked again. (A blur
        // shows at once: each layer asks as it is drawn.)
        let seen = crate::stream::Scope::Booru.epochs();
        if seen.0 != self.stream_seen.0 {
            self.hist.retain(|p| !crate::stream::Scope::Booru.hidden(p.id));
            self.at = self.hist.len().checked_sub(1);
            self.draw_n += 1;
            self.ahead = Ahead::None;
            if self.current.as_ref().is_some_and(|l| crate::stream::Scope::Booru.hidden(l.id)) {
                self.next(ctx, true);
            } else {
                self.load_ahead(ctx);
            }
        }
        self.stream_seen = seen;
        let now = Instant::now();
        let screen = ctx.content_rect();
        let typing = ctx.text_edit_focused();
        // The arrow keys are egui's focus keys: left alone they put the
        // focus on some button, which then takes space as a click and
        // keeps the keys from the show. Nothing but a field the panel
        // types in gets the focus while the show runs.
        if !typing {
            ctx.memory_mut(|m| {
                m.move_focus(egui::FocusDirection::None);
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        let pressed = |key: Key, repeats: bool| ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Key { key: k, pressed: true, repeat, .. } if *k == key && (repeats || !*repeat))));
        let (left, right, space, escape) = if typing { (false, false, false, false) } else { (pressed(Key::ArrowLeft, true), pressed(Key::ArrowRight, true), pressed(Key::Space, false), pressed(Key::Escape, false)) };
        for (i, on) in [left, right, space, escape].into_iter().enumerate() {
            if on {
                self.hit[i] = Some(now);
            }
        }
        if escape {
            self.stop();
            return;
        }
        if space {
            self.pause();
            self.woke = now;
        }
        if right {
            self.next(ctx, true);
        } else if left {
            self.previous(ctx);
        } else if self.next_at.is_some_and(|at| now >= at) {
            self.next(ctx, false);
        }
        if let Some(at) = self.rebuild_at
            && now >= at
        {
            self.rebuild_at = None;
            if self.s.places.is_empty() {
                self.note = "Tick at least one place: still showing the pictures chosen before.".to_string();
            } else {
                self.gather(ctx, false);
            }
        }
        // the mouse moved, or was pressed: the panel and the keys show again
        let moved = ctx.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_pressed());
        if moved {
            self.woke = now;
        }
        let stay = Duration::from_secs_f32((self.s.interval * 0.5).max(0.6));
        let panel_rect = ctx.memory(|m| m.area_rect(Id::unique("slideshow-panel")));
        let over_panel = ctx.pointer_hover_pos().zip(panel_rect).is_some_and(|(p, r)| r.contains(p));
        if over_panel || typing {
            self.woke = now;
        }
        let awake = now.duration_since(self.woke) < stay;
        let shown = ctx.animate_value_with_time(Id::unique("slideshow-ui"), if awake { 1.0 } else { 0.0 }, if awake { 0.15 } else { 1.2 });

        self.stage(ctx, screen, awake);
        let before = self.s.clone();
        self.panel(ctx, t, screen, shown, someone, collections);
        self.dock(ctx, t, screen, shown);
        if self.s != before {
            self.keep();
        }
        // the show fades in from the page under it
        let into = (now.duration_since(self.began).as_secs_f32() / 0.9).min(1.0);
        let moving = into < 1.0 || self.leaving.iter().chain(&self.current).any(|l| l.done() < 1.0) || (shown > 0.0 && shown < 1.0) || self.hit.iter().flatten().any(|h| h.elapsed() < Duration::from_millis(240));
        if moving {
            ctx.request_repaint();
        } else {
            let mut wait = Duration::from_secs(1);
            if let Some(at) = self.next_at {
                wait = wait.min(at.saturating_duration_since(now));
            }
            if awake {
                wait = wait.min((self.woke + stay).saturating_duration_since(now));
            }
            if let Some(at) = self.rebuild_at {
                wait = wait.min(at.saturating_duration_since(now));
            }
            ctx.request_repaint_after(wait.max(Duration::from_millis(16)));
        }
    }

    /// The post on the screen, and whether it plays.
    fn on_show(&self) -> Option<(Post, bool)> {
        let layer = self.current.as_ref()?;
        let post = self.hist.iter().rev().find(|p| p.id == layer.id)?.clone();
        #[cfg(feature = "video")]
        let plays = layer.player.is_some();
        #[cfg(not(feature = "video"))]
        let plays = false;
        Some((post, plays))
    }

    /// Black, the pictures on it, and the wheel and the drag while paused.
    fn stage(&mut self, ctx: &Context, screen: Rect, awake: bool) {
        let into = (self.began.elapsed().as_secs_f32() / 0.9).min(1.0);
        egui::Area::new(Id::unique("slideshow-stage")).order(Order::Middle).fixed_pos(screen.min).constrain(false).show(ctx, |ui| {
            let response = ui.allocate_rect(screen, Sense::click_and_drag());
            // a right click or Ctrl+C: the picture on show
            if let Some((post, plays)) = self.on_show()
                && let Some(take) = crate::clip::menu(&response, Id::unique("slideshow-copy"), &crate::clip::post_lines(&post, plays)).or_else(|| crate::clip::asked(ctx))
            {
                #[cfg(feature = "video")]
                let frame = self.current.as_ref().and_then(|l| l.player.as_ref()).and_then(|p| p.frame());
                #[cfg(not(feature = "video"))]
                let frame = None;
                crate::clip::post(ctx, &self.booru, &post, take, frame);
            }
            let painter = ui.painter().with_clip_rect(screen);
            painter.rect_filled(screen, 0.0, Color32::BLACK.gamma_multiply(into));
            if self.paused && response.hovered() {
                let wheel = ui.input(|i| i.smooth_scroll_delta.y);
                if wheel != 0.0
                    && let Some(p) = response.hover_pos()
                {
                    let z0 = self.zoom;
                    let z = (z0 * 1.18f32.powf(wheel / 50.0)).clamp(1.0, 12.0);
                    self.pan = (p - screen.min) - ((p - screen.min) - self.pan) * (z / z0);
                    self.zoom = z;
                }
                if response.dragged() && self.zoom > 1.0 {
                    self.pan += response.drag_delta();
                }
                let (w, h) = (screen.width(), screen.height());
                self.pan = vec2(self.pan.x.clamp(w - w * self.zoom, 0.0), self.pan.y.clamp(h - h * self.zoom, 0.0));
                ctx.set_cursor_icon(if self.zoom <= 1.0 { CursorIcon::ZoomIn } else { CursorIcon::PointingHand });
            } else if !self.paused && !awake && response.hovered() {
                ctx.set_cursor_icon(CursorIcon::None);
            }
            let (zoom, pan, fill) = (self.zoom, self.pan, self.s.fill);
            let place = |r: Rect| Rect::from_min_size(screen.min + (r.min - screen.min) * zoom + pan, r.size() * zoom);
            let draw = |texture: &TextureHandle, alpha: f32| {
                let size = texture.resolution_vec2();
                if size.x <= 0.0 || size.y <= 0.0 || alpha <= 0.0 {
                    return;
                }
                let tint = Color32::WHITE.gamma_multiply(alpha * into);
                let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                if fill {
                    let scale = (screen.width() / size.x).max(screen.height() / size.y);
                    let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(screen.width() / (size.x * scale), screen.height() / (size.y * scale)));
                    painter.image(texture.id(), place(screen), uv, tint);
                } else {
                    let scale = (screen.width() / size.x).min(screen.height() / size.y);
                    painter.image(texture.id(), place(Rect::from_center_size(screen.center(), size * scale)), full, tint);
                }
            };
            self.leaving.retain(|l| l.done() < 1.0);
            for layer in &mut self.leaving {
                let done = layer.done();
                draw(&layer.picture(ctx), 1.0 - done);
            }
            if let Some(layer) = &mut self.current {
                let done = layer.done();
                draw(&layer.picture(ctx), done);
            } else {
                let words = if self.empty { "nothing here can be shown" } else { "loading\u{2026}" };
                let g = text::line(ctx, words, 13.0, REGULAR, Color32::from_rgb(0x9a, 0xa3, 0xb5), text::NORMAL);
                painter.galley(screen.center() - g.size() / 2.0, g, Color32::WHITE);
            }
            if self.current.as_ref().is_some_and(Layer::playing) {
                ctx.request_repaint();
            }
        });
    }

    /// The panel on the left: timing, tags, places. Its heading stays
    /// where it is; the settings unfold downwards under it.
    fn panel(&mut self, ctx: &Context, t: &Tokens, screen: Rect, shown: f32, someone: bool, collections: &[Collection]) {
        let open = paint::fade(ctx, Id::unique("slideshow-panel-open"), self.panel_open, 0.28);
        let ink = Color32::WHITE;
        let mut places: Vec<(String, String)> = Vec::new();
        if someone {
            places.push(("feed".into(), "home".into()));
        }
        places.push(("all".into(), "posts".into()));
        if someone {
            places.push(("favs".into(), "favourites".into()));
        }
        places.extend(collections.iter().map(|c| (format!("c{}", c.id), c.name.clone())));
        let most = (screen.height() - 190.0).max(120.0);
        let mut rebuild = false;
        egui::Area::new(Id::unique("slideshow-panel")).order(Order::Foreground).fixed_pos(screen.min + vec2(22.0, 84.0)).interactable(shown > 0.05).show(ctx, |ui| {
            ui.multiply_opacity(shown);
            let head_h = 40.0;
            let height = head_h + (self.panel_body.min(most - head_h)) * open;
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(PANEL_W, height));
            ui.painter().add(paint::shadow_shape(rect, 12.0, Shade { y: 6.0, blur: 22.0, color: Color32::from_black_alpha(115) }));
            paint::gradient(ui.painter(), rect, 12.0, 135.0, t.grad.0, t.grad.1);
            // the heading: press to fold or unfold
            let head = Rect::from_min_size(rect.min, vec2(PANEL_W, head_h));
            let press = ui.interact(head, Id::unique("slideshow-panel-head"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            if press.clicked() {
                self.panel_open = !self.panel_open;
            }
            let lit = if press.hovered() { 1.0 } else { 0.0 };
            let ink_head = if lit > 0.0 { ink.gamma_multiply(0.82) } else { ink };
            crate::kit::icon::paint(ui.painter(), &SLIDERS, pos2(head.left() + 14.0 + 7.5, head.center().y), ink_head);
            ui.painter().galley(pos2(head.left() + 14.0 + 15.0 + 9.0, head.center().y - 8.0), text::line(ctx, "settings", 12.0, BOLD, ink_head, text::NORMAL), ink_head);
            crate::kit::icon::paint(ui.painter(), if open > 0.5 { &CHEVRON_UP } else { &CHEVRON_DOWN }, pos2(head.right() - 14.0 - 7.5, head.center().y), ink_head);
            ui.allocate_rect(rect, Sense::hover());
            if open <= 0.0 {
                return;
            }
            let body = Rect::from_min_max(pos2(rect.left(), head.bottom()), rect.max);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(body.min + vec2(14.0, 0.0), vec2(PANEL_W - 28.0, most - head_h))));
            child.set_clip_rect(body);
            let inner = egui::ScrollArea::vertical().id_salt("slideshow-panel-scroll").max_height(most - head_h).auto_shrink([false, true]).show(&mut child, |ui| {
                ui.set_width(PANEL_W - 28.0);
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                let h4 = |ui: &mut Ui, words: &str, first: bool| {
                    ui.add_space(if first { 2.0 } else { 8.0 });
                    kit::say(ui, words, 11.0, BOLD, ink.gamma_multiply(0.72));
                    ui.add_space(2.0);
                };
                h4(ui, "timing", true);
                for (label, which, step, min, max) in [("cycle interval", 0, 1.0, 2.0, 120.0), ("fade out", 1, 0.5, 0.0, 10.0), ("fade in", 2, 0.5, 0.0, 10.0)] {
                    let value = match which {
                        0 => &mut self.s.interval,
                        1 => &mut self.s.fade_out,
                        _ => &mut self.s.fade_in,
                    };
                    let mut change = 0.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (r, _) = ui.allocate_exact_size(vec2(PANEL_W - 28.0 - 26.0 * 2.0 - 44.0 - 24.0, 26.0), Sense::hover());
                        ui.painter().galley(pos2(r.left(), r.center().y - 8.0), text::line(ctx, label, 12.0, SEMIBOLD, ink, text::NORMAL), ink);
                        if step_button(ui, "\u{2212}", &format!("less {label}")).clicked() {
                            change = -step;
                        }
                        let (v, _) = ui.allocate_exact_size(vec2(44.0, 26.0), Sense::hover());
                        let g = text::line(ctx, &secs(*value), 12.0, BOLD, ink, text::NORMAL);
                        ui.painter().galley(v.center() - g.size() / 2.0, g, ink);
                        if step_button(ui, "+", &format!("more {label}")).clicked() {
                            change = step;
                        }
                    });
                    if change != 0.0 {
                        *value = ((*value + change) * 10.0).round() / 10.0;
                        *value = value.clamp(min, max);
                        // a new cycle time counts from now
                        if which == 0 && !self.paused && self.current.is_some() {
                            self.next_at = Some(Instant::now() + Duration::from_secs_f32(self.s.interval));
                        }
                    }
                }
                h4(ui, "tags", false);
                let tokens: Vec<String> = self.s.tags.split_whitespace().map(str::to_string).collect();
                if !tokens.is_empty() {
                    let mut gone = None;
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        for tag in &tokens {
                            if tag_chip(ui, t, tag).on_hover_text("take this tag away").clicked() {
                                gone = Some(tag.clone());
                            }
                        }
                    });
                    if let Some(tag) = gone {
                        self.s.tags = tokens.iter().filter(|t| **t != tag).cloned().collect::<Vec<_>>().join(" ");
                        rebuild = true;
                    }
                }
                let r = Field::new(&mut self.add).hint("add a tag, or -tag to leave out").id(Id::unique("slideshow-add")).show(ui);
                let took = self.adding.under(ctx, &r, &mut self.add, Sep::Space, true);
                let entered = !took && r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if (took || entered) && !self.add.trim().is_empty() {
                    let mut have: Vec<String> = self.s.tags.split_whitespace().map(str::to_string).collect();
                    for tag in self.add.split_whitespace() {
                        if !have.iter().any(|h| h == tag) {
                            have.push(tag.to_string());
                        }
                    }
                    self.s.tags = have.join(" ");
                    self.add.clear();
                    r.request_focus();
                    rebuild = true;
                }
                if r.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                    self.add.clear();
                    r.surrender_focus();
                }
                h4(ui, "places", false);
                for (key, label) in &places {
                    let mut on = self.s.places.contains(key);
                    if place_box(ui, &mut on, label, ink).clicked() {
                        toggle(&mut self.s.places, key, on);
                        rebuild = true;
                    }
                }
                // `#ssp-stream`: stream mode's quick switch, as the footer's pill
                h4(ui, "stream", false);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(PANEL_W - 28.0 - 46.0, 22.0), Sense::hover());
                    ui.painter().galley(pos2(r.left(), r.center().y - 8.0), text::line(ctx, "stream mode", 12.0, SEMIBOLD, ink, text::NORMAL), ink);
                    let mode = crate::stream::Scope::Booru.mode();
                    let mut on = mode.on();
                    if crate::kit::booru::switch(ui, &mut on).clicked() {
                        crate::stream::Scope::Booru.set(mode.toggled());
                    }
                });
                if !self.note.is_empty() {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(egui::RichText::new(&self.note).color(ink).size(12.0)).wrap());
                }
                ui.add_space(14.0);
            });
            let body_h = inner.content_size.y.min(most - head_h);
            if (body_h - self.panel_body).abs() > 0.5 {
                self.panel_body = body_h;
                ctx.request_repaint();
            }
        });
        if rebuild {
            // gathered again a moment after the last change
            self.rebuild_at = Some(Instant::now() + Duration::from_millis(450));
        }
    }

    /// The keys and what they do, and the stop button: bottom right.
    fn dock(&mut self, ctx: &Context, t: &Tokens, screen: Rect, shown: f32) {
        let ink = Color32::WHITE;
        let keys = [("\u{2190}", "previous", 0, 26.0), ("\u{2192}", "next", 1, 26.0), ("space", if self.paused { "resume" } else { "pause" }, 2, 74.0), ("esc", "stop", 3, 26.0)];
        let gap = 16.0;
        let words: Vec<_> = keys.iter().map(|k| text::line(ctx, k.1, 12.0, BOLD, ink, text::NORMAL)).collect();
        let caps: Vec<f32> = keys.iter().map(|k| if k.0.len() > 3 { k.3 } else { text::line(ctx, k.0, 11.0, BOLD, LIGHT, text::NORMAL).size().x.max(12.0) + 14.0 }.max(26.0)).collect();
        let guide_w: f32 = 28.0 + keys.iter().enumerate().map(|(i, _)| caps[i] + 7.0 + words[i].size().x).sum::<f32>() + gap * (keys.len() as f32 - 1.0);
        let (button_w, h) = (158.0, 42.0);
        let right = screen.right() - 22.0;
        let bottom = screen.bottom() - 24.0;
        let button = Rect::from_min_max(pos2(right - button_w, bottom - h), pos2(right, bottom));
        let guide = Rect::from_min_max(pos2(button.left() - 18.0 - guide_w, bottom - h), pos2(button.left() - 18.0, bottom));
        // the guide fades; the button with it, unless the show is paused, when it stays to say so
        egui::Area::new(Id::unique("slideshow-keys")).order(Order::Foreground).fixed_pos(guide.min).interactable(false).show(ctx, |ui| {
            ui.multiply_opacity(shown);
            let painter = ui.painter();
            painter.add(paint::shadow_shape(guide, 10.0, Shade { y: 6.0, blur: 22.0, color: Color32::from_black_alpha(115) }));
            paint::gradient(painter, guide, 10.0, 135.0, t.grad.0, t.grad.1);
            let mut x = guide.left() + 14.0;
            for (i, (cap, _, which, _)) in keys.iter().enumerate() {
                let r = Rect::from_min_size(pos2(x, guide.center().y - 13.0), vec2(caps[i], 26.0));
                let lit = self.hit[*which].is_some_and(|h| h.elapsed() < Duration::from_millis(220));
                keycap(painter, ctx, r, cap, lit, t);
                x = r.right() + 7.0;
                let g = words[i].clone();
                painter.galley(pos2(x, guide.center().y - g.size().y / 2.0), g.clone(), ink);
                x += g.size().x + gap;
            }
            ui.allocate_rect(guide, Sense::hover());
        });
        let stays = if self.paused { 1.0 } else { shown };
        let mut press = false;
        egui::Area::new(Id::unique("slideshow-stop")).order(Order::Foreground).fixed_pos(button.min).interactable(stays > 0.05).show(ctx, |ui| {
            ui.multiply_opacity(stays);
            let r = gradient_button(ui, t, if self.paused { "paused" } else { "stop slideshow" }, self.paused.then_some(&kit::icon::PAUSE), button.size(), true);
            press = r.clicked();
            if self.paused {
                kit::tooltip(ui, &r, "paused: click, or press space, to go on");
            }
        });
        if press {
            if self.paused {
                self.pause();
                self.woke = Instant::now();
            } else {
                self.stop();
            }
        }
    }
}

fn toggle(places: &mut Vec<String>, key: &str, on: bool) {
    places.retain(|p| p != key);
    if on {
        places.push(key.to_string());
    }
}

const SLIDERS: Icon = Icon { view: 24.0, size: 15.0, stroke: Some(2.0), parts: &[Part::Path("M4 7h10M18 7h2M4 17h2M10 17h10"), Part::Circle(16.0, 7.0, 2.0), Part::Circle(8.0, 17.0, 2.0)] };
const CHEVRON_DOWN: Icon = Icon { view: 24.0, size: 15.0, stroke: Some(2.0), parts: &[Part::Path("M6 9l6 6 6-6")] };
const CHEVRON_UP: Icon = Icon { view: 24.0, size: 15.0, stroke: Some(2.0), parts: &[Part::Path("M6 15l6-6 6 6")] };
const ARROW_LEFT: Icon = Icon { view: 24.0, size: 13.0, stroke: Some(2.6), parts: &[Part::Path("M19 12H5"), Part::Path("M11 6l-6 6 6 6")] };
const ARROW_RIGHT: Icon = Icon { view: 24.0, size: 13.0, stroke: Some(2.6), parts: &[Part::Path("M5 12h14"), Part::Path("M13 6l6 6-6 6")] };

/// `#ss-go`: the accent gradient, dark words, an icon before them.
pub fn gradient_button(ui: &mut Ui, t: &Tokens, label: &str, icon: Option<&Icon>, size: Vec2, enabled: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let hover = paint::fade(ui.ctx(), response.id.with("hover"), response.hovered() && enabled, 0.12);
    let painter = ui.painter();
    painter.add(paint::shadow_shape(rect, 10.0, Shade { y: 6.0, blur: 22.0, color: Color32::from_black_alpha(115) }));
    let lift = |c: Color32| paint::lerp(c, Color32::WHITE, 0.12 * hover);
    paint::gradient(painter, rect, 10.0, 135.0, lift(t.grad.0), lift(t.grad.1));
    let ink = if enabled { Color32::WHITE } else { Color32::WHITE.gamma_multiply(0.6) };
    let g = text::line(ui.ctx(), label, 13.0, BOLD, ink, text::NORMAL);
    let icon_w = if icon.is_some() { 13.0 + 7.0 } else { 0.0 };
    let left = rect.center().x - (g.size().x + icon_w) / 2.0;
    if let Some(icon) = icon {
        crate::kit::icon::paint(painter, &Icon { size: 13.0, ..*icon }, pos2(left + 6.5, rect.center().y), ink);
    }
    painter.galley(pos2(left + icon_w, rect.center().y - g.size().y / 2.0), g, ink);
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

/// `#ss-keys kbd`: a key as it looks on a keyboard, a raised cap with a
/// darker lower edge; lit in the accent as it is pressed.
fn keycap(painter: &egui::Painter, ctx: &Context, r: Rect, cap: &str, lit: bool, t: &Tokens) {
    let (top, bottom_c, edge, ink) = if lit { (t.accent, paint::lerp(t.accent, Color32::BLACK, 0.3), paint::lerp(t.accent, Color32::BLACK, 0.55), Color32::from_rgb(6, 8, 12)) } else { (Color32::from_rgb(0x3a, 0x41, 0x52), Color32::from_rgb(0x27, 0x2c, 0x39), Color32::from_rgb(0x17, 0x1a, 0x22), LIGHT) };
    painter.rect_filled(r, corner(6.0), edge);
    let face = Rect::from_min_max(r.min, pos2(r.right(), r.bottom() - 3.0));
    paint::gradient(painter, face, 6.0, 180.0, top, bottom_c);
    painter.rect_stroke(face, corner(6.0), Stroke::new(1.0, if lit { t.accent } else { Color32::from_rgb(0x51, 0x5a, 0x6e) }), StrokeKind::Inside);
    let centre = face.center();
    match cap {
        "\u{2190}" => crate::kit::icon::paint(painter, &ARROW_LEFT, centre, ink),
        "\u{2192}" => crate::kit::icon::paint(painter, &ARROW_RIGHT, centre, ink),
        _ => {
            let g = text::mono(ctx, cap, 11.0, BOLD, ink, text::MONO_NORMAL, 0.0);
            painter.galley(centre - g.size() / 2.0, g, ink);
        }
    }
}

/// `.ssp-row button.st`: a dark square with − or +.
fn step_button(ui: &mut Ui, sign: &str, hint: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
    let t = kit::tokens(ui.ctx());
    let ink = if response.hovered() { t.accent } else { LIGHT };
    ui.painter().rect_filled(rect, corner(7.0), DARK);
    let g = text::line(ui.ctx(), sign, 15.0, BOLD, ink, text::NORMAL);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, ink);
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    kit::tooltip(ui, &response, hint);
    response
}

/// `.ssp-tags button`: a dark pill with the tag and a ×; a `-tag` warm.
fn tag_chip(ui: &mut Ui, t: &Tokens, tag: &str) -> egui::Response {
    let ink = if tag.starts_with('-') { t.danger } else { LIGHT };
    let g = text::line(ui.ctx(), tag, 11.5, REGULAR, ink, text::NORMAL);
    let x = text::line(ui.ctx(), "\u{d7}", 11.5, REGULAR, ink.gamma_multiply(0.6), text::NORMAL);
    let w = (g.size().x + 6.0 + x.size().x + 16.0).min(PANEL_W - 28.0);
    let (rect, response) = ui.allocate_exact_size(vec2(w, 22.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, corner(11.0), DARK);
    if response.hovered() {
        painter.rect_stroke(rect, corner(11.0), Stroke::new(1.0, t.danger), StrokeKind::Inside);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    painter.with_clip_rect(rect.shrink(4.0)).galley(pos2(rect.left() + 8.0, rect.center().y - g.size().y / 2.0), g, ink);
    painter.galley(pos2(rect.right() - 8.0 - x.size().x, rect.center().y - x.size().y / 2.0), x, ink);
    response
}

/// `#ss-panel .chk`: on the gradient a ticked box is white, so it stands
/// apart from the dark empty ones.
fn place_box(ui: &mut Ui, on: &mut bool, label: &str, ink: Color32) -> egui::Response {
    let g = text::line(ui.ctx(), label, 12.0, SEMIBOLD, ink, text::NORMAL);
    let (rect, mut response) = ui.allocate_exact_size(vec2(PANEL_W - 28.0, 18.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let boxed = Rect::from_min_size(rect.min, vec2(16.0, 16.0)).translate(vec2(0.0, 1.0));
    let painter = ui.painter();
    if *on {
        painter.rect_filled(boxed, corner(4.0), Color32::WHITE);
        let p = |x: f32, y: f32| boxed.min + vec2(x, y) * 16.0;
        painter.add(Shape::line(vec![p(0.24, 0.52), p(0.43, 0.7), p(0.78, 0.3)], Stroke::new(2.0, Color32::from_rgb(6, 8, 12))));
    } else {
        painter.rect_filled(boxed, corner(4.0), DARK);
        if response.hovered() {
            painter.rect_stroke(boxed, corner(4.0), Stroke::new(1.0, Color32::WHITE), StrokeKind::Inside);
        }
    }
    painter.with_clip_rect(rect).galley(pos2(boxed.right() + 8.0, rect.center().y - g.size().y / 2.0), g, ink);
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_read_with_gaps_filled() {
        let s: Settings = toml::from_str("interval = 12.0\n[[frequency]]\ntag = \"sky\"\nweight = \"rare\"\n").expect("settings");
        assert_eq!(s.interval, 12.0);
        assert_eq!(s.places, vec!["all".to_string()]);
        assert_eq!(s.frequency[0].weight, Weight::Rare);
        assert_eq!(place_of("c12"), Some(Place::Collection(12)));
        assert_eq!(place_of("favs"), Some(Place::Favourites));
        assert_eq!(secs(1.5), "1.5 s");
        assert_eq!(secs(8.0), "8 s");
    }
}
