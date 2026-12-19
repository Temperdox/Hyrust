//! A game or story opened in the booru, with the post's tags beside it: a
//! game as Nexus shows it (its banner, cover and Play), a story as Vellum
//! reads it (its page and the bar along its foot), in the booru's colours.
//! The booru is where things are looked at, played and read; changing them
//! is Nexus's and Vellum's (the owner, 2026-12-17).
//!
//! What is shown comes from the booru, so anyone who may see the post sees
//! it. Playing and downloading a game, and keeping the place in a story,
//! go through the same server's management API, and are there only for
//! someone it lets in.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Context, Id, Rect, Sense, Stroke, TextureHandle, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{Game, ReaderLook, Story, StoryBody, StoryChapter, StoryProgress, StoryToRead};
use hyrust_client::Client;
use hyrust_client::booru::{Booru, Post, PostChapter, PostItem, item_picture_key};

use crate::keys::{note, wrapped};
use crate::kit::text::{BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::Tokens;
use crate::kit::{self, Button};
use crate::nexus::{self, NoFiles, PlayPress};
use crate::nexus_local as local;
use crate::search::commas;
use crate::stream::Scope;
use crate::vellum;

/// The room between the page's edge and what is on it.
const EDGE: f32 = 24.0;
const LOADING_AT_ONCE: usize = 6;

enum Msg {
    /// A picture by its name, and its stream-mode veil.
    Picture(String, Option<(egui::ColorImage, egui::ColorImage)>),
    /// The game as the library has it, and whether its folder is there.
    Game(u32, Option<(Box<Game>, bool)>),
    /// The story as the library has it (where this person may ask), with
    /// the chapter it opens at and its text.
    Story(u32, Option<Box<StoryToRead>>, usize, Result<PostChapter, String>),
    Chapter(u32, usize, Result<PostChapter, String>),
    Author(u32, Option<egui::ColorImage>),
}

/// A story being read.
struct Reading {
    story: Story,
    /// The library gave the story: its place can be kept.
    kept: bool,
    /// The look Vellum gives it.
    look: ReaderLook,
    at: usize,
    title: String,
    error: Option<String>,
    /// None while the chapter is on its way.
    blocks: Option<Vec<vellum::Block>>,
    laid: vellum::Laid,
    scroll_to: Option<u32>,
    reading: u32,
    moved_at: Option<Instant>,
    fresh: bool,
    to_foot: bool,
    chapters_open: bool,
    author: Option<TextureHandle>,
}

pub struct ItemView {
    booru: Booru,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    /// The same server's management API, by its address and credential.
    manager: Option<(String, Client)>,
    post: u32,
    game: Option<(Box<Game>, bool)>,
    /// The game is being installed or played: read again once it is not.
    busy: bool,
    error: Option<String>,
    /// Pictures and their veils, by name; None for one that would not come.
    pictures: HashMap<String, Option<(TextureHandle, TextureHandle)>>,
    loading: HashSet<String>,
    veil_seen: u64,
    /// The screenshot open over the window.
    viewing: Option<usize>,
    reading: Option<Reading>,
    drawer: bool,
}

/// What was asked for in the view.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Asked {
    /// The heart.
    pub favourite: bool,
    /// The reader's look was changed.
    pub look: bool,
}

/// A post's story as Vellum's own pieces take one.
fn story_of(item: &PostItem, sources: &[String]) -> Story {
    Story {
        id: item.id,
        site: item.site.clone(),
        source_url: sources.first().cloned().unwrap_or_default(),
        title: item.title.clone(),
        author: item.by.clone(),
        author_url: item.by_url.clone(),
        description: if item.description.trim().is_empty() { item.summary.clone() } else { item.description.clone() },
        score: item.score,
        rating: item.rating.clone(),
        words: item.words,
        chapters: item.chapter_titles.iter().map(|c| StoryChapter { title: c.clone(), ..Default::default() }).collect(),
        ..Default::default()
    }
}

/// Where the library's copy of a story was left: the chapter, the paragraph.
fn place_of(story: &Story) -> (usize, u32) {
    let Some(p) = &story.progress else { return (0, 0) };
    story.chapters.iter().position(|c| c.id == p.chapter).map_or((0, 0), |at| (at, p.para))
}

impl ItemView {
    pub fn new(booru: Booru) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            booru,
            tx,
            rx,
            manager: None,
            post: 0,
            game: None,
            busy: false,
            error: None,
            pictures: HashMap::new(),
            loading: HashSet::new(),
            veil_seen: Scope::Booru.epochs().1,
            viewing: None,
            reading: None,
            drawer: false,
        }
    }

    /// The management API of the server this booru is, if it is known:
    /// `open` when the management view is connected to it already.
    pub fn set_manager(&mut self, address: &str, credential: &str, open: Option<&Client>) {
        let key = if address.trim().is_empty() { String::new() } else { format!("{address}\n{credential}\n{}", open.is_some()) };
        if self.manager.as_ref().map_or("", |m| m.0.as_str()) == key {
            return;
        }
        self.manager = (!key.is_empty())
            .then(|| open.cloned().or_else(|| Client::new(address, (!credential.is_empty()).then_some(credential)).ok()))
            .flatten()
            .map(|c| (key, c));
        // what is open is asked for again through it
        self.post = 0;
    }

    /// A screenshot is over the window: the keys are its own.
    pub fn over_all(&self) -> bool {
        self.viewing.is_some()
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Booru, Option<&Client>) -> Option<Msg> + Send + 'static) {
        let (booru, manager, tx, ctx) = (self.booru.clone(), self.manager.as_ref().map(|m| m.1.clone()), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Some(msg) = work(&booru, manager.as_ref()) {
                let _ = tx.send(msg);
                ctx.request_repaint();
            }
        });
    }

    fn read_game(&self, ctx: &Context, post: u32, id: u64, title: String) {
        self.run(ctx, move |_, manager| {
            let found = manager.and_then(|m| {
                // the same game, not another library's of the same number
                let game = m.game(id).ok().filter(|g| g.title == title)?;
                let there = !game.folder.trim().is_empty() && m.game_place(id).map_or(true, |p| p.exists);
                Some((Box::new(game), there))
            });
            Some(Msg::Game(post, found))
        });
    }

    fn open(&mut self, ctx: &Context, post: &Post, item: &PostItem, sources: &[String]) {
        (self.post, self.game, self.busy, self.error, self.viewing, self.reading) = (post.id, None, false, None, None, None);
        let (id, item_id, title) = (post.id, item.id, item.title.clone());
        if item.kind != "story" {
            return self.read_game(ctx, id, item_id, title);
        }
        self.reading = Some(Reading {
            story: story_of(item, sources),
            kept: false,
            look: ReaderLook::standard(),
            at: 0,
            title: String::new(),
            error: None,
            blocks: None,
            laid: None,
            scroll_to: None,
            reading: 0,
            moved_at: None,
            fresh: true,
            to_foot: false,
            chapters_open: false,
            author: None,
        });
        self.run(ctx, move |b, manager| {
            let kept = manager.and_then(|m| m.story(item_id).ok()).filter(|s| s.story.title == title);
            let at = kept.as_ref().map_or(0, |s| place_of(&s.story).0);
            Some(Msg::Story(id, kept.map(Box::new), at, b.story_chapter(id, at).map_err(|e| e.to_string())))
        });
        self.run(ctx, move |b, _| Some(Msg::Author(id, b.story_author_image(id).ok().and_then(|bytes| crate::search::decode(&bytes)))));
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Picture(name, got) => {
                    self.loading.remove(&name);
                    let load = |image: egui::ColorImage, veil: bool| ctx.load_texture(format!("booru-item-{veil}-{name}"), image, egui::TextureOptions::LINEAR);
                    let kept = got.map(|(image, veil)| (load(image, false), load(veil, true)));
                    self.pictures.insert(name, kept);
                }
                Msg::Game(post, found) if post == self.post => self.game = found,
                Msg::Story(post, kept, at, text) if post == self.post => {
                    if let Some(r) = &mut self.reading {
                        if let Some(k) = kept {
                            let (_, para) = place_of(&k.story);
                            (r.look, r.story, r.kept, r.at, r.reading) = (k.look, k.story, true, at, para);
                            r.scroll_to = (para > 0).then_some(para);
                        }
                        r.take(text);
                    }
                }
                Msg::Chapter(post, at, text) if post == self.post => {
                    if let Some(r) = self.reading.as_mut().filter(|r| r.at == at) {
                        r.take(text);
                    }
                }
                Msg::Author(post, Some(image)) if post == self.post => {
                    if let Some(r) = &mut self.reading {
                        let image = if Scope::Booru.blurred(post) { Scope::Booru.veil(&image) } else { image };
                        r.author = Some(ctx.load_texture(format!("booru-author-{post}"), image, egui::TextureOptions::LINEAR));
                    }
                }
                // a post left before it came
                _ => {}
            }
        }
    }

    fn picture(&mut self, ctx: &Context, name: &str, veiled: bool) -> Option<(egui::TextureId, egui::Vec2)> {
        if name.is_empty() || name.contains("://") {
            return None;
        }
        if let Some(got) = self.pictures.get(name) {
            return got.as_ref().map(|(clear, veil)| if veiled { veil } else { clear }).map(|t| (t.id(), t.resolution_vec2()));
        }
        if self.loading.len() < LOADING_AT_ONCE && self.loading.insert(name.to_string()) {
            let (key, name) = (item_picture_key(self.post, name), name.to_string());
            self.run(ctx, move |b, _| {
                let image = b.file(&key).ok().and_then(|bytes| crate::search::decode(&bytes));
                let both = image.map(|i| {
                    let veil = Scope::Booru.veil(&i);
                    (i, veil)
                });
                Some(Msg::Picture(name, both))
            });
        } else {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        None
    }

    /// The post's game or story in `rect`. `look` is how stories read here,
    /// over the look Vellum gives them.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(&mut self, ui: &mut Ui, rect: Rect, t: &Tokens, post: &Post, sources: &[String], favourite: bool, look: &mut ReaderLook) -> Asked {
        let ctx = ui.ctx().clone();
        let Some(item) = post.item.as_deref() else { return Asked::default() };
        self.poll(&ctx);
        let veil = Scope::Booru.epochs().1;
        if veil != self.veil_seen {
            // blurred copies are made again at the new strength
            self.veil_seen = veil;
            self.pictures.clear();
        }
        if self.post != post.id {
            self.open(&ctx, post, item, sources);
        }
        let mut ui = ui.new_child(UiBuilder::new().max_rect(rect).id_salt(("booru-item", post.id)));
        ui.shrink_clip_rect(rect);
        let asked = if item.kind == "story" {
            self.story_ui(&mut ui, rect, t, post.id, favourite, look)
        } else {
            self.game_ui(&mut ui, rect, t, post.id, item, sources, favourite)
        };
        // the corners stay round whatever is drawn in them: the card it
        // lies on, painted back over each
        ui.painter().rect_stroke(rect, kit::paint::corner(12.0), Stroke::new(7.0, t.card), egui::StrokeKind::Outside);
        asked
    }

    // ------------------------------------------------------------ a game

    #[allow(clippy::too_many_arguments)]
    fn game_ui(&mut self, ui: &mut Ui, rect: Rect, t: &Tokens, post: u32, item: &PostItem, sources: &[String], favourite: bool) -> Asked {
        let ctx = ui.ctx().clone();
        let blurred = Scope::Booru.blurred(post);
        let mut asked = Asked::default();
        // installed, removed or played since: its page says so
        let busy = local::busy_with(item.id) || local::playing(item.id).is_some() || local::updating(item.id).is_some();
        if self.busy && !busy {
            self.read_game(&ctx, post, item.id, item.title.clone());
        }
        self.busy = busy;
        for (id, title, why) in local::take_not_started() {
            self.error = Some(if id == item.id || Scope::Booru.mode().on() { why } else { format!("{title}: {why}") });
        }
        ui.painter().rect_filled(rect, 12.0, t.canvas);
        // the banner runs under the scroll bar, to the edge
        let page = ui.painter().clone();
        kit::scroll::page(ui, ("booru-game", post), |ui| {
            let full = ui.available_width();
            let hero_h = (full * 0.26).clamp(150.0, 300.0).round();
            let (hero, _) = ui.allocate_exact_size(vec2(full, hero_h), Sense::hover());
            let cover_w = if full >= 900.0 { 176.0 } else { 124.0 };
            let cover_h = (cover_w * 4.0 / 3.0_f32).round();
            let cover = Rect::from_min_size(pos2(hero.left() + EDGE, hero.bottom() - (cover_h * 0.62).round()), vec2(cover_w, cover_h));
            let below = (cover.bottom() - hero.bottom()).max(nexus::PLAY_H + 10.0) + 22.0;
            ui.allocate_exact_size(vec2(full, below), Sense::hover());
            // the banner, giving way to the page
            let painter = ui.painter_at(hero.union(cover).expand(24.0));
            let wide = Rect::from_x_y_ranges(rect.x_range(), hero.y_range());
            let banner = std::iter::once(&item.banner).chain(&item.screenshots).chain(std::iter::once(&item.cover)).find(|n| !n.is_empty()).cloned();
            match banner.and_then(|n| self.picture(&ctx, &n, blurred)) {
                Some(p) => nexus::fill_cropped(&page, wide, p, 0.3),
                None => kit::paint::gradient(&page, wide, 0.0, 135.0, t.grad.0.gamma_multiply(0.55), t.card),
            }
            nexus::fade(&page, Rect::from_min_max(pos2(wide.left(), wide.top() + wide.height() * 0.35), wide.max), Color32::TRANSPARENT, t.canvas);
            let dark = t.mode == kit::Mode::Dark;
            if favourite {
                kit::paint::shimmer_glow(&painter, cover, 14.0, 24.0, 0.90, post as f32, dark);
            } else {
                kit::paint::shadow(&painter, cover, 14.0, t.shadow_pop);
            }
            let picture = self.picture(&ctx, &item.cover, blurred);
            kit::thumb_cell(&mut ui.new_child(UiBuilder::new().max_rect(cover)), cover.size(), kit::Cell { picture, inbox: false, selected: false, banner: None, duration: None, crop: true, note: None });
            if picture.is_none() {
                let (title, by) = if blurred { ("", "") } else { (item.title.as_str(), item.by.as_str()) };
                nexus::paint_placeholder_cover(&painter, &ctx, t, cover.shrink(2.0), title, by);
            }
            if favourite {
                kit::paint::shimmer_border(&painter, cover.shrink(1.0), 13.5, 2.0, 0.95, post as f32, dark);
            }
            // the title and who made it, on the banner's foot
            let left = cover.right() + 22.0;
            let room = (hero.right() - EDGE - left).max(100.0);
            let title = kit::text::wrapped(&ctx, &item.title, 28.0, BOLD, t.text, 1.15, room);
            let engine = if item.engine.is_empty() { String::new() } else { nexus::pretty_engine(&item.engine) };
            let by = [item.by.clone(), engine].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{b7} ");
            let by = kit::text::clipped(&ctx, &by, 13.5, SEMIBOLD, t.text_soft, 1.3, room, 1);
            let top = hero.bottom() - 12.0 - by.size().y - 4.0 - title.size().y;
            if !blurred {
                painter.galley(pos2(left, top + 1.5), kit::text::wrapped(&ctx, &item.title, 28.0, BOLD, Color32::from_black_alpha(140), 1.15, room), Color32::BLACK);
            }
            let by_y = top + title.size().y + 4.0;
            kit::text::put(&painter, pos2(left, top), title, t.text, blurred);
            kit::text::put(&painter, pos2(left, by_y), by, t.text_soft, blurred);
            // Play, the heart, and what has been done with it
            let row = Rect::from_min_max(pos2(left, hero.bottom() + 6.0), pos2(hero.right() - EDGE, hero.bottom() + 6.0 + nexus::PLAY_H));
            let mut row_ui = ui.new_child(UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(Align::Center)));
            asked.favourite = self.play_row(&mut row_ui, &ctx, t, item, sources, favourite, blurred);
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(EDGE as i8, 0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 14.0;
                if let Some(e) = &self.error {
                    wrapped(ui, if blurred { "Something went wrong: turn stream mode off to read what." } else { e }, 12.5, t.danger);
                }
                let words = if item.description.trim().is_empty() { &item.summary } else { &item.description };
                if blurred {
                    kit::card(ui, 16.0, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        kit::say(ui, "This game is blurred", 14.0, BOLD, t.text);
                        note(ui, "Its title and description are not shown while stream mode blurs it.", t);
                    });
                } else if !words.trim().is_empty() {
                    kit::card(ui, 16.0, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        kit::say(ui, "Description", 14.0, BOLD, t.text);
                        wrapped(ui, words.trim(), 13.0, t.text_soft);
                    });
                }
                self.gallery(ui, &ctx, t, item, blurred);
                ui.add_space(48.0);
            });
        });
        if let Some(at) = self.viewing {
            // the screenshot over the window: a right click or Ctrl+C copies it
            let menu = Id::unique("booru-shot-copy");
            if let Some(place) = ctx.input(|i| i.pointer.secondary_clicked().then(|| i.pointer.interact_pos()).flatten()) {
                kit::open_menu(&ctx, menu, place);
            }
            let chosen = kit::context_menu(&ctx, menu, &[kit::MenuSection { title: None, items: vec![kit::MenuItem::new("copy image")] }]).is_some();
            if (chosen || crate::clip::asked(&ctx).is_some())
                && let Some(name) = item.screenshots.get(at)
            {
                crate::clip::item_picture(&ctx, &self.booru, item_picture_key(post, name));
            }
            self.viewing = item.screenshots.get(at).cloned().and_then(|name| {
                let picture = self.picture(&ctx, &name, blurred);
                nexus::paint_gallery_lightbox(&ctx, t, Id::unique("booru-game-shots"), if blurred { "" } else { &item.title }, picture, at, item.screenshots.len())
            });
        }
        asked
    }

    /// Play, the heart and the numbers. Gives whether the heart was pressed.
    #[allow(clippy::too_many_arguments)]
    fn play_row(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, item: &PostItem, sources: &[String], favourite: bool, blurred: bool) -> bool {
        ui.spacing_mut().item_spacing.x = 22.0;
        if let (Some((game, there)), Some((_, client))) = (&self.game, &self.manager) {
            let none = NoFiles { label: "NO FILES YET", icon: &kit::icon::DOWNLOAD, hint: "The library has this game's page, but not its files: add them in Nexus", enabled: false };
            if let (_, PlayPress::Failed(e)) = nexus::play_or_get(ui, ctx, t, client, game, *there, &none) {
                self.error = Some(e);
            }
        } else if let Some(url) = sources.first().filter(|_| !blurred) {
            // the library is not this person's to play from: where it is got
            let site = if item.site.is_empty() { "ITS SITE".to_string() } else { item.site.to_uppercase() };
            if nexus::big_button(ui, t, &format!("GET IT FROM {site}"), &kit::icon::EXTERNAL, true, None, false).on_hover_text(url).clicked() {
                ctx.open_url(egui::OpenUrl::new_tab(url));
            }
        }
        let heart = nexus::hero_fav_button(ui, t, favourite, self.post as f32).clicked();
        // the numbers where they fit
        if ui.available_width() < 330.0 || self.game.is_none() && item.version.is_empty() {
            return heart;
        }
        nexus::stat_divider(ui, t);
        if let Some((game, _)) = &self.game {
            nexus::stat(ui, t, "LAST PLAYED", &game.last_played_ms.map_or("Never".to_string(), nexus::day));
            nexus::stat(ui, t, "PLAY TIME", &nexus::hours(game.play_seconds));
            if !game.your_version.is_empty() {
                nexus::stat(ui, t, "INSTALLED", &game.your_version);
            }
        }
        if !item.version.is_empty() {
            nexus::stat(ui, t, "LATEST", &item.version);
        }
        heart
    }

    fn gallery(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, item: &PostItem, blurred: bool) {
        if item.screenshots.is_empty() {
            return;
        }
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "Gallery", 14.0, BOLD, t.text);
            // as many across as fit at 220 or wider, filling the row
            let (gap, width) = (10.0, ui.available_width());
            let across = ((width + gap) / (220.0 + gap)).floor().max(1.0);
            let w = ((width - (across - 1.0) * gap) / across).floor();
            let size = vec2(w, (w * 9.0 / 16.0).round());
            for (row, names) in item.screenshots.chunks(across as usize).enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (i, name) in names.iter().enumerate() {
                        let seen = ui.is_rect_visible(Rect::from_min_size(ui.cursor().min, size));
                        let picture = if seen { self.picture(ctx, name, blurred) } else { None };
                        let r = kit::thumb_cell(ui, size, kit::Cell { picture, inbox: false, selected: false, banner: None, duration: None, crop: true, note: None });
                        if r.hovered() {
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if r.clicked() {
                            self.viewing = Some(row * across as usize + i);
                        }
                        if crate::clip::menu(&r, r.id.with("copy"), &[(crate::clip::Take::Still, "copy image".to_string())]).is_some() {
                            crate::clip::item_picture(ctx, &self.booru, item_picture_key(self.post, name));
                        }
                    }
                });
            }
        });
    }

    // ------------------------------------------------------------ a story

    fn story_ui(&mut self, ui: &mut Ui, area: Rect, t: &Tokens, post: u32, favourite: bool, own: &mut ReaderLook) -> Asked {
        let ctx = ui.ctx().clone();
        vellum::install_fonts(&ctx);
        let mut asked = Asked::default();
        let Some(mut r) = self.reading.take() else { return asked };
        let blurred = Scope::Booru.blurred(post);
        let look = r.look.clone().under(own);
        let (ground, ink, quiet) = vellum::page_colours(look.theme.as_deref().unwrap_or("midnight"));
        ui.painter().rect_filled(area, 12.0, ground);
        let mut go_to: Option<usize> = None;
        let chapters = r.story.chapters.len().max(1);
        let head = Rect::from_min_size(area.min, vec2(area.width(), 48.0));
        ui.scope_builder(UiBuilder::new().max_rect(head.shrink2(vec2(16.0, 7.0))), |ui| {
            ui.horizontal_centered(|ui| {
                let place = if chapters > 1 { format!("Chapter {} of {chapters}", r.at + 1) } else { format!("{} words", commas(r.story.words)) };
                kit::say(ui, &place, 12.5, SEMIBOLD, quiet);
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    if ui.add(Button::new("Aa").small().on(self.drawer)).on_hover_text("How it reads").clicked() {
                        self.drawer = !self.drawer;
                    }
                    if chapters > 1 {
                        let names: Vec<String> = r.story.chapters.iter().enumerate().map(|(i, c)| if c.title.trim().is_empty() || blurred { format!("Chapter {}", i + 1) } else { c.title.clone() }).collect();
                        let names: Vec<&str> = names.iter().map(String::as_str).collect();
                        let mut at = r.at;
                        if kit::select(ui, "booru-story-chapter", &mut at, &names, 220.0) {
                            go_to = Some(at);
                        }
                    }
                });
            });
        });
        ui.painter().line_segment([head.left_bottom(), head.right_bottom()], Stroke::new(1.0, quiet.gamma_multiply(0.25)));
        let body = Rect::from_min_max(head.left_bottom(), area.max);
        let size = look.font_size.unwrap_or(18.0);
        let column = (look.width.unwrap_or(68) as f32 * size * 0.5).min(body.width() - 48.0).max(200.0);
        let mut bar_at: Option<f32> = None;
        // the story's foot has its own ground, under the scroll bar too
        let foot = ui.painter().add(egui::Shape::Noop);
        let mut ended = false;
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
            let scroll = egui::ScrollArea::vertical().id_salt(("booru-reader", post, r.at)).auto_shrink(false);
            let scroll = if std::mem::take(&mut r.fresh) && r.scroll_to.is_none() { scroll.vertical_scroll_offset(0.0) } else { scroll };
            kit::scroll::area(ui, scroll, |ui| {
                let left = ui.max_rect().center().x - column / 2.0;
                ui.add_space(32.0);
                if let Some(e) = &r.error {
                    ui.vertical_centered(|ui| wrapped(ui, e, 13.0, t.danger));
                    return;
                }
                let Some(blocks) = &r.blocks else {
                    ui.add_space(40.0);
                    ui.vertical_centered(|ui| kit::say(ui, "Opening\u{2026}", 14.0, REGULAR, quiet));
                    return;
                };
                if chapters > 1 && !r.title.trim().is_empty() && !vellum::says_itself(blocks, &r.title) {
                    let g = kit::text::wrapped(&ctx, &r.title, size * 1.2, SEMIBOLD, quiet, 1.3, column);
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + size), Sense::hover());
                    kit::text::put(ui.painter(), pos2(left, rect.top()), g, quiet, blurred);
                }
                let top = vellum::paint_blocks(ui, blocks, &mut r.laid, &look, (left, column), (ink, quiet), blurred, &mut r.scroll_to);
                if let Some(p) = top.filter(|p| *p != r.reading) {
                    (r.reading, r.moved_at) = (p, Some(Instant::now()));
                }
                let last = r.at + 1 >= chapters;
                ui.add_space(30.0);
                if last {
                    ui.vertical_centered(|ui| ui.label(egui::RichText::new("\u{2766}").font(vellum::fleuron_font(22.0)).color(quiet)));
                }
                ui.add_space(40.0);
                // the bar rests here, over the story's foot
                let (flow, _) = ui.allocate_exact_size(vec2(ui.available_width(), vellum::BAR_H), Sense::hover());
                if std::mem::take(&mut r.to_foot) {
                    ui.scroll_to_rect(flow, Some(Align::TOP));
                }
                bar_at = Some(flow.top());
                ended = last && ui.is_rect_visible(flow);
                let across = ui.max_rect();
                let w = (across.width() - 64.0).clamp(200.0, 1050.0);
                ui.add_space(36.0);
                let room = Rect::from_min_max(pos2(across.center().x - w / 2.0, ui.cursor().top()), pos2(across.center().x + w / 2.0, ui.cursor().top() + 10.0));
                ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
                    ui.set_width(w);
                    ui.spacing_mut().item_spacing.y = 25.0;
                    vellum::story_about(ui, t, w, &r.story, r.at, &mut r.chapters_open, blurred, false, &mut go_to);
                });
                ui.add_space(56.0);
            });
        });
        if let Some(top) = bar_at.map(|y| y + vellum::BAR_H).filter(|y| *y < body.bottom()) {
            let round = egui::CornerRadius { sw: 12, se: 12, ..Default::default() };
            ui.painter().set(foot, egui::Shape::rect_filled(Rect::from_min_max(pos2(body.left(), top.max(body.top())), body.max), round, vellum::INK_VOID));
        }
        let bar_top = bar_at.map_or(body.bottom() - vellum::BAR_H, |y| y.min(body.bottom() - vellum::BAR_H));
        let bar = Rect::from_min_size(pos2(body.left(), bar_top), vec2(body.width(), vellum::BAR_H));
        let pressed = vellum::story_bar(ui, &r.story, r.author.clone(), favourite, blurred, bar, body);
        asked.favourite = pressed.favourite;
        if pressed.title {
            r.to_foot = true;
            ctx.request_repaint();
        }
        if self.drawer {
            let at = pos2(area.right() - 330.0, head.bottom() + 10.0);
            egui::Area::new(Id::unique("booru-story-look")).order(egui::Order::Foreground).fixed_pos(at).show(&ctx, |ui| {
                ui.set_width(314.0);
                kit::card(ui, 16.0, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    asked.look = vellum::look_controls(ui, t, own, &look, "booru-story-look");
                    if own.is_empty() {
                        note(ui, "Stories here follow the look set in Vellum", t);
                    } else if ui.add(Button::new("Reset").small()).clicked() {
                        (*own, asked.look) = (ReaderLook::default(), true);
                    }
                });
            });
        }
        if let Some(at) = go_to.filter(|a| *a < chapters && *a != r.at) {
            r.at = at;
            (r.blocks, r.laid, r.error, r.scroll_to, r.reading, r.fresh) = (None, None, None, None, 0, true);
            r.moved_at = Some(Instant::now());
            self.run(&ctx, move |b, _| Some(Msg::Chapter(post, at, b.story_chapter(post, at).map_err(|e| e.to_string()))));
        }
        self.keep_place(&ctx, &mut r, ended);
        self.reading = Some(r);
        asked
    }

    /// Where the reader is, kept in the library a moment after it stops
    /// changing, and a story read to its end marked read, as Vellum does.
    fn keep_place(&self, ctx: &Context, r: &mut Reading, ended: bool) {
        if !r.kept {
            return;
        }
        let mut body = StoryBody::default();
        if let Some(at) = r.moved_at {
            if at.elapsed() > Duration::from_millis(1500) {
                r.moved_at = None;
                body.progress = r.story.chapters.get(r.at).map(|c| Some(StoryProgress { chapter: c.id, para: r.reading }));
            } else {
                ctx.request_repaint_after(Duration::from_millis(300));
            }
        }
        // a story stepped past is not read: its end has to be scrolled to
        if ended && !r.story.read && r.reading > 0 {
            r.story.read = true;
            body.read = Some(true);
        }
        if body != StoryBody::default() {
            let id = r.story.id;
            self.run(ctx, move |_, manager| {
                // refused where this person may only read: their place is not kept
                let _ = manager?.edit_story(id, &body, Some(crate::shell::client_id()));
                None
            });
        }
    }
}

impl Reading {
    fn take(&mut self, text: Result<PostChapter, String>) {
        self.laid = None;
        match text {
            Ok(c) => (self.title, self.blocks, self.error) = (c.title, Some(vellum::blocks_of(&c.html)), None),
            Err(e) => self.error = Some(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_posts_story_has_its_chapters_and_opens_where_it_was_left() {
        let item = PostItem { kind: "story".into(), id: 4, title: "Tea".into(), summary: "Warm.".into(), chapter_titles: vec!["One".into(), "Two".into()], ..Default::default() };
        let mut s = story_of(&item, &["https://example.org/1".to_string()]);
        assert_eq!((s.chapters.len(), s.description.as_str(), s.source_url.as_str()), (2, "Warm.", "https://example.org/1"));
        assert_eq!(place_of(&s), (0, 0));
        (s.chapters[0].id, s.chapters[1].id) = (7, 9);
        s.progress = Some(StoryProgress { chapter: 9, para: 12 });
        assert_eq!(place_of(&s), (1, 12));
        // the chapter it was left in is gone: from the start
        s.progress = Some(StoryProgress { chapter: 8, para: 12 });
        assert_eq!(place_of(&s), (0, 0));
    }
}
