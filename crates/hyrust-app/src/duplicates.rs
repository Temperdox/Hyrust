//! The management view's duplicates page (`DuplicatesPage.tsx`): the
//! duplicate filter. One potential pair at a time, side by side, with
//! the facts that tell copies apart and one key for each decision; at
//! the side, the counts, the search for more pairs, and settling pairs
//! in bulk by the same weights that colour the verdict. Where two
//! pictures differ can be marked in red, the two files' tags compared,
//! and a video played in place, without sound.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc;

use eframe::egui::{self, Align, Color32, Context, Id, Key, Layout, Rect, ScrollArea, Sense, Stroke, StrokeKind, TextureHandle, Ui, UiBuilder, Vec2, pos2, vec2};
use hyrust_api_types::{BatchPolicy, BatchResult, DuplicateDecision, DuplicateDecisionBody, DuplicatePairsResponse, DuplicateSearchResponse, DuplicateStats, FileDetail, FileSummary, MergeTags, PotentialPairInfo, VerdictWeights};
use hyrust_client::Client;
use serde::{Deserialize, Serialize};

use crate::keys::{note, wrapped};
use crate::kit::paint::lerp;
use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::{STATE_GOOD, Tokens};
use crate::kit::{self, Button, Field};
use crate::search::{commas, decode, size_words};
use crate::viewer::decode_full;
use crate::stats::{Date, date};

const DISTANCES: [u32; 5] = [0, 2, 4, 6, 8];
const DISTANCE_NAMES: [&str; 5] = ["0", "2", "4", "6", "8"];
const DISTANCE_WORDS: [&str; 5] = ["0 (exact)", "2", "4", "6", "8"];
/// How sure a verdict has to be for a bulk run, and what each is called.
const CONFIDENCE: [(f64, &str); 4] = [(0.01, "any lead"), (0.25, "probable"), (0.5, "clear"), (0.75, "overwhelming")];
const MERGE: [(MergeTags, &str); 3] = [(MergeTags::All, "all tags"), (MergeTags::NonAi, "all but AI tags"), (MergeTags::None, "no tags")];
const MAX_ZOOM: f32 = 24.0;
/// `RED` of `imageDiff.ts`: what a place that differs is marked with.
const RED: [u8; 4] = [255, 45, 70, 150];

/// What the page keeps from one run of the app to the next, as the web
/// page keeps it in the browser: the bulk policy, whether a decision
/// merges, and whether differences are marked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub min_confidence: f64,
    pub min_distance: u32,
    pub max_distance: u32,
    pub merge_tags: MergeTags,
    pub merge_urls: bool,
    pub delete_other: bool,
    pub limit: usize,
    pub merge: bool,
    pub diff: bool,
    pub weights: VerdictWeights,
}

impl Default for Kept {
    fn default() -> Self {
        Self { min_confidence: 0.5, min_distance: 0, max_distance: 0, merge_tags: MergeTags::All, merge_urls: true, delete_other: true, limit: 500, merge: true, diff: false, weights: VerdictWeights::default() }
    }
}

/// A picture made small for comparing: its RGBA, across and down.
type Small = (Vec<u8>, usize, usize);

fn small_copy(image: &egui::ColorImage) -> Option<Small> {
    let [w, h] = image.resolution();
    let [sw, sh] = crate::diff::shape(w as u32, h as u32);
    let whole = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(w as u32, h as u32, image.as_raw())?;
    Some((image::imageops::resize(&whole, sw, sh, image::imageops::FilterType::Triangle).into_raw(), sw as usize, sh as usize))
}

/// Where a pair's pictures differ, as a picture to lay over each.
struct Marks {
    pair: (u32, u32),
    a: TextureHandle,
    b: TextureHandle,
    share: f32,
}

/// A file's tags, each with the service that holds it and whether an AI gave it.
type Tags = BTreeMap<String, (String, bool)>;

/// A video of the pair as it plays.
#[cfg_attr(not(feature = "video"), allow(dead_code))]
struct Playing {
    texture: Option<TextureHandle>,
    at: f64,
    long: f64,
    paused: bool,
    error: Option<String>,
}

/// What a stage is given to show.
struct Stage<'a> {
    file: &'a FileSummary,
    picture: Option<&'a Picture>,
    mask: Option<&'a TextureHandle>,
    note: &'a str,
    diff: bool,
    playing: Option<Playing>,
    /// Stream mode blurs this file: `veil` is shown for it, and it does not play.
    blurred: bool,
    veil: Option<&'a TextureHandle>,
}

/// What was pressed on a stage.
#[derive(Default)]
struct Pressed {
    diff: bool,
    play: bool,
    seek: Option<f64>,
    /// The pointer is on it, and the way of copying it that was chosen.
    over: bool,
    copy: Option<crate::clip::Take>,
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// What tells copies apart: its name, what winning it means, and the
/// share a side must lead by to win it (so a copy a few bytes larger or
/// a pixel wider is a tie). Mirrors the daemon's scoring.
const FACTORS: [(&str, &str, f64); 6] = [
    ("resolution", "at least 1% more pixels", 0.01),
    ("tags by hand", "more tags someone typed", 0.0),
    ("downloader tags", "more tags a downloader parsed", 0.0),
    ("file size", "at least 5% more bytes", 0.05),
    ("AI tags", "more tags an AI applied", 0.0),
    ("older import", "imported first", 0.0),
];

fn weight(w: &mut VerdictWeights, factor: usize) -> &mut u32 {
    match factor {
        0 => &mut w.resolution,
        1 => &mut w.manual_tags,
        2 => &mut w.organic_tags,
        3 => &mut w.size,
        4 => &mut w.ai_tags,
        _ => &mut w.older,
    }
}

fn pixels(f: &FileSummary) -> u64 {
    u64::from(f.width.unwrap_or(0)) * u64::from(f.height.unwrap_or(0))
}

/// A side's standing on a factor: more wins.
fn value(p: &PotentialPairInfo, left: bool, factor: usize) -> f64 {
    let (file, origins) = if left { (&p.a, &p.a_origins) } else { (&p.b, &p.b_origins) };
    match factor {
        0 => pixels(file) as f64,
        1 => origins.manual as f64,
        2 => origins.organic as f64,
        3 => file.size as f64,
        4 => origins.ai as f64,
        _ => -(file.import_time_ms as f64),
    }
}

/// Which side the weights favour (none: even), how surely (the lead as
/// a share of the weights in play), and the factors the favoured side won.
fn verdict(p: &PotentialPairInfo, weights: &VerdictWeights) -> (Option<bool>, f64, Vec<String>) {
    let mut weights = *weights;
    let (mut a, mut b, mut total) = (0u32, 0u32, 0u32);
    let (mut for_a, mut for_b) = (Vec::new(), Vec::new());
    for (i, (label, _, margin)) in FACTORS.iter().enumerate() {
        let w = *weight(&mut weights, i);
        if w == 0 {
            continue;
        }
        total += w;
        let (va, vb) = (value(p, true, i), value(p, false, i));
        let beats = |x: f64, y: f64| x > y * (1.0 + margin);
        let reason = |x: f64, y: f64| if *margin > 0.0 && y > 0.0 { format!("{label} +{}%", (((x - y) / y) * 100.0).round().min(999.0)) } else { label.to_string() };
        if beats(va, vb) {
            a += w;
            for_a.push(reason(va, vb));
        } else if beats(vb, va) {
            b += w;
            for_b.push(reason(vb, va));
        }
    }
    if a == b || total == 0 {
        return (None, 0.0, Vec::new());
    }
    (Some(a > b), f64::from(a.abs_diff(b)) / f64::from(total), if a > b { for_a } else { for_b })
}

/// How the pair is looked at: `scale` times the fitted size, moved from
/// the middle of its frame. Both pictures use the same one, so the same
/// spot of each is always side by side.
#[derive(Clone, Copy, PartialEq)]
struct View {
    scale: f32,
    offset: Vec2,
}

const FITTED: View = View { scale: 1.0, offset: Vec2::ZERO };

impl View {
    /// Keeps the picture's frame over the stage: no dragging it off to nothing.
    fn clamped(self, stage: Vec2) -> Self {
        let most = stage * (self.scale - 1.0) / 2.0;
        Self { scale: self.scale, offset: vec2(self.offset.x.clamp(-most.x, most.x), self.offset.y.clamp(-most.y, most.y)) }
    }

    /// Zoomed by `step` around `at` (measured from the stage's middle).
    fn zoomed(self, step: f32, at: Vec2, stage: Vec2) -> Self {
        let scale = (self.scale * step).clamp(1.0, MAX_ZOOM);
        let k = scale / self.scale;
        Self { scale, offset: at - (at - self.offset) * k }.clamped(stage)
    }
}

enum Picture {
    Loading,
    Ready(TextureHandle),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    LeftBetter,
    RightBetter,
    Same,
    Alternates,
    Unrelated,
    Skip,
}

enum Msg {
    Stats(Result<DuplicateStats, String>),
    Pairs(Result<DuplicatePairsResponse, String>),
    Decided(Result<(), String>),
    Searched(Result<DuplicateSearchResponse, String>),
    Batch(Result<BatchResult, String>),
    Picture(u32, Result<(egui::ColorImage, Option<Small>, egui::ColorImage), String>),
    Detail(u32, Result<Box<FileDetail>, String>),
}

pub struct DuplicatesPage {
    client: Client,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    stats: Option<DuplicateStats>,
    pairs: Option<DuplicatePairsResponse>,
    /// Pairs passed over for now: still undecided in the library.
    skipped: HashSet<(u32, u32)>,
    distance: usize,
    error: Option<String>,
    notice: Option<String>,
    searching: bool,
    deciding: bool,
    /// Whether a "better" decision carries the other copy's tags and urls over.
    merge: bool,
    policy: BatchPolicy,
    weights: [String; 6],
    limit: String,
    open: bool,
    preview: Option<BatchResult>,
    confirm: bool,
    /// A bulk run under way: whether it is a dry one.
    batch: Option<bool>,
    batch_error: Option<String>,
    view: View,
    viewed: (u32, u32),
    pictures: HashMap<u32, Picture>,
    /// The same pictures as stream mode shows them.
    veils: HashMap<u32, TextureHandle>,
    /// Whether the differences are marked, the small copies they are
    /// found on, and the marks of the pair in view.
    diff: bool,
    smalls: HashMap<u32, Small>,
    marks: Option<Marks>,
    /// Whether the tags are compared, and the files' details as they come.
    compare: bool,
    details: HashMap<u32, Option<Result<Box<FileDetail>, String>>>,
    #[cfg(feature = "video")]
    players: HashMap<u32, Box<crate::video::Player>>,
}

impl DuplicatesPage {
    pub fn new(client: Client, ctx: &Context, kept: &Kept) -> Self {
        let (tx, rx) = mpsc::channel();
        let policy = BatchPolicy { weights: kept.weights, min_confidence: kept.min_confidence, min_distance: kept.min_distance, max_distance: kept.max_distance.max(kept.min_distance), merge_tags: kept.merge_tags, merge_urls: kept.merge_urls, delete_other: kept.delete_other, limit: kept.limit.clamp(1, 100_000), dry_run: false };
        let mut w = policy.weights;
        let weights = std::array::from_fn(|i| weight(&mut w, i).to_string());
        let page = Self {
            client,
            tx,
            rx,
            stats: None,
            pairs: None,
            skipped: HashSet::new(),
            distance: 2,
            error: None,
            notice: None,
            searching: false,
            deciding: false,
            merge: kept.merge,
            limit: policy.limit.to_string(),
            policy,
            weights,
            open: true,
            preview: None,
            confirm: false,
            batch: None,
            batch_error: None,
            view: FITTED,
            viewed: (0, 0),
            pictures: HashMap::new(),
            veils: HashMap::new(),
            diff: kept.diff,
            smalls: HashMap::new(),
            marks: None,
            compare: false,
            details: HashMap::new(),
            #[cfg(feature = "video")]
            players: HashMap::new(),
        };
        page.reload(ctx);
        page
    }

    /// How the page is set, to be kept for the next run.
    pub fn kept(&self) -> Kept {
        let p = &self.policy;
        Kept { min_confidence: p.min_confidence, min_distance: p.min_distance, max_distance: p.max_distance, merge_tags: p.merge_tags, merge_urls: p.merge_urls, delete_other: p.delete_other, limit: p.limit, merge: self.merge, diff: self.diff, weights: p.weights }
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&client));
            ctx.request_repaint();
        });
    }

    fn reload(&self, ctx: &Context) {
        self.run(ctx, |c| Msg::Stats(c.duplicate_stats().map_err(|e| e.to_string())));
        self.run(ctx, |c| Msg::Pairs(c.duplicate_pairs(0, 20).map_err(|e| e.to_string())));
    }

    /// The pairs still to look at: the fetched ones less those skipped.
    fn list(&self) -> Vec<&PotentialPairInfo> {
        self.pairs.iter().flat_map(|p| &p.pairs).filter(|p| !self.skipped.contains(&(p.a.id, p.b.id)) && !crate::stream::Scope::Files.hidden(p.a.id) && !crate::stream::Scope::Files.hidden(p.b.id)).collect()
    }

    fn waiting(&self) -> u64 {
        self.stats.as_ref().map_or(0, |s| s.pending_pairs).saturating_sub(self.skipped.len() as u64)
    }

    pub fn status(&self) -> String {
        if let Some(n) = &self.notice {
            return n.clone();
        }
        // a skipped pair is still undecided in the library, so the library's
        // count keeps it; here it is taken off and named
        let skipped = if self.skipped.is_empty() { String::new() } else { format!(", {} skipped for now", commas(self.skipped.len() as u64)) };
        format!("duplicates: {} pairs waiting{skipped}", commas(self.waiting()))
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Stats(Ok(s)) => self.stats = Some(s),
                Msg::Pairs(Ok(p)) => {
                    // a skipped pair that a decision settled along the way is no longer one
                    if p.total as usize <= p.pairs.len() {
                        self.skipped.retain(|s| p.pairs.iter().any(|x| (x.a.id, x.b.id) == *s));
                    }
                    self.pairs = Some(p);
                }
                Msg::Stats(Err(e)) | Msg::Pairs(Err(e)) => self.error = Some(e),
                Msg::Decided(done) => {
                    self.deciding = false;
                    match done {
                        Ok(()) => (self.error, self.notice) = (None, None),
                        Err(e) => self.error = Some(e),
                    }
                    self.reload(ctx);
                }
                Msg::Searched(found) => {
                    self.searching = false;
                    match found {
                        Ok(r) => (self.error, self.notice) = (None, Some(format!("duplicate search: {} candidates, {} new pairs, {} ms", commas(r.candidates), commas(r.added), r.elapsed_us / 1000))),
                        Err(e) => self.error = Some(e),
                    }
                    self.reload(ctx);
                }
                Msg::Batch(result) => {
                    self.batch = None;
                    match result {
                        Ok(r) if r.dry_run => (self.preview, self.batch_error) = (Some(r), None),
                        Ok(r) => {
                            (self.preview, self.confirm, self.batch_error) = (None, false, None);
                            let text = format!("settled {} of {} pairs; {} unsure, {} even, {} outside the range", commas(r.decided), commas(r.considered), commas(r.skipped_unsure), commas(r.skipped_even), commas(r.skipped_far));
                            self.notice = Some(format!("duplicates: {text}"));
                            // a notice for every open app, as the web's `client.notify`
                            let client = self.client.clone();
                            std::thread::spawn(move || {
                                let body = hyrust_api_types::NoticeBody { kind: hyrust_api_types::NoticeKind::Success, title: "duplicates <good>settled in bulk</good>".to_string(), body: Some(text), ttl_ms: Some(15_000), id: None };
                                let _ = client.notify(&body);
                            });
                            self.reload(ctx);
                        }
                        Err(e) => (self.confirm, self.batch_error) = (false, Some(e)),
                    }
                }
                Msg::Picture(id, result) => {
                    // one that was left behind while it loaded is dropped
                    if let Some(slot) = self.pictures.get_mut(&id) {
                        *slot = match result {
                            Ok((image, small, veil)) => {
                                self.veils.insert(id, ctx.load_texture(format!("dupe-veil-{id}"), veil, egui::TextureOptions::LINEAR));
                                if let Some(small) = small {
                                    self.smalls.insert(id, small);
                                }
                                Picture::Ready(ctx.load_texture(format!("dupe-{id}"), image, egui::TextureOptions::LINEAR))
                            }
                            Err(e) => Picture::Failed(e),
                        };
                    }
                }
                Msg::Detail(id, result) => {
                    if let Some(slot) = self.details.get_mut(&id) {
                        *slot = Some(result);
                    }
                }
            }
        }
    }

    /// Have the pictures of this pair, and only them.
    fn want(&mut self, ctx: &Context, pair: &PotentialPairInfo) {
        let ours = |id: &u32| *id == pair.a.id || *id == pair.b.id;
        self.pictures.retain(|id, _| ours(id));
        self.veils.retain(|id, _| ours(id));
        self.smalls.retain(|id, _| ours(id));
        self.details.retain(|id, _| ours(id));
        #[cfg(feature = "video")]
        self.players.retain(|id, _| ours(id));
        if self.compare {
            for id in [pair.a.id, pair.b.id] {
                if let std::collections::hash_map::Entry::Vacant(slot) = self.details.entry(id) {
                    slot.insert(None);
                    self.run(ctx, move |c| Msg::Detail(id, c.detail(id).map(Box::new).map_err(|e| e.to_string())));
                }
            }
        }
        let most = ctx.input(|i| i.max_texture_side) as u32;
        for file in [&pair.a, &pair.b] {
            if self.pictures.contains_key(&file.id) {
                continue;
            }
            self.pictures.insert(file.id, Picture::Loading);
            let (id, image) = (file.id, file.mime.starts_with("image/"));
            self.run(ctx, move |c| {
                let picture = if image {
                    let mut bytes = Vec::new();
                    c.content(id, &mut bytes).map_err(|e| e.to_string()).and_then(|_| decode_full(&bytes, most)).and_then(|frames| frames.into_iter().next().map(|f| f.0).ok_or_else(|| "no picture in the file".to_string())).map(|image| {
                        let (small, veil) = (small_copy(&image), crate::stream::Scope::Files.veil(&image));
                        (image, small, veil)
                    })
                } else {
                    // a video shows its thumbnail until it is played
                    c.thumbnail(id).map_err(|e| e.to_string()).and_then(|bytes| decode(&bytes).ok_or_else(|| "the thumbnail could not be read".to_string())).map(|image| {
                        let veil = crate::stream::Scope::Files.veil(&image);
                        (image, None, veil)
                    })
                };
                Msg::Picture(id, picture)
            });
        }
    }

    /// Find where the pair's pictures differ, once both small copies are here.
    fn mark(&mut self, ctx: &Context) {
        let ids = self.viewed;
        if !self.diff || self.marks.as_ref().is_some_and(|m| m.pair == ids) {
            return;
        }
        self.marks = None;
        let (Some(a), Some(b)) = (self.smalls.get(&ids.0), self.smalls.get(&ids.1)) else { return };
        let (w, h) = (a.1, a.2);
        // the other picture in the first one's shape, so that place answers place
        let other = if (b.1, b.2) == (w, h) {
            b.0.clone()
        } else {
            let Some(whole) = image::RgbaImage::from_raw(b.1 as u32, b.2 as u32, b.0.clone()) else { return };
            image::imageops::resize(&whole, w as u32, h as u32, image::imageops::FilterType::Triangle).into_raw()
        };
        let (ma, mb, share) = crate::diff::differences(&a.0, &other, w, h);
        let texture = |name: &str, mark: &[bool]| {
            let mut rgba = vec![0u8; w * h * 4];
            for (i, _) in mark.iter().enumerate().filter(|(_, m)| **m) {
                rgba[i * 4..i * 4 + 4].copy_from_slice(&RED);
            }
            ctx.load_texture(name, egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba), egui::TextureOptions::LINEAR)
        };
        self.marks = Some(Marks { pair: ids, a: texture("dupes-diff-a", &ma), b: texture("dupes-diff-b", &mb), share });
    }

    /// `diffNote`: what the differences' button says.
    fn diff_note(&self, pair: &PotentialPairInfo) -> String {
        let both = pair.a.mime.starts_with("image/") && pair.b.mime.starts_with("image/");
        if !self.diff {
            return "show differences".to_string();
        }
        if !both {
            return "differences: pictures only".to_string();
        }
        match &self.marks {
            Some(m) if m.pair == (pair.a.id, pair.b.id) => {
                if m.share < 0.0005 {
                    "no visible difference".to_string()
                } else {
                    format!("{:.*}% differs \u{b7} red is on the picture with more there", if m.share < 0.1 { 1 } else { 0 }, m.share * 100.0)
                }
            }
            _ if [pair.a.id, pair.b.id].iter().any(|id| matches!(self.pictures.get(id), Some(Picture::Failed(_)))) => "differences: a picture could not be read".to_string(),
            _ => "looking for differences\u{2026}".to_string(),
        }
    }

    /// A video of the pair as it is now, if it has been started.
    fn playing(&mut self, ctx: &Context, id: u32) -> Option<Playing> {
        #[cfg(feature = "video")]
        {
            let p = self.players.get_mut(&id)?;
            let (at, long) = p.times();
            Some(Playing { texture: p.texture(ctx).cloned(), at, long, paused: p.paused(), error: p.error() })
        }
        #[cfg(not(feature = "video"))]
        {
            let _ = (ctx, id);
            None
        }
    }

    /// A press on a video: the first starts it, without sound; the next
    /// ones pause it and go on, or move along it.
    fn pressed_video(&mut self, ctx: &Context, file: &FileSummary, stage: Rect, pressed: &Pressed) {
        #[cfg(feature = "video")]
        {
            if let Some(to) = pressed.seek
                && let Some(p) = self.players.get(&file.id)
            {
                p.seek(to);
            }
            if !pressed.play {
                return;
            }
            match self.players.get(&file.id) {
                Some(p) => p.set_paused(!p.paused()),
                None => {
                    let k = ctx.pixels_per_point();
                    let name = format!("{}.{}", file.sha256, file.extension.trim_start_matches('.'));
                    let player = crate::video::Player::open(self.client.clone(), file.id, file.size, name, None, [(stage.width() * k) as u32, (stage.height() * k) as u32], ctx).silent();
                    self.players.insert(file.id, Box::new(player));
                }
            }
        }
        #[cfg(not(feature = "video"))]
        {
            let _ = (ctx, file, stage, pressed.play, pressed.seek);
        }
    }

    /// `TagCompare`: the tags only the left has, those both have, and
    /// those only the right has.
    fn compare_ui(&mut self, ui: &mut Ui, rect: Rect, pair: &PotentialPairInfo, t: &Tokens) {
        ui.painter().rect_filled(rect, 12.0, t.card_soft);
        ui.painter().rect_stroke(rect, 12.0, Stroke::new(1.0, t.line), StrokeKind::Inside);
        let flat = |id: u32| match self.details.get(&id) {
            Some(Some(Ok(d))) => {
                let mut out = Tags::new();
                for service in &d.tags {
                    for tag in &service.tags {
                        out.entry(tag.clone()).or_insert_with(|| (service.service_name.clone(), service.ai.contains(tag)));
                    }
                }
                Some(out)
            }
            _ => None,
        };
        let (a, b) = (flat(pair.a.id), flat(pair.b.id));
        let failed = [pair.a.id, pair.b.id].iter().find_map(|id| match self.details.get(id) {
            Some(Some(Err(e))) => Some(e.clone()),
            _ => None,
        });
        let mut close = false;
        ui.scope_builder(UiBuilder::new().max_rect(rect.shrink2(vec2(12.0, 10.0))), |ui| {
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                kit::say(ui, "tags", 13.0, BOLD, t.text);
                let count = |m: &Option<Tags>, side: &str| m.as_ref().map_or("\u{2026}".to_string(), |m| format!("{} {side}", m.len()));
                let shared = match (&a, &b) {
                    (Some(a), Some(b)) => a.keys().filter(|k| b.contains_key(*k)).count(),
                    _ => 0,
                };
                kit::say(ui, &format!("{} \u{b7} {shared} shared \u{b7} {}", count(&a, "left"), count(&b, "right")), 13.0, REGULAR, t.muted);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| close = ui.add(Button::new("close").small()).clicked());
            });
            if let Some(e) = &failed {
                wrapped(ui, e, 12.5, t.danger);
                return;
            }
            let (Some(a), Some(b)) = (&a, &b) else {
                kit::say(ui, "loading\u{2026}", 12.5, REGULAR, t.muted);
                return;
            };
            ScrollArea::vertical().id_salt("dupes-compare").auto_shrink(false).show(ui, |ui| {
                ui.columns(3, |columns| {
                    let lists: [(&str, Vec<&String>, &Tags); 3] = [("only left", a.keys().filter(|k| !b.contains_key(*k)).collect(), a), ("both", a.keys().filter(|k| b.contains_key(*k)).collect(), a), ("only right", b.keys().filter(|k| !a.contains_key(*k)).collect(), b)];
                    for (column, (title, tags, from)) in columns.iter_mut().zip(lists) {
                        // `.compare-col`
                        egui::Frame::new().fill(t.card).corner_radius(10.0).inner_margin(8.0).show(column, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 6.0;
                            ui.horizontal(|ui| {
                                kit::say(ui, title, 12.5, BOLD, t.text);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| kit::say(ui, &tags.len().to_string(), 12.5, REGULAR, t.muted));
                            });
                            if tags.is_empty() {
                                kit::say(ui, "none", 12.0, REGULAR, t.muted);
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                                for tag in tags {
                                    let response = kit::tag_chip(ui, tag);
                                    if let Some((service, ai)) = from.get(tag) {
                                        kit::tooltip(ui, &response, service);
                                        if *ai {
                                            kit::say(ui, "AI", 10.5, BOLD, t.accent);
                                        }
                                    }
                                }
                            });
                        });
                    }
                });
            });
        });
        if close {
            self.compare = false;
        }
    }

    fn act(&mut self, ctx: &Context, pair: &PotentialPairInfo, what: Act) {
        let (a, b) = (pair.a.id, pair.b.id);
        let (decision, king, delete_other) = match what {
            Act::Skip => {
                self.skipped.insert((a, b));
                return;
            }
            Act::LeftBetter => (DuplicateDecision::Same, Some(a), true),
            Act::RightBetter => (DuplicateDecision::Same, Some(b), true),
            Act::Same => (DuplicateDecision::Same, Some(a), false),
            Act::Alternates => (DuplicateDecision::Alternates, None, false),
            Act::Unrelated => (DuplicateDecision::FalsePositive, None, false),
        };
        if self.deciding {
            return;
        }
        let body = DuplicateDecisionBody { a, b, decision, king, merge_content: self.merge, merge_tags: Some(if self.merge { self.policy.merge_tags } else { MergeTags::None }), merge_urls: Some(self.merge && self.policy.merge_urls), delete_other };
        self.deciding = true;
        self.run(ctx, move |c| Msg::Decided(c.decide_duplicate(&body).map_err(|e| e.to_string())));
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let t = kit::tokens(&ctx);
        // `.dupes-page`: padding 6px 24px 8px; the side 420 wide, 16 between
        let inner = Rect::from_min_max(space.min + vec2(24.0, 6.0), space.max - vec2(24.0, 8.0));
        let wide = inner.width() >= 1000.0;
        let side = Rect::from_min_max(inner.min, pos2(inner.left() + if wide { 420.0 } else { (inner.width() * 0.4).max(280.0) }, inner.bottom()));
        ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
            kit::scroll::page(ui, "dupes-side", |ui| {
                ui.add_space(12.0);
                ui.spacing_mut().item_spacing.y = 12.0;
                self.side(ui, &t);
                ui.add_space(24.0);
            });
        });
        let main = Rect::from_min_max(pos2(side.right() + 16.0, inner.top() + 12.0), inner.max);
        // `.dupes-main`: a card holding the pair, the facts and the decisions
        ui.painter().rect_filled(main, 16.0, t.card);
        ui.painter().rect_stroke(main, 16.0, Stroke::new(1.0, t.line), StrokeKind::Inside);
        let main = main.shrink(14.0);
        let pair = self.list().first().map(|p| (*p).clone());
        let Some(pair) = pair else {
            let words = if self.pairs.is_none() && self.error.is_none() { "loading\u{2026}" } else { "nothing waiting. run a search to find pairs." };
            let g = text::line(&ctx, words, 13.0, REGULAR, t.muted, 1.3);
            ui.painter().galley(main.center() - g.size() / 2.0, g, t.muted);
            self.pictures.clear();
            self.veils.clear();
            self.smalls.clear();
            self.details.clear();
            self.marks = None;
            #[cfg(feature = "video")]
            self.players.clear();
            return;
        };
        if self.viewed != (pair.a.id, pair.b.id) {
            // a new pair starts fitted
            (self.viewed, self.view) = ((pair.a.id, pair.b.id), FITTED);
        }
        self.want(&ctx, &pair);
        self.mark(&ctx);
        let note = self.diff_note(&pair);
        let actions = Rect::from_min_max(pos2(main.left(), main.bottom() - 92.0), main.max);
        // `.tag-compare`: under the pair, at most 40% of the height
        let panel = self.compare.then(|| Rect::from_min_max(pos2(main.left(), actions.top() - 10.0 - (main.height() * 0.4).min(320.0)), pos2(main.right(), actions.top() - 10.0)));
        let above = panel.map_or(actions.top(), |p| p.top());
        let facts_top = above - 10.0 - 50.0;
        let half = (main.width() - 14.0) / 2.0;
        let mut compare = false;
        // no marks over a pair stream mode blurs: they would trace what it hides
        let veiled = crate::stream::Scope::Files.blurred(pair.a.id) || crate::stream::Scope::Files.blurred(pair.b.id);
        for (left, file, other, tags, other_tags, origins) in [(true, &pair.a, &pair.b, pair.a_tags, pair.b_tags, &pair.a_origins), (false, &pair.b, &pair.a, pair.b_tags, pair.a_tags, &pair.b_origins)] {
            let x = if left { main.left() } else { main.left() + half + 14.0 };
            let stage = Rect::from_min_max(pos2(x, main.top()), pos2(x + half, facts_top - 8.0));
            let blurred = crate::stream::Scope::Files.blurred(file.id);
            let playing = if blurred { None } else { self.playing(&ctx, file.id) };
            let mask = self.marks.as_ref().filter(|m| self.diff && !veiled && m.pair == self.viewed).map(|m| if left { &m.a } else { &m.b });
            let (view, pressed) = stage_ui(ui, stage, Stage { file, picture: self.pictures.get(&file.id), mask, note: &note, diff: self.diff, playing, blurred, veil: self.veils.get(&file.id) }, self.view, &t);
            self.view = view;
            self.diff ^= pressed.diff;
            self.pressed_video(&ctx, file, stage, &pressed);
            // right click, or Ctrl+C with the pointer on it
            if let Some(take) = pressed.copy.or_else(|| crate::clip::asked(&ctx).filter(|_| pressed.over && !self.confirm)) {
                #[cfg(feature = "video")]
                let frame = self.players.get(&file.id).and_then(|p| p.frame()).map(crate::clip::Frame::Pixels);
                #[cfg(not(feature = "video"))]
                let frame = None;
                crate::clip::file(&ctx, &self.client, file, take, frame);
            }
            let facts = Rect::from_min_max(pos2(x, facts_top), pos2(x + half, above - 10.0));
            // `.dupes-facts`: a press on them compares the two files' tags
            let press = ui.interact(facts, Id::unique(("dupes-facts", file.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            kit::tooltip(ui, &press, "compare the tags of both files");
            compare |= press.clicked();
            ui.scope_builder(UiBuilder::new().max_rect(facts), |ui| {
                ui.set_clip_rect(facts.intersect(ui.clip_rect()));
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                ui.horizontal(|ui| {
                    kit::say(ui, if left { "left" } else { "right" }, 12.5, BOLD, t.text);
                    kit::say(ui, &format!("file {}", file.id), 12.5, REGULAR, t.muted);
                    if file.inbox {
                        fact(ui, "inbox", 0, &t);
                    }
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let better = |mine: u64, theirs: u64| mine.cmp(&theirs) as i8;
                    fact(ui, &format!("{}\u{d7}{}", file.width.unwrap_or(0), file.height.unwrap_or(0)), better(pixels(file), pixels(other)), &t);
                    fact(ui, &size_words(file.size), better(file.size, other.size), &t);
                    fact(ui, &file.mime_name, 0, &t);
                    let ai = if origins.ai > 0 { format!(" \u{b7} {} AI", origins.ai) } else { String::new() };
                    let response = fact(ui, &format!("{tags} tags{ai}"), better(tags, other_tags), &t);
                    kit::tooltip(ui, &response, &format!("{} by hand \u{b7} {} from the downloader \u{b7} {} by AI", origins.manual, origins.organic, origins.ai));
                    kit::say(ui, &format!("imported {}", date(file.import_time_ms, Date::Long)), 12.5, REGULAR, t.muted);
                });
            });
        }
        if compare {
            self.compare = !self.compare;
        }
        if let Some(panel) = panel {
            self.compare_ui(ui, panel, &pair, &t);
        }
        let pressed = self.actions(ui, actions, &pair, &t);
        if !ctx.egui_wants_keyboard_input() && !self.confirm && ctx.input(|i| i.key_pressed(Key::D)) {
            self.diff = !self.diff;
        }
        // one key per decision, when nothing is being typed
        let keyed = if ctx.egui_wants_keyboard_input() || self.confirm {
            None
        } else {
            ctx.input(|i| {
                [(Key::Num1, Act::LeftBetter), (Key::Num2, Act::RightBetter), (Key::Num3, Act::Same), (Key::Num4, Act::Alternates), (Key::Num5, Act::Unrelated), (Key::Space, Act::Skip), (Key::ArrowRight, Act::Skip)].into_iter().find(|(key, _)| i.key_pressed(*key)).map(|(_, act)| act)
            })
        };
        if let Some(what) = pressed.or(keyed) {
            self.act(&ctx, &pair, what);
        }
        self.confirm_batch(&ctx);
    }

    /// `Actions`: "left is better" under the left file, "right is better"
    /// under the right, the neutral choices between, and the scored
    /// verdict beside the side the weights favour.
    fn actions(&mut self, ui: &mut Ui, rect: Rect, pair: &PotentialPairInfo, t: &Tokens) -> Option<Act> {
        let (lean, confidence, reasons) = verdict(pair, &self.policy.weights);
        let strength = if confidence >= 0.5 { "clearly" } else if confidence >= 0.25 { "probably" } else { "slightly" };
        let said = format!("{strength} better \u{b7} {}", reasons.join(", "));
        let busy = self.deciding;
        let mut act = None;
        let third = rect.width() * 0.3;
        let better = |ui: &mut Ui, label: &str, favoured: bool, hint: &str| {
            let button = Button::new(label).small().enabled(!busy);
            let response = ui.add(if favoured { button.primary() } else { button });
            kit::tooltip(ui, &response, hint);
            if favoured {
                let g = text::wrapped(ui.ctx(), &said, 12.0, SEMIBOLD, STATE_GOOD, 1.35, ui.available_width());
                let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                ui.painter().galley(r.min, g, STATE_GOOD);
            }
            response.clicked()
        };
        ui.scope_builder(UiBuilder::new().max_rect(Rect::from_min_max(rect.min, pos2(rect.left() + third, rect.bottom()))).layout(Layout::top_down(Align::Min)), |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            if better(ui, "left is better", lean == Some(true), "1: keep the left, trash the right") {
                act = Some(Act::LeftBetter);
            }
        });
        ui.scope_builder(UiBuilder::new().max_rect(Rect::from_min_max(pos2(rect.right() - third, rect.top()), rect.max)).layout(Layout::top_down(Align::Max)), |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            if better(ui, "right is better", lean == Some(false), "2: keep the right, trash the left") {
                act = Some(Act::RightBetter);
            }
        });
        let middle = Rect::from_min_max(pos2(rect.left() + third, rect.top()), pos2(rect.right() - third, rect.bottom()));
        let (shown, total) = (self.list().len(), self.pairs.as_ref().map_or(0, |p| p.total));
        let what = [match self.policy.merge_tags { MergeTags::All => "tags", MergeTags::NonAi => "tags (except AI's)", MergeTags::None => "" }, if self.policy.merge_urls { "urls" } else { "" }].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" and ");
        ui.scope_builder(UiBuilder::new().max_rect(middle).layout(Layout::top_down(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let even = if lean.is_none() { " \u{b7} even on every factor" } else { "" };
            kit::say(ui, &format!("distance {} \u{b7} {shown} shown of {} waiting{even}", pair.distance, commas(total)), 12.0, REGULAR, t.muted);
            // the row is as wide as its buttons, so that it sits in the middle
            let labels = [("same, keep both", Act::Same, "3"), ("alternates", Act::Alternates, "4"), ("not related", Act::Unrelated, "5")];
            let width: f32 = labels.iter().map(|l| text::line(ui.ctx(), l.0, 12.5, SEMIBOLD, t.text, 1.3).size().x + 26.0 + 8.0).sum::<f32>() + 40.0;
            ui.allocate_ui_with_layout(vec2(width.min(ui.available_width()), 28.0), Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (label, what, key) in labels {
                    let response = ui.add(Button::new(label).small().enabled(!busy));
                    kit::tooltip(ui, &response, key);
                    if response.clicked() {
                        act = Some(what);
                    }
                }
                let response = ui.add(Button::new("skip").small().link());
                kit::tooltip(ui, &response, "space: leave it undecided for now");
                if response.clicked() {
                    act = Some(Act::Skip);
                }
            });
            let response = kit::checkbox(ui, &mut self.merge, &format!("merge {} onto the keeper", if what.is_empty() { "nothing" } else { &what }));
            kit::tooltip(ui, &response, "when one side is better or both are kept, copy the other copy's tags and urls onto the keeper first");
        });
        act
    }

    // ------------------------------------------------------------- the side

    fn side(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let s = self.stats.clone().unwrap_or_default();
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            kit::say(ui, "duplicates", 13.0, BOLD, t.text);
            stat(ui, "pairs waiting", self.waiting(), t);
            if !self.skipped.is_empty() {
                stat(ui, "skipped for now", self.skipped.len() as u64, t);
            }
            stat(ui, "duplicate groups", s.duplicate_groups, t);
            stat(ui, "alternate groups", s.alternate_groups, t);
            stat(ui, "not related", s.false_positives, t);
            stat(ui, "files with a perceptual hash", s.files_with_phash, t);
        });
        let mut search = false;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            kit::say(ui, "find more pairs", 13.0, BOLD, t.text);
            note(ui, "Compares every perceptual hash with every other and queues the pairs within the distance. Hydrus's default is 4; 0 finds exact matches only.", t);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                kit::say(ui, "distance", 12.5, SEMIBOLD, t.muted);
                kit::select(ui, "dupes-distance", &mut self.distance, &DISTANCE_NAMES, 90.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    search = ui.add(Button::new(if self.searching { "searching\u{2026}" } else { "search" }).primary().enabled(!self.searching)).clicked();
                });
            });
        });
        if search {
            self.searching = true;
            let distance = DISTANCES[self.distance];
            self.run(&ctx, move |c| Msg::Searched(c.search_duplicates(distance).map_err(|e| e.to_string())));
        }
        self.batch_card(ui, t);
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            kit::say(ui, "keys", 13.0, BOLD, t.text);
            for (key, does) in [("1", "left is better, trash the right"), ("2", "right is better, trash the left"), ("3", "same quality, keep both"), ("4", "alternates"), ("5", "not related"), ("space", "skip for now"), ("d", "mark where the pictures differ")] {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    // `kbd`
                    let g = text::line(ui.ctx(), key, 11.5, SEMIBOLD, t.text, 1.3);
                    let (rect, _) = ui.allocate_exact_size(vec2((g.size().x + 12.0).max(22.0), g.size().y + 4.0), Sense::hover());
                    ui.painter().rect_filled(rect, 6.0, t.card_soft);
                    ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0, t.line_strong), StrokeKind::Inside);
                    ui.painter().galley(rect.center() - g.size() / 2.0, g, t.text);
                    kit::say(ui, does, 12.5, REGULAR, t.text);
                });
            }
            note(ui, "\u{201c}better\u{201d} copies the other's tags and urls onto the keeper before it goes to the trash, as the merge toggle and the tag choice in \u{201c}settle in bulk\u{201d} say. The wheel zooms both pictures, a drag moves them, a double click fits them again. A press on a file's facts compares the two files' tags; a press on a video plays it, without sound.", t);
        });
        if let Some(e) = &self.error {
            wrapped(ui, e, 12.5, t.danger);
        }
    }

    /// `BatchCard`: what counts, how sure the verdict has to be, what to
    /// merge; then a preview (a dry run) and the run.
    fn batch_card(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let pending = self.stats.as_ref().map_or(0, |s| s.pending_pairs);
        let busy = self.batch.is_some();
        let mut preview = false;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                kit::say(ui, "settle in bulk", 13.0, BOLD, t.text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(Button::new(if self.open { "hide" } else { "show" }).small().link()).clicked() {
                        self.open = !self.open;
                    }
                });
            });
            if !self.open {
                return;
            }
            note(ui, "Decides every waiting pair the way the verdict would: the copy that wins more weight stays, the other goes. Tick what counts and how much; a factor you do not care about gets no say.", t);
            // `.batch-factors`: two across
            let column = (ui.available_width() - 12.0) / 2.0;
            for row in 0..3 {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for i in [row * 2, row * 2 + 1] {
                        let (label, hint, _) = FACTORS[i];
                        ui.allocate_ui_with_layout(vec2(column, 30.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let w = weight(&mut self.policy.weights, i);
                            let mut on = *w > 0;
                            let response = kit::checkbox(ui, &mut on, label);
                            kit::tooltip(ui, &response, hint);
                            if response.changed() {
                                *w = if on { *weight(&mut VerdictWeights::default(), i) } else { 0 };
                                self.weights[i] = w.to_string();
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_enabled_ui(on, |ui| {
                                    if Field::new(&mut self.weights[i]).width(44.0).id(Id::unique(("dupes-weight", i))).show(ui).changed() {
                                        *w = self.weights[i].trim().parse::<u32>().unwrap_or(0).min(9);
                                    }
                                });
                            });
                        });
                    }
                });
            }
            let name = |ui: &mut Ui, words: &str| {
                let g = text::line(ui.ctx(), words, 12.5, SEMIBOLD, t.muted, 1.3);
                let (rect, _) = ui.allocate_exact_size(vec2(70.0, g.size().y), Sense::hover());
                ui.painter().galley(rect.min, g, t.muted);
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                name(ui, "how sure");
                let mut at = CONFIDENCE.iter().position(|c| (c.0 - self.policy.min_confidence).abs() < 1e-9).unwrap_or(2);
                if kit::select(ui, "dupes-sure", &mut at, &CONFIDENCE.map(|c| c.1), 180.0) {
                    self.policy.min_confidence = CONFIDENCE[at].0;
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                name(ui, "distance");
                // one pass per distance, closest first; the same number twice is a single pass
                let at = |d: u32| DISTANCES.iter().position(|x| *x == d).unwrap_or(0);
                let (mut low, mut high) = (at(self.policy.min_distance), at(self.policy.max_distance));
                if kit::select(ui, "dupes-low", &mut low, &DISTANCE_WORDS, 110.0) {
                    self.policy.min_distance = DISTANCES[low];
                    self.policy.max_distance = self.policy.max_distance.max(DISTANCES[low]);
                }
                kit::say(ui, "to", 12.5, REGULAR, t.muted);
                if kit::select(ui, "dupes-high", &mut high, &DISTANCE_WORDS, 110.0) {
                    self.policy.max_distance = DISTANCES[high];
                    self.policy.min_distance = self.policy.min_distance.min(DISTANCES[high]);
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                name(ui, "merge");
                let mut at = MERGE.iter().position(|m| m.0 == self.policy.merge_tags).unwrap_or(0);
                if kit::select(ui, "dupes-merge", &mut at, &MERGE.map(|m| m.1), 180.0) {
                    self.policy.merge_tags = MERGE[at].0;
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                name(ui, "at most");
                if Field::new(&mut self.limit).width(90.0).id(Id::unique("dupes-limit")).show(ui).changed() {
                    self.policy.limit = self.limit.trim().parse::<usize>().unwrap_or(1).clamp(1, 100_000);
                }
                kit::say(ui, "pairs", 12.5, REGULAR, t.muted);
            });
            kit::checkbox(ui, &mut self.policy.merge_urls, "merge urls onto the keeper");
            kit::checkbox(ui, &mut self.policy.delete_other, "send the losing copy to the trash");
            if let Some(p) = &self.preview {
                let also = [(p.skipped_unsure, "not sure enough"), (p.skipped_even, "even"), (p.skipped_far, "outside the range")].into_iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!(" \u{b7} {} {what}", commas(n))).collect::<String>();
                wrapped(ui, &format!("{} of {} pairs would be settled{also}", commas(p.decided), commas(p.considered)), 12.5, t.text);
                if p.passes.len() > 1 {
                    note(ui, &p.passes.iter().map(|x| format!("distance {}: {} of {}", x.distance, commas(x.decided), commas(x.considered))).collect::<Vec<_>>().join(" \u{b7} "), t);
                }
                for d in p.sample.iter().take(8) {
                    wrapped(ui, &format!("keep #{} over #{} \u{b7} {}% \u{b7} {}", d.keep, d.other, (d.confidence * 100.0).round(), d.reasons.join(", ")), 12.0, t.text_soft);
                }
                if p.sample.len() > 8 {
                    note(ui, &format!("and {} more in the first {}\u{2026}", p.sample.len() - 8, p.sample.len()), t);
                }
            }
            if let Some(e) = &self.batch_error {
                wrapped(ui, e, 12.5, t.danger);
            }
            let mut weights = self.policy.weights;
            let in_play = (0..FACTORS.len()).filter(|i| *weight(&mut weights, *i) > 0).count();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                kit::say(ui, &format!("{in_play} of {} factors \u{b7} {} waiting", FACTORS.len(), commas(pending)), 12.0, REGULAR, t.muted);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(Button::new("run").primary().enabled(!busy && in_play > 0 && pending > 0)).clicked() {
                        self.confirm = true;
                    }
                    preview = ui.add(Button::new(if self.batch == Some(true) { "previewing\u{2026}" } else { "preview" }).enabled(!busy && in_play > 0)).clicked();
                });
            });
        });
        if preview {
            self.run_batch(&ctx, true);
        }
    }

    fn run_batch(&mut self, ctx: &Context, dry: bool) {
        let policy = BatchPolicy { dry_run: dry, ..self.policy.clone() };
        self.batch = Some(dry);
        self.run(ctx, move |c| Msg::Batch(c.batch_duplicates(&policy).map_err(|e| e.to_string())));
    }

    fn confirm_batch(&mut self, ctx: &Context) {
        if !self.confirm {
            return;
        }
        let p = &self.policy;
        let passes = if p.min_distance == p.max_distance { format!("at distance {}", p.max_distance) } else { format!("one pass per distance from {} to {}", p.min_distance, p.max_distance) };
        let tags = match p.merge_tags {
            MergeTags::All => "tags",
            MergeTags::NonAi => "tags, except an AI's,",
            MergeTags::None => "",
        };
        let merged = if p.merge_tags == MergeTags::None && !p.merge_urls { "Nothing is merged.".to_string() } else { format!("The keeper gets the other's {tags}{}{}.", if p.merge_tags != MergeTags::None && p.merge_urls { " and " } else { "" }, if p.merge_urls { "urls" } else { "" }) };
        let fate = if p.delete_other { "The losing copy of each goes to the trash." } else { "Both copies are kept." };
        let previewed = self.preview.as_ref().map_or(" Preview first to see how many.".to_string(), |r| format!(" The preview said {} pairs.", commas(r.decided)));
        let words = format!("Up to {} pairs get decided by the weights, {passes}. {fate} {merged}{previewed}", commas(p.limit as u64));
        let busy = self.batch.is_some();
        let ((yes, no), dismissed) = kit::dialog(ctx, Id::unique("dupes-batch-confirm"), 480.0, "settle duplicates in bulk?", |ui| {
            kit::paragraph(ui, &words);
            ui.horizontal(|ui| (ui.add(Button::new(if busy { "running\u{2026}" } else { "run" }).primary().enabled(!busy)).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
        });
        let yes = yes || kit::dialog_enter(ctx, Id::unique("dupes-batch-confirm"));
        if yes {
            self.run_batch(ctx, false);
        } else if no || dismissed {
            self.confirm = false;
        }
    }
}

// ------------------------------------------------------------------ pieces

/// `.dupes-stats dl`: a name at the left, its number at the right.
fn stat(ui: &mut Ui, name: &str, n: u64, t: &Tokens) {
    ui.horizontal(|ui| {
        kit::say(ui, name, 13.0, REGULAR, t.muted);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| kit::say(ui, &commas(n), 13.0, BOLD, t.text));
    });
}

/// `.fact`: a pill; green when this side is the better on it (`how` 1),
/// red when the worse (-1).
fn fact(ui: &mut Ui, words: &str, how: i8, t: &Tokens) -> egui::Response {
    let (fill, ink, weight) = match how {
        1 => (lerp(t.card, STATE_GOOD, 0.22), STATE_GOOD, BOLD),
        -1 => (lerp(t.card, t.danger, 0.16), t.danger, BOLD),
        _ => (t.card_soft, t.text, REGULAR),
    };
    let g = text::line(ui.ctx(), words, 12.5, weight, ink, 1.3);
    let (rect, response) = ui.allocate_exact_size(g.size() + vec2(16.0, 4.0), Sense::hover());
    ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
    ui.painter().galley(rect.min + vec2(8.0, 2.0), g, ink);
    response
}

/// `.dupes-stage`: one file of the pair, fitted in its frame and then
/// zoomed and moved as the view says, with the marks of where it differs
/// over it; a video plays in place. Gives the view as the wheel, a drag
/// or a double click left it, and what was pressed.
fn stage_ui(ui: &mut Ui, rect: Rect, s: Stage, view: View, t: &Tokens) -> (View, Pressed) {
    let (file, ctx) = (s.file, ui.ctx().clone());
    let image = file.mime.starts_with("image/");
    let video = !s.blurred && cfg!(feature = "video") && file.mime.starts_with("video/");
    let response = ui.interact(rect, Id::unique(("dupes-stage", file.id)), if image { Sense::click_and_drag() } else if video { Sense::click() } else { Sense::hover() });
    ui.painter().rect_filled(rect, 12.0, t.canvas);
    let (mut view, mut pressed) = (view, Pressed::default());
    if image {
        if response.hovered() {
            let (wheel, at) = ui.input(|i| (i.smooth_scroll_delta.y, i.pointer.hover_pos()));
            if wheel != 0.0 && let Some(at) = at {
                // a notch of the wheel is about a sixth closer, as on the web page
                view = view.zoomed((wheel * 0.003).clamp(-0.5, 0.5).exp(), at - rect.center(), rect.size());
            }
        }
        if response.dragged() && view.scale > 1.0 {
            view = View { offset: view.offset + response.drag_delta(), ..view }.clamped(rect.size());
        }
        if response.double_clicked() {
            view = FITTED;
        }
    }
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let say = |words: &str, color: Color32| {
        let g = text::line(&ctx, words, 12.5, REGULAR, color, 1.3);
        painter.galley(rect.center() - g.size() / 2.0, g, color);
    };
    // a pill in a bottom corner, `lift` above it; gives where it is
    let pill = |words: &str, right: bool, on: bool, lift: f32| {
        let ink = if on { Color32::WHITE } else { t.text };
        let g = text::line(&ctx, words, 12.0, SEMIBOLD, ink, 1.3);
        let size = vec2((g.size().x + 20.0).min((rect.width() - 90.0).max(40.0)), g.size().y + 6.0);
        let min = if right { rect.max - vec2(8.0, 8.0 + lift) - size } else { pos2(rect.left() + 8.0, rect.bottom() - 8.0 - lift - size.y) };
        let at = Rect::from_min_size(min, size);
        painter.rect_filled(at, size.y / 2.0, if on { t.accent } else { t.card.gamma_multiply(0.82) });
        painter.with_clip_rect(at.shrink2(vec2(8.0, 0.0)).intersect(painter.clip_rect())).galley(min + vec2(10.0, 3.0), g, ink);
        at
    };
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    // a video's own picture once it plays; until then the file's, or its thumbnail
    let shown = match (&s.playing, s.picture) {
        _ if s.blurred => s.veil,
        (Some(Playing { texture: Some(texture), .. }), _) => Some(texture),
        (_, Some(Picture::Ready(texture))) => Some(texture),
        _ => None,
    };
    match shown {
        Some(texture) => {
            let size = texture.resolution_vec2();
            let fit = (rect.width() / size.x).min(rect.height() / size.y);
            let (scale, offset) = if image { (view.scale, view.offset) } else { (1.0, Vec2::ZERO) };
            let drawn = Rect::from_center_size(rect.center() + offset, size * fit * scale);
            painter.image(texture.id(), drawn, whole, Color32::WHITE);
            if image {
                // `.dupes-diff`: the marks, moved and zoomed with the picture
                if let Some(mask) = s.mask {
                    painter.image(mask.id(), drawn, whole, Color32::WHITE);
                }
                if view.scale > 1.0 {
                    pill(&format!("{}%", (view.scale * 100.0).round()), true, false, 0.0);
                }
            }
        }
        None => match s.picture {
            Some(Picture::Failed(e)) => say(e, t.danger),
            _ => say("loading\u{2026}", t.muted),
        },
    }
    if image {
        // `.dupes-diff-toggle`
        let at = pill(s.note, false, s.diff, 0.0);
        let toggle = ui.interact(at, Id::unique(("dupes-diff", file.id)), Sense::click());
        kit::tooltip(ui, &toggle, "mark in red where the two pictures differ, on the one that has more there (d)");
        pressed.diff = toggle.clicked();
    } else if let Some(p) = &s.playing {
        if let Some(e) = &p.error {
            pill(&format!("could not play this file: {e}"), false, false, 0.0);
        } else {
            pill(&format!("{}{} / {} \u{b7} no sound", if p.paused { "paused \u{b7} " } else { "" }, clock(p.at), clock(p.long)), false, false, 10.0);
            // how far along it is; a press there moves to it
            let track = Rect::from_min_max(pos2(rect.left() + 10.0, rect.bottom() - 10.0), pos2(rect.right() - 10.0, rect.bottom() - 5.0));
            painter.rect_filled(track, 2.5, t.line_strong);
            if p.long > 0.0 {
                painter.rect_filled(Rect::from_min_max(track.min, pos2(track.left() + track.width() * (p.at / p.long).clamp(0.0, 1.0) as f32, track.bottom())), 2.5, t.accent);
            }
            if response.clicked() {
                match response.interact_pointer_pos() {
                    Some(at) if at.y >= rect.bottom() - 16.0 && p.long > 0.0 => pressed.seek = Some(f64::from(((at.x - track.left()) / track.width()).clamp(0.0, 1.0)) * p.long),
                    _ => pressed.play = true,
                }
            }
        }
    } else if video {
        pill("press to play, without sound", false, false, 0.0);
        pressed.play = response.clicked();
    } else if shown.is_some() {
        pill("its thumbnail", false, false, 0.0);
    }
    pressed.over = response.hovered();
    let lines = crate::clip::file_lines(file, matches!(&s.playing, Some(p) if p.texture.is_some()));
    pressed.copy = crate::clip::menu(&response, Id::unique(("dupes-copy", file.id)), &lines);
    (view, pressed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyrust_api_types::TagOrigins;

    fn file(id: u32, side: u32, size: u64, imported: u64) -> FileSummary {
        FileSummary { id, sha256: String::new(), mime: "image/png".to_string(), mime_name: "png".to_string(), extension: "png".to_string(), size, width: Some(side), height: Some(side), duration_ms: None, num_frames: None, has_audio: None, import_time_ms: imported, inbox: false, has_thumbnail: true, creators: Vec::new() }
    }

    #[test]
    fn the_verdict_scores_as_the_daemon_does() {
        let origins = |manual, organic, ai| TagOrigins { manual, organic, ai };
        // the left is larger in pixels and bytes; the right has the tags and is older
        let pair = PotentialPairInfo { a: file(1, 2000, 2_000_000, 200), b: file(2, 1000, 1_000_000, 100), distance: 2, a_tags: 3, b_tags: 9, a_origins: origins(0, 3, 0), b_origins: origins(4, 5, 0) };
        let (lean, confidence, reasons) = verdict(&pair, &VerdictWeights::default());
        // 5 + 2 for the left against 3 + 2 + 1 for the right, of 14 in play (AI tags tie)
        assert_eq!(lean, Some(true));
        assert!((confidence - 1.0 / 14.0).abs() < 1e-9);
        assert_eq!(reasons, vec!["resolution +300%".to_string(), "file size +100%".to_string()]);
        // without resolution the right wins
        let weights = VerdictWeights { resolution: 0, ..VerdictWeights::default() };
        assert_eq!(verdict(&pair, &weights).0, Some(false));
        // a few bytes more is a tie, and a tie on everything is no verdict
        let even = PotentialPairInfo { a: file(1, 1000, 1_000_100, 100), b: file(2, 1000, 1_000_000, 100), distance: 0, a_tags: 0, b_tags: 0, a_origins: origins(0, 0, 0), b_origins: origins(0, 0, 0) };
        assert_eq!(verdict(&even, &VerdictWeights::default()).0, None);
    }

    #[test]
    fn the_view_zooms_about_the_pointer_and_stays_over_the_stage() {
        let stage = vec2(400.0, 300.0);
        // the spot under the pointer stays under it
        let at = vec2(100.0, 50.0);
        let v = FITTED.zoomed(2.0, at, stage);
        assert_eq!((v.scale, v.offset), (2.0, vec2(-100.0, -50.0)));
        // never smaller than fitted, never further than its edge
        assert!(FITTED.zoomed(0.5, at, stage) == FITTED);
        assert_eq!(View { scale: 2.0, offset: vec2(900.0, -900.0) }.clamped(stage).offset, vec2(200.0, -150.0));
        assert_eq!(FITTED.zoomed(1000.0, Vec2::ZERO, stage).scale, MAX_ZOOM);
    }
}
