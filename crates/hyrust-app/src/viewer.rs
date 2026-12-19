//! The full-size viewer (`MediaViewer.tsx`): one file of a list shown
//! whole, with a bar under it. It is a piece of its own, so that any
//! page with files to show can open one: the search page puts it in the
//! grid's place, the post review opens a reported file in it.
//!
//! It fetches for itself (the pictures whole, the starts of videos, on
//! other threads) and keeps what it fetched around the file on show.
//! What it cannot do itself (archive, trash) it hands back as
//! [`Events`] for the page to do to its files.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, mpsc};

use eframe::egui::{self, Context, Id, Rect, Ui, UiBuilder, Vec2, pos2, vec2};
use hyrust_api_types::FileSummary;
use hyrust_client::Client;

use crate::kit::text::{self, BODY, SMALL};
use crate::kit::tokens::RADIUS;
use crate::kit::{self, Button, paint, tokens};
use crate::search::{commas, size_words};

/// A file itself, for the viewer.
enum Full {
    Loading,
    /// A big picture's smaller copy, shown while the picture itself comes
    /// (the web's `StagedPicture`).
    Staged(egui::TextureHandle),
    /// The picture's frames, each with how long it shows in seconds; a
    /// still has one.
    Ready(Vec<(egui::TextureHandle, f32)>),
    Failed(String),
}

/// The most an animated picture's frames may take once decoded (bytes);
/// one that would take more is cut short.
const FRAMES_BUDGET: usize = 384 * 1024 * 1024;

/// How many files each side of the one shown are fetched ahead (the
/// owner asked for five, 2026-12-08), the most their decoded pictures
/// may take together (bytes), and how many are fetched at once.
const CACHE_EACH_WAY: usize = 5;
const CACHE_BYTES: u64 = 1024 * 1024 * 1024;
const CACHE_AT_ONCE: usize = 2;

/// `--bar-h`: the height of the viewer's bar.
const BAR_H: f32 = 46.0;

/// From what size a still picture comes in steps (`STAGED_FROM`).
const STAGED_FROM: u64 = 768 * 1024;

/// Whether a file is shown in steps (`staged`): a still picture of
/// [`STAGED_FROM`] or more.
fn staged(f: &FileSummary) -> bool {
    f.mime.starts_with("image/") && f.size >= STAGED_FROM && f.num_frames.unwrap_or(0) <= 1 && f.duration_ms.is_none_or(|d| d == 0)
}

enum Msg {
    Full { id: u32, result: Result<Vec<(egui::ColorImage, f32)>, String> },
    /// A big picture's smaller copy came.
    Staged { id: u32, image: egui::ColorImage },
    /// Something to say in the status bar.
    Notice(String),
}

/// What a frame of the viewer asks of the page that holds it.
#[derive(Default)]
pub struct Events {
    /// The viewer was left: drop it.
    pub close: bool,
    /// Archive the file that was on show (or send it back to the inbox).
    pub archive: bool,
    /// Ask about sending the file that was on show to the trash.
    pub trash: bool,
    /// Something for the status bar.
    pub notice: Option<String>,
}

pub struct Viewer {
    client: Client,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    /// Which of the files it is given.
    index: usize,
    scale: f32,
    offset: Vec2,
    /// The last move was towards later files: the one after is fetched ahead.
    forward: bool,
    /// The file playing, by its id.
    #[cfg(feature = "video")]
    playing: Option<(u32, Box<crate::video::Player>)>,
    /// The files fetched whole: the one shown and its neighbours.
    fulls: HashMap<u32, Full>,
    /// The same ids, where the threads fetching them can see: one whose
    /// file has been left behind stops before it decodes it.
    wanted: Arc<Mutex<HashSet<u32>>>,
    /// The starts of the neighbouring video and sound files, fetched
    /// ahead so each starts at once.
    #[cfg(feature = "video")]
    heads: HashMap<u32, crate::video::Head>,
    notice: Option<String>,
    /// Stream mode does not reach in here: a reviewer has to see the file.
    plain: bool,
}

impl Drop for Viewer {
    fn drop(&mut self) {
        // whatever is still being fetched stops before it is decoded
        self.wanted.lock().expect("wanted").clear();
    }
}

impl Viewer {
    /// A viewer showing the file at `index` of the list it will be given.
    pub fn new(client: Client, index: usize) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            client,
            tx,
            rx,
            index,
            scale: 1.0,
            offset: Vec2::ZERO,
            forward: true,
            #[cfg(feature = "video")]
            playing: None,
            fulls: HashMap::new(),
            wanted: Arc::default(),
            #[cfg(feature = "video")]
            heads: HashMap::new(),
            notice: None,
            plain: false,
        }
    }

    /// The same viewer, showing every file as it is whatever stream mode says.
    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }

    /// Which of its files is on show.
    pub fn index(&self) -> usize {
        self.index
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Full { id, result } => {
                    // one that was left behind while it loaded is dropped
                    if self.fulls.contains_key(&id) {
                        let full = match result {
                            Ok(frames) => Full::Ready(frames.into_iter().enumerate().map(|(n, (image, seconds))| (ctx.load_texture(format!("full-{id}-{n}"), image, egui::TextureOptions::LINEAR), seconds)).collect()),
                            Err(e) => Full::Failed(e),
                        };
                        self.fulls.insert(id, full);
                    }
                }
                Msg::Staged { id, image } => {
                    if matches!(self.fulls.get(&id), Some(Full::Loading)) {
                        self.fulls.insert(id, Full::Staged(ctx.load_texture(format!("staged-{id}"), image, egui::TextureOptions::LINEAR)));
                    }
                }
                Msg::Notice(words) => self.notice = Some(words),
            }
        }
    }

    /// Fetch a picture whole and decode it, on another thread. A picture
    /// larger than a texture may be is made smaller to fit.
    fn want_full(&mut self, id: u32, staged: bool, ctx: &Context) {
        if self.fulls.contains_key(&id) {
            return;
        }
        self.fulls.insert(id, Full::Loading);
        self.wanted.lock().expect("wanted").insert(id);
        let (client, tx, ctx, wanted) = (self.client.clone(), self.tx.clone(), ctx.clone(), Arc::clone(&self.wanted));
        let most = ctx.input(|i| i.max_texture_side) as u32;
        std::thread::spawn(move || {
            // a big picture: its smaller copy first, the picture itself
            // asked for once that is in
            if staged && let Some(image) = client.preview(id).ok().and_then(|b| decode_full(&b, most).ok()).and_then(|mut f| (!f.is_empty()).then(|| f.remove(0).0)) {
                let _ = tx.send(Msg::Staged { id, image });
                ctx.request_repaint();
            }
            if !wanted.lock().expect("wanted").contains(&id) {
                return;
            }
            let mut bytes = Vec::new();
            let fetched = client.content(id, &mut bytes).map_err(|e| e.to_string());
            // moved on while it was fetched: decoding it would only take
            // the processor from the file now on show
            if !wanted.lock().expect("wanted").contains(&id) {
                return;
            }
            let result = fetched.and_then(|_| decode_full(&bytes, most));
            let _ = tx.send(Msg::Full { id, result });
            ctx.request_repaint();
        });
    }

    /// Play a file the viewer cannot (video, audio) in the computer's own
    /// player: it is fetched to a folder of the app's in the temporary
    /// files and opened from there.
    fn open_outside(&mut self, file: &FileSummary, ctx: &Context) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        let (id, name) = (file.id, format!("{}.{}", file.sha256, file.extension.trim_start_matches('.')));
        self.notice = Some("fetching the file for the player\u{2026}".to_string());
        std::thread::spawn(move || {
            let work = || -> Result<(), String> {
                let path = fetch_opened(&client, id, &name)?;
                let opener = if cfg!(windows) {
                    "explorer"
                } else if cfg!(target_os = "macos") {
                    "open"
                } else {
                    "xdg-open"
                };
                std::process::Command::new(opener).arg(&path).spawn().map(|_| ()).map_err(|e| e.to_string())
            };
            let words = match work() {
                Ok(()) => "opened in the computer's player".to_string(),
                Err(e) => format!("could not open the file: {e}"),
            };
            let _ = tx.send(Msg::Notice(words));
            ctx.request_repaint();
        });
    }

    /// Fetch ahead around the file shown: up to [`CACHE_EACH_WAY`] files
    /// each side, nearest first and the way things are going before the
    /// other way. Pictures are fetched whole and decoded, as long as
    /// they fit in [`CACHE_BYTES`] together; of a video or a sound file
    /// only the start is fetched. Whatever is further off is let go.
    fn cache_around(&mut self, files: &[FileSummary], ctx: &Context) {
        let (index, forward) = (self.index, self.forward);
        let mut order = vec![index];
        for step in 1..=CACHE_EACH_WAY {
            let (after, before) = (index.checked_add(step).filter(|i| *i < files.len()), index.checked_sub(step));
            order.extend(if forward { [after, before] } else { [before, after] }.into_iter().flatten());
        }
        let mut room = CACHE_BYTES;
        let mut pictures = Vec::new();
        let mut playable = Vec::new();
        for i in order {
            let file = &files[i];
            if file.mime.starts_with("image/") {
                // the one shown is kept whatever it takes
                let cost = decoded_bytes(file);
                if i == index || cost <= room {
                    room = room.saturating_sub(cost);
                    pictures.push(file.id);
                }
            } else if i != index && (file.mime.starts_with("video/") || file.mime.starts_with("audio/")) {
                playable.push(file.id);
            }
        }
        self.fulls.retain(|id, _| pictures.contains(id));
        *self.wanted.lock().expect("wanted") = pictures.iter().copied().collect();
        // the file on show comes first and alone: its neighbours are not
        // begun until it has come, so they never slow it
        if files.get(index).is_some_and(|f| matches!(self.fulls.get(&f.id), Some(Full::Loading | Full::Staged(_)))) {
            return;
        }
        let mut busy = self.fulls.values().filter(|f| matches!(f, Full::Loading | Full::Staged(_))).count();
        #[cfg(feature = "video")]
        {
            self.heads.retain(|id, _| playable.contains(id));
            busy += self.heads.values().filter(|h| h.get().is_none()).count();
        }
        for id in pictures {
            if busy >= CACHE_AT_ONCE {
                return;
            }
            if !self.fulls.contains_key(&id) {
                let staged = files.iter().find(|f| f.id == id).is_some_and(staged);
                self.want_full(id, staged, ctx);
                busy += 1;
            }
        }
        #[cfg(feature = "video")]
        for id in playable {
            if busy >= CACHE_AT_ONCE {
                return;
            }
            if let std::collections::hash_map::Entry::Vacant(place) = self.heads.entry(id) {
                let head = place.insert(crate::video::Head::default()).clone();
                let client = self.client.clone();
                std::thread::spawn(move || crate::video::fetch_head(&client, id, &head));
                busy += 1;
            }
        }
        #[cfg(not(feature = "video"))]
        let _ = playable;
    }

    /// The video or sound file `file`: start it if it is not the one
    /// playing (it is read from the server as it plays), and give its
    /// picture for this frame. `words` is set to what to say over the
    /// stage, if anything.
    #[cfg(feature = "video")]
    fn play(&mut self, file: &FileSummary, fit: [u32; 2], ctx: &Context, words: &mut Option<String>) -> Option<egui::TextureHandle> {
        if self.playing.as_ref().map(|p| p.0) != Some(file.id) {
            let name = format!("{}.{}", file.sha256, file.extension.trim_start_matches('.'));
            let head = self.heads.get(&file.id).cloned();
            self.playing = Some((file.id, Box::new(crate::video::Player::open(self.client.clone(), file.id, file.size, name, head, fit, ctx))));
        }
        let (_, player) = self.playing.as_mut()?;
        if let Some(e) = player.error() {
            *words = Some(format!("could not play this file: {e}"));
        }
        player.texture(ctx).cloned()
    }

    /// The viewer over `rect`: the file at its index of `files` whole on
    /// the viewer's ground, and a bar under it. Double-click or Escape
    /// closes, Ctrl and the wheel zoom about the pointer, a drag moves
    /// the picture, the wheel alone and the arrow keys go to the next
    /// file.
    ///
    /// `total` is how many files there are in all (more than `files`
    /// while they are still coming); `thumb` gives a file's thumbnail if
    /// the page has it, shown until the file itself has come; `keys`
    /// says whether the keyboard is the viewer's this frame (not while a
    /// dialog is open over it); `manage` adds archive and trash.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(&mut self, ui: &mut Ui, rect: Rect, files: &[FileSummary], total: u64, thumb: &dyn Fn(u32) -> Option<egui::TextureHandle>, keys: bool, manage: bool) -> Events {
        let t = tokens(ui.ctx());
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let mut events = Events { notice: self.notice.take(), ..Events::default() };
        if files.is_empty() {
            events.close = true;
            return events;
        }
        let last = files.len() - 1;
        self.index = self.index.min(last);
        let file = files[self.index].clone();
        let mut go = None;
        let mut reset = false;
        let mut outside = false;
        let menu = kit::menu_open(&ctx, copy_menu_id());
        if keys {
            ctx.input(|i| {
                use egui::Key;
                // Escape closes an open menu first
                events.close = i.key_pressed(Key::Escape) && !menu;
                if i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::PageDown) {
                    go = Some(self.index + 1);
                } else if i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::PageUp) {
                    go = Some(self.index.saturating_sub(1));
                } else if i.key_pressed(Key::Home) {
                    go = Some(0);
                } else if i.key_pressed(Key::End) {
                    go = Some(last);
                }
                if manage {
                    events.archive = i.key_pressed(Key::F7);
                    events.trash = i.key_pressed(Key::Delete);
                }
                reset = i.key_pressed(Key::Num0) || i.key_pressed(Key::Z);
            });
            #[cfg(feature = "video")]
            if ctx.input(|i| i.key_pressed(egui::Key::Space))
                && let Some((_, player)) = &self.playing
            {
                player.set_paused(!player.paused());
            }
        }

        // .viewer: the viewer's ground over the content card
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, paint::corner(RADIUS), t.viewer_bg);
        let stage = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - BAR_H));
        let r = ui.interact(stage, Id::unique("hyrust-viewer-stage"), egui::Sense::click_and_drag());
        if r.dragged() {
            self.offset += r.drag_delta();
        }
        if r.dragged() || r.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        events.close |= r.double_clicked();
        // a press on a video pauses it or starts it again; a drag moves it
        #[cfg(feature = "video")]
        if r.clicked()
            && !r.double_clicked()
            && let Some((_, player)) = &self.playing
        {
            player.set_paused(!player.paused());
        }
        if r.hovered() {
            let (zoom, steps) = ctx.input(|i| {
                let mut steps = 0isize;
                for e in &i.events {
                    if let egui::Event::MouseWheel { delta, modifiers, .. } = e
                        && !modifiers.ctrl
                        && !modifiers.command
                        && !modifiers.shift
                        && delta.y != 0.0
                    {
                        steps += if delta.y < 0.0 { 1 } else { -1 };
                    }
                }
                (i.zoom_delta(), steps)
            });
            if zoom != 1.0 && let Some(p) = r.hover_pos() {
                // the point under the pointer stays where it is
                let next = (self.scale * zoom).clamp(0.1, 32.0);
                let c = p - stage.center();
                self.offset = c - (c - self.offset) * (next / self.scale);
                self.scale = next;
            } else if steps != 0 {
                go = Some(self.index.saturating_add_signed(steps));
            }
        }
        if reset {
            (self.scale, self.offset) = (1.0, Vec2::ZERO);
        }

        // the picture: whole when it has come, its thumbnail until then
        let is_picture = file.mime.starts_with("image/");
        // stream mode: the blurred thumbnail stands for the file, which is neither fetched nor played
        let veiled = !self.plain && crate::stream::Scope::Files.blurred(file.id);
        if is_picture && !veiled {
            self.want_full(file.id, staged(&file), &ctx);
        }
        // a video or a sound file plays, where the app was built to
        #[cfg_attr(not(feature = "video"), allow(unused_mut))]
        let mut played_words: Option<String> = None;
        let playable = !veiled && cfg!(feature = "video") && (file.mime.starts_with("video/") || file.mime.starts_with("audio/"));
        #[cfg(feature = "video")]
        let moving = if playable {
            // decoded no larger than the stage is, in pixels
            let scale = ctx.pixels_per_point();
            self.play(&file, [(stage.width() * scale) as u32, (stage.height() * scale) as u32], &ctx, &mut played_words)
        } else {
            self.playing = None;
            None
        };
        #[cfg(not(feature = "video"))]
        let moving: Option<egui::TextureHandle> = None;
        let full = self.fulls.get(&file.id);
        // of an animated picture, the frame on show
        let mut nth = None;
        let texture = match full {
            _ if veiled => thumb(file.id),
            _ if moving.is_some() => moving,
            Some(Full::Staged(texture)) => Some(texture.clone()),
            Some(Full::Ready(frames)) => {
                let (at, wait) = frame_at(frames, ctx.input(|i| i.time));
                let texture = &frames[at].0;
                nth = (frames.len() > 1).then_some(at);
                if let Some(wait) = wait {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f32(wait));
                }
                Some(texture.clone())
            }
            _ => thumb(file.id),
        };
        let staged = painter.with_clip_rect(stage.intersect(rect));
        if let Some(texture) = &texture {
            let pixels = texture.resolution_vec2();
            if pixels.x > 0.0 && pixels.y > 0.0 {
                // object-fit: contain, then the zoom and the drag
                let fit = (stage.width() / pixels.x).min(stage.height() / pixels.y);
                let shown = Rect::from_center_size(stage.center() + self.offset, pixels * fit * self.scale);
                // only what is on the stage is drawn, so its top corners can be
                // rounded where they reach the viewer's
                let seen = shown.intersect(stage);
                if seen.is_positive() {
                    let uv = Rect::from_min_max(((seen.min - shown.min) / shown.size()).to_pos2(), ((seen.max - shown.min) / shown.size()).to_pos2());
                    let round = |dx: f32, dy: f32| (RADIUS - dx.max(dy)).clamp(0.0, RADIUS) as u8;
                    let top = seen.top() - stage.top();
                    let corners = egui::CornerRadius { nw: round(seen.left() - stage.left(), top), ne: round(stage.right() - seen.right(), top), sw: 0, se: 0 };
                    staged.add(egui::epaint::RectShape::filled(seen, corners, egui::Color32::WHITE).with_texture(texture.id(), uv));
                }
            }
        }
        let words = match full {
            _ if veiled => None,
            _ if playable => played_words,
            Some(Full::Failed(e)) => Some(format!("could not show this file: {e}")),
            _ if !is_picture => Some(format!("{} files do not play here yet: \u{201c}open in player\u{201d} plays this one outside the app", file.mime_name)),
            _ => None,
        };
        if let Some(words) = words {
            let g = text::line(&ctx, &words, BODY, 500.0, egui::Color32::WHITE, text::NORMAL);
            let at = stage.center() - g.size() / 2.0;
            staged.rect_filled(Rect::from_min_size(at, g.size()).expand2(vec2(12.0, 6.0)), 8.0, kit::tokens::rgba(0, 0, 0, 0.6));
            staged.galley(at, g, egui::Color32::WHITE);
        }

        #[cfg(feature = "video")]
        if let Some((_, player)) = &self.playing {
            player_controls(ui, stage, player);
        }

        // .viewer-bar: 12px medium in the soft text colour, 12px apart
        let bar = Rect::from_min_max(pos2(rect.left(), stage.bottom()), rect.max);
        let r_ = RADIUS as u8;
        painter.rect_filled(bar, egui::CornerRadius { nw: 0, ne: 0, sw: r_, se: r_ }, t.card);
        painter.hline(bar.x_range(), bar.top() + 0.5, egui::Stroke::new(1.0, t.line));
        ui.scope_builder(UiBuilder::new().max_rect(bar.shrink2(vec2(14.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            kit::say(ui, &format!("{} / {}", commas(self.index as u64 + 1), commas(total.max(files.len() as u64))), SMALL, 500.0, t.text_soft);
            let mut about = file.mime_name.clone();
            if let (Some(w), Some(h)) = (file.width, file.height) {
                about += &format!(" \u{b7} {w}\u{d7}{h}");
            }
            about += &format!(" \u{b7} {} \u{b7} {}", size_words(file.size), if file.inbox { "inbox" } else { "archived" });
            if self.scale != 1.0 {
                about += &format!(" \u{b7} {}%", (self.scale * 100.0).round());
            }
            kit::say(ui, &about, SMALL, 500.0, t.text_soft);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                events.close |= ui.add(Button::new("back (Esc)").small()).clicked();
                if manage {
                    events.trash |= ui.add(Button::new("trash (Del)").small().danger()).clicked();
                    events.archive |= ui.add(Button::new(if file.inbox { "archive (F7)" } else { "to inbox (F7)" }).small()).clicked();
                }
                if !is_picture {
                    outside |= ui.add(Button::new("open in player").small().primary()).clicked();
                }
                if ui.available_width() > 380.0 {
                    let moves = if files.len() > 1 { " \u{b7} wheel moves" } else { "" };
                    kit::say(ui, &format!("double-click closes \u{b7} ctrl+wheel zooms \u{b7} drag pans{moves}"), SMALL, 500.0, t.muted);
                }
            });
        });

        // a right click or Ctrl+C: the picture onto the clipboard, or of one
        // that moves the frame on show, or the whole of it
        #[cfg(feature = "video")]
        let player = self.playing.as_ref().filter(|p| p.0 == file.id && file.mime.starts_with("video/")).map(|p| &p.1);
        #[cfg(feature = "video")]
        let plays = player.is_some() || nth.is_some();
        #[cfg(not(feature = "video"))]
        let plays = nth.is_some();
        let chosen = crate::clip::menu(&r, copy_menu_id(), &crate::clip::file_lines(&file, plays));
        if let Some(take) = chosen.or_else(|| crate::clip::asked(&ctx).filter(|_| keys)) {
            let nth = nth.map(crate::clip::Frame::Nth);
            #[cfg(feature = "video")]
            let frame = player.and_then(|p| p.frame()).map(crate::clip::Frame::Pixels).or(nth);
            #[cfg(not(feature = "video"))]
            let frame = nth;
            crate::clip::file(&ctx, &self.client, &file, take, frame);
        }
        if outside {
            self.open_outside(&file, &ctx);
        }
        if let Some(to) = go {
            let to = to.min(last);
            if to != self.index {
                self.forward = to > self.index;
                (self.index, self.scale, self.offset) = (to, 1.0, Vec2::ZERO);
            }
        }
        self.cache_around(files, &ctx);
        events
    }
}

fn copy_menu_id() -> Id {
    Id::unique("hyrust-viewer-copy")
}

/// About how much a picture takes once decoded: four bytes a pixel, for
/// every frame of an animated one (up to what one may take).
fn decoded_bytes(file: &FileSummary) -> u64 {
    let pixels = match (file.width, file.height) {
        (Some(w), Some(h)) => u64::from(w) * u64::from(h),
        // not known: guess a large picture
        _ => 4000 * 3000,
    };
    (pixels * 4 * u64::from(file.num_frames.unwrap_or(1).max(1))).min(FRAMES_BUDGET as u64)
}

/// Where files fetched for the computer's own player are kept.
fn opened_folder() -> std::path::PathBuf {
    std::env::temp_dir().join("hyrust-app-opened")
}

/// Fetch a file whole into that folder, if it is not there already, and
/// say where it is.
fn fetch_opened(client: &Client, id: u32, name: &str) -> Result<std::path::PathBuf, String> {
    let folder = opened_folder();
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let path = folder.join(name);
    if !path.exists() {
        // under another name until it is whole
        let part = folder.join(format!("{name}.part"));
        let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        client.content(id, &mut out).map_err(|e| e.to_string())?;
        drop(out);
        std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
    }
    Ok(path)
}

/// The player's controls, over the foot of the stage: play or pause,
/// where it is of how long, a bar to move along the file, the volume.
#[cfg(feature = "video")]
pub fn player_controls(ui: &mut Ui, stage: Rect, player: &crate::video::Player) {
    use crate::video::clock_words;
    let strip = Rect::from_min_max(pos2(stage.left() + 12.0, stage.bottom() - 50.0), pos2(stage.right() - 12.0, stage.bottom() - 10.0));
    ui.painter().rect_filled(strip, 12.0, kit::tokens::rgba(0, 0, 0, 0.65));
    ui.scope_builder(UiBuilder::new().max_rect(strip.shrink2(vec2(12.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        if ui.add(Button::new(if player.paused() { "play" } else { "pause" }).small().width(58.0)).clicked() {
            player.set_paused(!player.paused());
        }
        let (at, long) = player.times();
        // while the bar is held, where it is held is shown, and the file is
        // moved to once, when it is let go: moving on every frame of a drag
        // played the same moment of sound over and over
        let held_id = Id::unique("hyrust-player-held");
        let held: Option<f32> = ui.data(|d| d.get_temp(held_id));
        let at = held.map_or(at, f64::from);
        let times = if long > 0.0 { format!("{} / {}", clock_words(at.min(long)), clock_words(long)) } else { clock_words(at) };
        kit::say(ui, &times, SMALL, 500.0, egui::Color32::WHITE);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // one volume for everything played, kept with the settings
            let mut volume = crate::video::volume();
            if kit::slider(ui, &mut volume, 0.0..=1.0, Some(80.0)).changed() {
                crate::video::set_volume(volume);
            }
            kit::say(ui, "volume", SMALL, 500.0, egui::Color32::from_gray(190));
            if long > 0.0 {
                let mut to = at.min(long) as f32;
                let room = (ui.available_width() - 6.0).max(40.0);
                let bar = kit::slider(ui, &mut to, 0.0..=long as f32, Some(room));
                if bar.is_pointer_button_down_on() {
                    ui.data_mut(|d| d.insert_temp(held_id, to));
                } else if let Some(to) = held {
                    ui.data_mut(|d| d.remove::<f32>(held_id));
                    player.seek(f64::from(to));
                }
            }
        });
    });
}

/// Forget the files fetched for the player in an earlier run. One still
/// open in a player stays; nothing else is touched.
pub fn clear_opened() {
    let Ok(entries) = std::fs::read_dir(opened_folder()) else { return };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Which frame of an animated picture shows at `time`, and how long until
/// the next; a still's only frame and no wait.
fn frame_at<T>(frames: &[(T, f32)], time: f64) -> (usize, Option<f32>) {
    let total: f32 = frames.iter().map(|f| f.1).sum();
    if frames.len() < 2 || total <= 0.0 {
        return (0, None);
    }
    let mut at = (time % total as f64) as f32;
    for (n, (_, length)) in frames.iter().enumerate() {
        if at < *length {
            return (n, Some(length - at));
        }
        at -= length;
    }
    (0, Some(0.0))
}

/// The frames of an animated GIF, PNG or WebP, in their own size; none for
/// a still.
pub fn animation(bytes: &[u8]) -> Option<image::Frames<'_>> {
    use image::AnimationDecoder;
    let cursor = std::io::Cursor::new(bytes);
    match image::guess_format(bytes) {
        Ok(image::ImageFormat::Gif) => image::codecs::gif::GifDecoder::new(cursor).ok().map(|d| d.into_frames()),
        Ok(image::ImageFormat::WebP) => image::codecs::webp::WebPDecoder::new(cursor).ok().filter(|d| d.has_animation()).map(|d| d.into_frames()),
        Ok(image::ImageFormat::Png) => image::codecs::png::PngDecoder::new(cursor).ok().filter(|d| d.is_apng().unwrap_or(false)).and_then(|d| d.apng().ok()).map(|d| d.into_frames()),
        _ => None,
    }
}

/// A picture's bytes as frames to draw: every frame of an animated GIF,
/// PNG or WebP with how long it shows, or the one of a still. Frames
/// larger than a texture may be (`most` a side) are made smaller.
pub fn decode_full(bytes: &[u8], most: u32) -> Result<Vec<(egui::ColorImage, f32)>, String> {
    let fit = |picture: image::RgbaImage| {
        let picture = if picture.width() > most || picture.height() > most { image::DynamicImage::ImageRgba8(picture).resize(most, most, image::imageops::FilterType::Triangle).to_rgba8() } else { picture };
        egui::ColorImage::from_rgba_unmultiplied([picture.width() as usize, picture.height() as usize], picture.as_raw())
    };
    let mut out = Vec::new();
    if let Some(frames) = animation(bytes) {
        let mut used = 0;
        for frame in frames {
            let Ok(frame) = frame else { break };
            let (n, d) = frame.delay().numer_denom_ms();
            let ms = if d == 0 { 0.0 } else { n as f32 / d as f32 };
            // as browsers do: a frame said to last next to no time lasts a tenth of a second
            let seconds = if ms < 20.0 { 0.1 } else { ms / 1000.0 };
            let image = fit(frame.into_buffer());
            used += image.pixels().len() * 4;
            out.push((image, seconds));
            if used > FRAMES_BUDGET {
                break;
            }
        }
    }
    if out.is_empty() {
        out.push((fit(image::load_from_memory(bytes).map_err(|e| e.to_string())?.to_rgba8()), 0.0));
    }
    Ok(out)
}

