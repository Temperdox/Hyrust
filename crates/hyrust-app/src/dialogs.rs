//! The management view's dialogs over a selection: a file's details
//! (`FileDetailsDialog.tsx`) and manage tags (`ManageTagsDialog.tsx`).
//! Each fetches and saves on other threads and answers through its own
//! channel.

use std::sync::mpsc;

use eframe::egui::{self, Color32, Context, Id, Rect, Ui, pos2, vec2};
use hyrust_api_types::{AutocompleteHit, FileDetail, NoteInfo, RatingValue, ServiceInfo, SessionInfo, TagCount, TagsBatchBody, TagsSummaryBody};
use hyrust_client::Client;

use crate::kit::text::{self, BODY, BOLD, REGULAR, SMALL};
use crate::kit::{self, Button, Field, paint, tokens};
use crate::search::{commas, size_words};

/// What a dialog says after a frame.
pub struct Outcome {
    /// Still open.
    pub open: bool,
    /// Something was saved: what the page shows may be out of date.
    pub changed: bool,
}

/// `.dialog-head`: the name, a muted line about it, and "close (Esc)" at
/// the right. True when close was pressed.
fn head(ui: &mut Ui, name: &str, about: &str) -> bool {
    let t = tokens(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        kit::say(ui, name, 15.0, BOLD, t.text);
        kit::say(ui, about, 15.0, BOLD, t.muted);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.add(Button::new("close (Esc)")).clicked()).inner
    })
    .inner
}

/// `.details-body h4`: 12px bold capitals, letter-spacing 0.06em, muted.
fn heading(ui: &mut Ui, words: &str) {
    let t = tokens(ui.ctx());
    let g = text::spaced(ui.ctx(), &words.to_uppercase(), 12.0, BOLD, t.muted, text::NORMAL, 0.72);
    let (rect, _) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
    ui.painter().galley(rect.min, g, t.muted);
}

/// `.small-note`: 12px, muted.
fn note(ui: &mut Ui, words: &str) {
    let t = tokens(ui.ctx());
    kit::say(ui, words, SMALL, REGULAR, t.muted);
}

/// `.rating-row`, `.note-edit`: a soft box with a 1px line and 12px
/// corners.
fn soft_box<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let t = tokens(ui.ctx());
    egui::Frame::NONE
        .fill(t.card_soft)
        .stroke(egui::Stroke::new(1.0, t.line))
        .corner_radius(paint::corner(12.0))
        .inner_margin(egui::Margin::symmetric(13, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui)
        })
        .inner
}

/// A star of `.rating-stars`: 22px, gold when lit or under the pointer.
fn star(ui: &mut Ui, lit: bool) -> egui::Response {
    let t = tokens(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let colour = if lit || response.hovered() { Color32::from_rgb(0xf5, 0xb3, 0x01) } else { t.line_strong };
    let point = |n: usize, r: f32| {
        let a = std::f32::consts::TAU * n as f32 / 10.0 - std::f32::consts::FRAC_PI_2;
        rect.center() + vec2(a.cos(), a.sin()) * r
    };
    // a star is not convex: the middle, then each point on it
    let inner: Vec<_> = (0..5).map(|n| point(2 * n + 1, 4.4)).collect();
    ui.painter().add(egui::Shape::convex_polygon(inner.clone(), colour, egui::Stroke::NONE));
    for n in 0..5 {
        ui.painter().add(egui::Shape::convex_polygon(vec![inner[(n + 4) % 5], point(2 * n, 11.0), inner[n]], colour, egui::Stroke::NONE));
    }
    response
}

// --------------------------------------------------------------- details

enum DetailMsg {
    Services(Vec<ServiceInfo>),
    /// The file, and whether this answers a save.
    Detail(Result<Box<FileDetail>, String>, bool),
}

/// One file's details, with what can be changed here: its ratings, notes
/// and known urls. Tags have their own dialog.
pub struct Details {
    client: Client,
    id: u32,
    tx: mpsc::Sender<DetailMsg>,
    rx: mpsc::Receiver<DetailMsg>,
    detail: Option<FileDetail>,
    services: Vec<ServiceInfo>,
    /// The notes as edited and not yet saved.
    draft: Option<Vec<NoteInfo>>,
    new_url: String,
    error: Option<String>,
    pending: bool,
}

impl Details {
    pub fn new(client: Client, id: u32, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let page = Self { client, id, tx, rx, detail: None, services: Vec::new(), draft: None, new_url: String::new(), error: None, pending: false };
        let (client, tx, ctx) = (page.client.clone(), page.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(DetailMsg::Detail(client.detail(id).map(Box::new).map_err(|e| e.to_string()), false));
            ctx.request_repaint();
            let _ = tx.send(DetailMsg::Services(client.services().unwrap_or_default()));
            ctx.request_repaint();
        });
        page
    }

    /// Save something; every save answers with the file as it then is.
    fn save(&mut self, ctx: &Context, work: impl FnOnce(&Client, u32) -> hyrust_client::Result<FileDetail> + Send + 'static) {
        (self.pending, self.error) = (true, None);
        let (client, tx, ctx, id) = (self.client.clone(), self.tx.clone(), ctx.clone(), self.id);
        std::thread::spawn(move || {
            let _ = tx.send(DetailMsg::Detail(work(&client, id).map(Box::new).map_err(|e| e.to_string()), true));
            ctx.request_repaint();
        });
    }

    pub fn ui(&mut self, ctx: &Context) -> Outcome {
        let mut changed = false;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                DetailMsg::Services(services) => self.services = services,
                DetailMsg::Detail(result, saved) => {
                    if saved {
                        self.pending = false;
                    }
                    match result {
                        Ok(detail) => {
                            if saved {
                                changed = true;
                                self.draft = None;
                            }
                            self.detail = Some(*detail);
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
            }
        }
        let tall = ctx.content_rect().height();
        // .file-details: min(720px, 94vw), at most 88vh
        let (closed, dismissed) = kit::dialog(ctx, Id::unique("hyrust-details"), 720.0, "", |ui| {
            let about = self.detail.as_ref().map_or(String::new(), |d| {
                let s = &d.summary;
                let size = match (s.width, s.height) {
                    (Some(w), Some(h)) => format!(" \u{b7} {w}\u{d7}{h}"),
                    _ => String::new(),
                };
                format!("{} \u{b7} {}{size}", s.mime, size_words(s.size))
            });
            let closed = head(ui, &format!("file {}", self.id), &about);
            let Some(d) = self.detail.clone() else {
                match &self.error {
                    Some(e) => {
                        kit::connect::error(ui, e);
                    }
                    None => note(ui, "loading\u{2026}"),
                }
                return closed;
            };
            // as tall as what is in it, up to the most the window allows (an
            // area keeps the size it had, so without the least height the
            // body would stay as short as "loading" was)
            let most = (tall * 0.88 - 110.0).max(120.0);
            egui::ScrollArea::vertical().max_height(most).min_scrolled_height(most).show(ui, |ui| {
                // clear of the scroll bar
                ui.set_width(ui.available_width() - 10.0);
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                self.hashes(ui, &d);
                ui.add_space(10.0);
                heading(ui, "tags");
                if d.tags.is_empty() {
                    note(ui, "no tags");
                }
                for service in &d.tags {
                    let by_ai = if service.ai.is_empty() { String::new() } else { format!(" \u{b7} {} by AI", service.ai.len()) };
                    note(ui, &format!("{} \u{b7} {}{by_ai}", service.service_name, service.tags.len()));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                        for tag in &service.tags {
                            kit::tag_chip(ui, tag);
                        }
                    });
                }
                ui.add_space(10.0);
                self.ratings(ui, &d);
                ui.add_space(10.0);
                self.notes(ui, &d);
                ui.add_space(10.0);
                self.urls(ui, &d);
                if let Some(e) = &self.error {
                    kit::connect::error(ui, e);
                }
            });
            closed
        });
        Outcome { open: !(closed || dismissed), changed }
    }

    fn hashes(&mut self, ui: &mut Ui, d: &FileDetail) {
        let t = tokens(ui.ctx());
        heading(ui, "hashes");
        let rows = [("sha256", Some(&d.summary.sha256)), ("md5", d.md5.as_ref()), ("sha1", d.sha1.as_ref())];
        for (label, value) in rows {
            let Some(value) = value else { continue };
            // .hash-row: 56px, the hash, the button; 10px apart
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (rect, _) = ui.allocate_exact_size(vec2(56.0, 18.0), egui::Sense::hover());
                let g = text::line(ui.ctx(), label, SMALL, REGULAR, t.muted, text::NORMAL);
                ui.painter().galley(pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, t.muted);
                let g = text::mono(ui.ctx(), value, 11.5, REGULAR, t.text, text::MONO_NORMAL, 0.0);
                let room = (ui.available_width() - 70.0).max(40.0);
                let (rect, _) = ui.allocate_exact_size(vec2(room, 18.0), egui::Sense::hover());
                ui.painter().with_clip_rect(rect).galley(pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, t.text);
                if ui.add(Button::new("copy").small()).clicked() {
                    crate::clip::text(ui.ctx(), value.clone(), "copied");
                }
            });
        }
    }

    fn ratings(&mut self, ui: &mut Ui, d: &FileDetail) {
        let t = tokens(ui.ctx());
        heading(ui, "ratings");
        let services: Vec<ServiceInfo> = self.services.iter().filter(|s| s.kind.starts_with("LocalRating")).cloned().collect();
        if services.is_empty() {
            note(ui, "no rating services in this library");
        }
        let free = !self.pending;
        let mut set: Option<(String, Option<RatingValue>)> = None;
        for service in &services {
            let value = d.ratings.iter().find(|r| r.service_id == service.id).map(|r| r.value);
            soft_box(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    // .rating-name: bold, 160px
                    let (rect, _) = ui.allocate_exact_size(vec2(160.0, 22.0), egui::Sense::hover());
                    let g = text::line(ui.ctx(), &service.name, BODY, BOLD, t.text, text::NORMAL);
                    ui.painter().with_clip_rect(rect).galley(pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, t.text);
                    ui.add_space(6.0);
                    match service.kind.as_str() {
                        // press the lit one again to clear
                        "LocalRatingLike" => {
                            let like = match value {
                                Some(RatingValue::Like(like)) => Some(like),
                                _ => None,
                            };
                            for (words, this) in [("like", true), ("dislike", false)] {
                                if ui.add(Button::new(words).small().on(like == Some(this)).enabled(free)).clicked() {
                                    set = Some((service.name.clone(), (like != Some(this)).then_some(RatingValue::Like(this))));
                                }
                            }
                        }
                        "LocalRatingNumerical" => {
                            let stars = match value {
                                Some(RatingValue::Numerical(n)) => (n * 5.0).round() as usize,
                                _ => 0,
                            };
                            ui.spacing_mut().item_spacing.x = 0.0;
                            for n in 1..=5 {
                                if star(ui, n <= stars).clicked() && free {
                                    set = Some((service.name.clone(), (n != stars).then_some(RatingValue::Numerical(n as f64 / 5.0))));
                                }
                            }
                            ui.add_space(8.0);
                            note(ui, &if stars == 0 { "not rated".to_string() } else { format!("{stars} of 5") });
                        }
                        "LocalRatingIncDec" => {
                            let count = match value {
                                Some(RatingValue::IncDec(n)) => n,
                                _ => 0,
                            };
                            if ui.add(Button::new("\u{2212}").small().enabled(free)).clicked() {
                                set = Some((service.name.clone(), Some(RatingValue::IncDec(count - 1))));
                            }
                            kit::say(ui, &count.to_string(), BODY, BOLD, t.text);
                            if ui.add(Button::new("+").small().enabled(free)).clicked() {
                                set = Some((service.name.clone(), Some(RatingValue::IncDec(count + 1))));
                            }
                            if value.is_some() && ui.add(Button::new("clear").small().link().enabled(free)).clicked() {
                                set = Some((service.name.clone(), None));
                            }
                        }
                        _ => {}
                    }
                });
            });
        }
        if let Some((service, value)) = set {
            let ctx = ui.ctx().clone();
            self.save(&ctx, move |client, id| client.set_rating(id, &service, value));
        }
    }

    fn notes(&mut self, ui: &mut Ui, d: &FileDetail) {
        let mut list = self.draft.clone().unwrap_or_else(|| d.notes.clone());
        let before: Vec<(String, String)> = list.iter().map(|n| (n.name.clone(), n.text.clone())).collect();
        ui.horizontal(|ui| {
            heading(ui, "notes");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(Button::new("add note").small()).clicked() {
                    list.push(NoteInfo { name: format!("note {}", list.len() + 1), text: String::new() });
                }
            });
        });
        if list.is_empty() {
            note(ui, "no notes");
        }
        let mut remove = None;
        for (i, n) in list.iter_mut().enumerate() {
            soft_box(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                ui.horizontal(|ui| {
                    let room = (ui.available_width() - 84.0).max(80.0);
                    Field::new(&mut n.name).hint("name").width(room).id(Id::unique(("hyrust-note-name", i))).show(ui);
                    if ui.add(Button::new("remove").small().danger()).clicked() {
                        remove = Some(i);
                    }
                });
                let rows = (n.text.lines().count() + 1).clamp(3, 12);
                kit::text_area(ui, &mut n.text, "", None, rows);
            });
        }
        if let Some(i) = remove {
            list.remove(i);
        }
        let after: Vec<(String, String)> = list.iter().map(|n| (n.name.clone(), n.text.clone())).collect();
        if after != before {
            self.draft = Some(list.clone());
        }
        if self.draft.is_some() {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(Button::new("save notes").primary().enabled(!self.pending)).clicked() {
                        let ctx = ui.ctx().clone();
                        self.save(&ctx, move |client, id| client.set_notes(id, list));
                    }
                    if ui.add(Button::new("discard").small()).clicked() {
                        self.draft = None;
                    }
                });
            });
        }
    }

    fn urls(&mut self, ui: &mut Ui, d: &FileDetail) {
        let t = tokens(ui.ctx());
        heading(ui, "urls");
        if d.urls.is_empty() {
            note(ui, "no known urls");
        }
        let mut forget = None;
        for url in &d.urls {
            ui.horizontal(|ui| {
                let room = (ui.available_width() - 44.0).max(60.0);
                let g = text::line(ui.ctx(), url, BODY, REGULAR, t.accent, text::NORMAL);
                let (rect, r) = ui.allocate_exact_size(vec2(room.min(g.size().x), g.size().y), egui::Sense::click());
                ui.painter().with_clip_rect(rect).galley(rect.min, g, t.accent);
                if r.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if r.clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
                let x = ui.add(Button::new("\u{d7}").small().enabled(!self.pending));
                kit::tooltip(ui, &x, "forget this url");
                if x.clicked() {
                    forget = Some(url.clone());
                }
            });
        }
        let mut add = false;
        ui.horizontal(|ui| {
            let room = (ui.available_width() - 62.0).max(80.0);
            let r = Field::new(&mut self.new_url).hint("https://\u{2026} add a url").width(room).show(ui);
            add = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            add |= ui.add(Button::new("add").small().enabled(!self.new_url.trim().is_empty() && !self.pending)).clicked();
        });
        let ctx = ui.ctx().clone();
        if let Some(url) = forget {
            self.save(&ctx, move |client, id| client.edit_urls(id, Vec::new(), vec![url]));
        } else if add && !self.new_url.trim().is_empty() && !self.pending {
            let url = std::mem::take(&mut self.new_url).trim().to_string();
            self.save(&ctx, move |client, id| client.edit_urls(id, vec![url], Vec::new()));
        }
    }
}

// ------------------------------------------------------------ manage tags

/// Tags out of copied text: one to a line; a single line is split at its
/// commas. Lower case, none twice, none longer than 300.
fn parse_tags(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let parts: Vec<&str> = if lines.len() > 1 { lines } else { text.split(',').collect() };
    let mut tags: Vec<String> = Vec::new();
    for tag in parts.into_iter().map(|p| p.trim().to_lowercase()).filter(|t| !t.is_empty() && t.chars().count() <= 300) {
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    tags
}

enum TagMsg {
    Services(Vec<ServiceInfo>),
    Summary { serial: u64, tags: Vec<TagCount> },
    Hits { prefix: String, hits: Vec<AutocompleteHit> },
    Edited(Result<(), String>),
}

/// Hydrus's "manage tags" for a selection: a tab for each tag service,
/// the tags with how many of the chosen files carry each, add to all,
/// remove from all.
pub struct ManageTags {
    client: Client,
    ids: Vec<u32>,
    tx: mpsc::Sender<TagMsg>,
    rx: mpsc::Receiver<TagMsg>,
    services: Vec<ServiceInfo>,
    service: usize,
    tags: Vec<TagCount>,
    loaded: bool,
    /// Goes up with every list asked for, so an older answer is dropped.
    serial: u64,
    input: String,
    hits: Vec<AutocompleteHit>,
    asked: String,
    highlight: usize,
    error: Option<String>,
    pending: bool,
    /// The entry takes the cursor when the dialog opens.
    focus: bool,
    /// "paste tags": what is in the box to paste into, and the tags read
    /// out of what was pasted, to look over before they are added.
    paste: Option<(String, Vec<String>)>,
}

impl ManageTags {
    pub fn new(client: Client, ids: Vec<u32>, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut page = Self {
            client,
            ids,
            tx,
            rx,
            services: Vec::new(),
            service: 0,
            tags: Vec::new(),
            loaded: false,
            serial: 0,
            input: String::new(),
            hits: Vec::new(),
            asked: String::new(),
            highlight: 0,
            error: None,
            pending: false,
            focus: true,
            paste: None,
        };
        let (client, tx, wake) = (page.client.clone(), page.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let services = client.services().unwrap_or_default().into_iter().filter(|s| s.kind == "LocalTags" || s.kind == "TagRepository").collect();
            let _ = tx.send(TagMsg::Services(services));
            wake.request_repaint();
        });
        page.list(ctx);
        page
    }

    /// Open to paste tags: `copied` are the tags last copied in the app,
    /// offered at once. With none, or when asked for the clipboard
    /// instead, there is a box to press Ctrl+V in (egui hands over the
    /// clipboard only on that key).
    pub fn pasting(mut self, copied: Vec<String>) -> Self {
        self.paste = Some((String::new(), copied));
        self
    }

    /// `.paste-tags`: the pasted tags, to be looked over and added to the
    /// open service.
    fn pasted(&mut self, ui: &mut Ui) {
        let t = tokens(ui.ctx());
        let Some((mut text, mut tags)) = self.paste.take() else { return };
        let current = self.current();
        let (mut add, mut discard) = (false, false);
        egui::Frame::NONE.fill(t.card_soft).corner_radius(paint::corner(12.0)).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            ui.horizontal(|ui| {
                let words = if tags.is_empty() { "paste tags".to_string() } else { format!("{} pasted tag{}", commas(tags.len() as u64), if tags.len() == 1 { "" } else { "s" }) };
                kit::say(ui, &words, BODY, BOLD, t.text);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    discard = ui.add(Button::new("discard").small()).clicked();
                    if !tags.is_empty() {
                        add = ui.add(Button::new(&format!("add to {current}")).small().primary().enabled(!self.pending)).clicked();
                    }
                });
            });
            if tags.is_empty() {
                let r = kit::text_area(ui, &mut text, "press ctrl+V here: one tag per line, or separated by commas", None, 3);
                if std::mem::take(&mut self.focus) {
                    r.request_focus();
                }
                tags = parse_tags(&text);
                if !tags.is_empty() {
                    text.clear();
                }
            } else {
                let mut other = false;
                ui.horizontal(|ui| {
                    note(ui, "press a tag to leave it out");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        other = ui.add(Button::new("paste from the clipboard instead").small().link()).clicked();
                    });
                });
                let mut out = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for (i, tag) in tags.iter().enumerate() {
                        let r = kit::tag_chip(ui, tag).interact(egui::Sense::click());
                        if r.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if r.clicked() {
                            out = Some(i);
                        }
                    }
                });
                if let Some(i) = out {
                    tags.remove(i);
                }
                if other {
                    // back to the box, with the cursor in it
                    tags.clear();
                    self.focus = true;
                }
            }
        });
        if add {
            self.edit(tags, Vec::new(), ui.ctx());
        } else if !discard {
            self.paste = Some((text, tags));
        }
    }

    /// The service being edited; "my tags" until the services are known.
    fn current(&self) -> String {
        self.services.get(self.service).map_or_else(|| "my tags".to_string(), |s| s.name.clone())
    }

    /// Ask for the chosen files' tags in the open service.
    fn list(&mut self, ctx: &Context) {
        self.serial += 1;
        let (client, tx, ctx, serial) = (self.client.clone(), self.tx.clone(), ctx.clone(), self.serial);
        let body = TagsSummaryBody { ids: self.ids.clone(), service: Some(self.current()), limit: Some(2000), display: false };
        std::thread::spawn(move || {
            let mut tags = client.tags_summary(&body).unwrap_or_default();
            // those with a namespace first, then the rest; each in order
            tags.sort_by(|a, b| (!a.tag.contains(':')).cmp(&!b.tag.contains(':')).then_with(|| a.tag.cmp(&b.tag)));
            let _ = tx.send(TagMsg::Summary { serial, tags });
            ctx.request_repaint();
        });
    }

    fn edit(&mut self, add: Vec<String>, remove: Vec<String>, ctx: &Context) {
        (self.pending, self.error) = (true, None);
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        let body = TagsBatchBody { ids: self.ids.clone(), service: Some(self.current()), add, remove, source: None };
        std::thread::spawn(move || {
            let _ = tx.send(TagMsg::Edited(client.edit_tags_many(&body).map(|_| ()).map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }

    pub fn ui(&mut self, ctx: &Context) -> Outcome {
        let mut changed = false;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                TagMsg::Services(services) => {
                    // the list was asked for as "my tags"; ask again if the first service is another
                    let again = services.first().is_some_and(|s| s.name != "my tags");
                    self.services = services;
                    if again {
                        self.list(ctx);
                    }
                }
                TagMsg::Summary { serial, tags } if serial == self.serial => (self.tags, self.loaded) = (tags, true),
                TagMsg::Hits { prefix, hits } if prefix == self.asked => self.hits = hits,
                TagMsg::Edited(result) => {
                    self.pending = false;
                    match result {
                        Ok(()) => {
                            changed = true;
                            self.list(ctx);
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                _ => {}
            }
        }
        let t = tokens(ctx);
        let n = self.ids.len();
        let tall = ctx.content_rect().height();
        let (closed, dismissed) = kit::dialog(ctx, Id::unique("hyrust-manage-tags"), 620.0, "", |ui| {
            let closed = head(ui, "manage tags", &format!("{} file{}", commas(n as u64), if n == 1 { "" } else { "s" }));
            // .service-tabs: a button each, 4px apart
            let mut pick = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for (i, service) in self.services.iter().enumerate() {
                    if ui.add(Button::new(&service.name).on(i == self.service)).clicked() {
                        pick = Some(i);
                    }
                }
            });
            if let Some(i) = pick
                && i != self.service
            {
                self.service = i;
                self.loaded = false;
                self.list(ui.ctx());
            }
            self.pasted(ui);
            // .taglist.tall: min(340px, 50vh)
            let height = 340.0f32.min(tall * 0.5);
            let mut remove = None;
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                kit::listbox(ui, "manage-tags", height, |ui| {
                    ui.set_min_height(height);
                    for tag in &self.tags {
                        let count = (n > 1).then(|| format!("{}/{}", commas(tag.count), commas(n as u64)));
                        if kit::tag_row(ui, &tag.tag, count.as_deref(), false, true, false).remove {
                            remove = Some(tag.tag.clone());
                        }
                    }
                    if self.loaded && self.tags.is_empty() {
                        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(10, 3)).show(ui, |ui| kit::say(ui, "no tags in this service", BODY, REGULAR, t.muted));
                    }
                });
            });
            if let Some(tag) = remove
                && !self.pending
            {
                self.edit(Vec::new(), vec![tag], ui.ctx());
            }
            self.entry(ui);
            if let Some(e) = &self.error {
                kit::connect::error(ui, e);
            }
            closed
        });
        Outcome { open: !(closed || dismissed), changed }
    }

    /// The entry and the tags it offers (`.suggestions.static`): Enter
    /// adds the lit one, Shift+Enter exactly what was typed, Tab fills
    /// the entry with the lit one.
    fn entry(&mut self, ui: &mut Ui) {
        let t = tokens(ui.ctx());
        let ctx = ui.ctx().clone();
        let r = Field::new(&mut self.input).hint("add tag to all selected\u{2026} (Enter picks the suggestion, shift-Enter adds as typed)").width(ui.available_width()).show(ui);
        if std::mem::take(&mut self.focus) {
            r.request_focus();
        }
        let prefix = self.input.trim().to_string();
        if prefix != self.asked {
            self.asked = prefix.clone();
            self.highlight = 0;
            if prefix.is_empty() {
                self.hits.clear();
            } else {
                // from every tag service: a tag a downloader knows is wanted here too
                let (client, tx, wake) = (self.client.clone(), self.tx.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let hits = client.autocomplete_display(&prefix, None, 12).unwrap_or_default();
                    let _ = tx.send(TagMsg::Hits { prefix, hits });
                    wake.request_repaint();
                });
            }
        }
        let mut add = None;
        if r.has_focus() {
            ctx.memory_mut(|m| m.set_focus_lock_filter(r.id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false }));
            let (down, up, tab) = ctx.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::Tab)));
            if down {
                self.highlight = (self.highlight + 1).min(self.hits.len().saturating_sub(1));
            }
            if up {
                self.highlight = self.highlight.saturating_sub(1);
            }
            if tab && let Some(hit) = self.hits.get(self.highlight) {
                self.input = hit.tag.clone();
            }
        }
        if r.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
            let literal = ctx.input(|i| i.modifiers.shift);
            add = Some(match self.hits.get(self.highlight) {
                Some(hit) if !literal => hit.tag.clone(),
                _ => self.input.trim().to_string(),
            });
        }
        if !self.hits.is_empty() && !self.input.trim().is_empty() {
            let pressed = ctx.input(|i| i.pointer.primary_pressed());
            let row_h = (BODY * text::NORMAL).round() + 10.0;
            // .suggestions.static: a soft box, 6px of padding, under the entry
            egui::Frame::NONE.fill(t.card_soft).stroke(egui::Stroke::new(1.0, t.line_strong)).corner_radius(paint::corner(12.0)).inner_margin(egui::Margin::same(7)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                for (i, hit) in self.hits.iter().enumerate() {
                    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), egui::Sense::click());
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if response.hovered() || i == self.highlight {
                        ui.painter().rect_filled(row, paint::corner(8.0), t.select_soft());
                    }
                    let g = text::line(ui.ctx(), &commas(hit.count), BODY, 500.0, t.muted, text::NORMAL);
                    let right = row.right() - 10.0 - g.size().x;
                    ui.painter().galley(pos2(right, row.center().y - g.size().y / 2.0), g, t.muted);
                    let g = text::line(ui.ctx(), &hit.tag, BODY, 500.0, t.text, text::NORMAL);
                    ui.painter().with_clip_rect(Rect::from_min_max(row.min, pos2(right - 12.0, row.bottom()))).galley(pos2(row.left() + 10.0, row.center().y - g.size().y / 2.0), g, t.text);
                    if pressed && response.hovered() {
                        add = Some(hit.tag.clone());
                    }
                }
            });
        }
        if let Some(tag) = add
            && !tag.is_empty()
            && !self.pending
        {
            self.input.clear();
            self.edit(vec![tag], Vec::new(), &ctx);
            r.request_focus();
        }
    }
}

// ---------------------------------------------------------------- account

/// How long ago `then` was, in words: "just now", "5 minutes ago", "3
/// days ago".
pub fn ago(now_ms: u64, then_ms: u64) -> String {
    let minutes = now_ms.saturating_sub(then_ms) / 60_000;
    let say = |n: u64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match minutes {
        0 => "just now".to_string(),
        1..60 => say(minutes, "minute"),
        60..1440 => say(minutes / 60, "hour"),
        _ => say(minutes / 1440, "day"),
    }
}

enum AccountMsg {
    Sessions(Result<Vec<SessionInfo>, String>),
    /// Something was done: what to say about it, or why it was not.
    Done(Result<String, String>),
    /// A new recovery code.
    Code(Result<String, String>),
}

/// The signed-in account's own dialog: where it is signed in (and
/// signing those devices out), its password, and its recovery code.
pub struct Account {
    client: Client,
    /// Who is signed in, for the head.
    who: String,
    tx: mpsc::Sender<AccountMsg>,
    rx: mpsc::Receiver<AccountMsg>,
    sessions: Option<Vec<SessionInfo>>,
    busy: bool,
    said: Option<String>,
    error: Option<String>,
    old: String,
    new: String,
    code_password: String,
    /// A recovery code just made, shown until the dialog closes.
    code: Option<String>,
}

impl Account {
    pub fn new(client: Client, who: String, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let account = Self { client, who, tx, rx, sessions: None, busy: false, said: None, error: None, old: String::new(), new: String::new(), code_password: String::new(), code: None };
        account.list(ctx);
        account
    }

    fn list(&self, ctx: &Context) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(AccountMsg::Sessions(client.sessions().map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }

    /// Do something to the account on another thread; `work` gives what
    /// to say when it is done.
    fn run(&mut self, ctx: &Context, work: impl FnOnce(&Client) -> hyrust_client::Result<String> + Send + 'static) {
        (self.busy, self.said, self.error) = (true, None, None);
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(AccountMsg::Done(work(&client).map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }

    /// Draw the dialog. False once it is closed.
    pub fn ui(&mut self, ctx: &Context) -> bool {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                AccountMsg::Sessions(Ok(list)) => self.sessions = Some(list),
                AccountMsg::Sessions(Err(e)) => self.error = Some(e),
                AccountMsg::Done(result) => {
                    self.busy = false;
                    match result {
                        Ok(words) => {
                            self.said = Some(words);
                            self.old.clear();
                            self.new.clear();
                            self.list(ctx);
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                AccountMsg::Code(result) => {
                    self.busy = false;
                    match result {
                        Ok(code) => {
                            self.code = Some(code);
                            self.code_password.clear();
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
            }
        }
        let t = tokens(ctx);
        let tall = ctx.content_rect().height();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let (closed, dismissed) = kit::dialog(ctx, Id::unique("hyrust-account"), 640.0, "", |ui| {
            let closed = head(ui, "your account", &self.who);
            let most = (tall * 0.88 - 110.0).max(120.0);
            egui::ScrollArea::vertical().max_height(most).min_scrolled_height(most).show(ui, |ui| {
                ui.set_width(ui.available_width() - 10.0);
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);

                heading(ui, "signed in on");
                let mut end = None;
                let mut others = 0;
                match &self.sessions {
                    None => note(ui, "loading\u{2026}"),
                    Some(list) => {
                        for session in list {
                            soft_box(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        let device = if session.device.is_empty() { "a device that gave no name" } else { session.device.as_str() };
                                        kit::say(ui, device, BODY, BOLD, t.text);
                                        let from = session.address.as_deref().map_or(String::new(), |a| format!("{a} \u{b7} "));
                                        note(ui, &format!("{from}signed in {} \u{b7} last used {}", ago(now, session.created_ms), ago(now, session.last_seen_ms)));
                                    });
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if session.current {
                                            kit::state_pill(ui, "this device", crate::kit::page::State::Good);
                                        } else {
                                            others += 1;
                                            if ui.add(Button::new("sign out").small().danger().enabled(!self.busy)).clicked() {
                                                end = Some(session.id.clone());
                                            }
                                        }
                                    });
                                });
                            });
                        }
                    }
                }
                let everywhere = ui.add(Button::new("sign out everywhere else").small().enabled(others > 0 && !self.busy)).clicked();
                note(ui, "A device you do not know? Sign it out, then change the password: whoever signed it in had the password.");
                if let Some(id) = end {
                    self.run(ui.ctx(), move |client| client.end_session(&id).map(|()| "that device is signed out".to_string()));
                } else if everywhere {
                    self.run(ui.ctx(), |client| client.end_other_sessions().map(|n| format!("signed out {n} other device{}", if n == 1 { "" } else { "s" })));
                }

                ui.add_space(10.0);
                heading(ui, "password");
                kit::labelled_field(ui, "Current password", Field::new(&mut self.old).password().id(Id::unique("hyrust-account-old")));
                kit::labelled_field(ui, "New password", Field::new(&mut self.new).password().id(Id::unique("hyrust-account-new")));
                if ui.add(Button::new("change password").enabled(!self.busy && !self.old.is_empty() && !self.new.is_empty())).clicked() {
                    let (old, new) = (self.old.clone(), self.new.clone());
                    self.run(ui.ctx(), move |client| client.change_password(&old, &new).map(|()| "the password is changed, and every other device is signed out".to_string()));
                }

                ui.add_space(10.0);
                heading(ui, "recovery code");
                note(ui, "Your name and a recovery code set a new password if this one is forgotten. Making a code replaces the last one.");
                match &self.code {
                    Some(code) => {
                        ui.horizontal(|ui| {
                            let g = text::mono(ui.ctx(), code, 15.0, BOLD, t.text, text::MONO_NORMAL, 0.0);
                            let (rect, _) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
                            ui.painter().galley(rect.min, g, t.text);
                            if ui.add(Button::new("copy").small()).clicked() {
                                crate::clip::text(ui.ctx(), code.clone(), "code copied");
                            }
                        });
                        note(ui, "Shown this once: keep it somewhere safe.");
                    }
                    None => {
                        kit::labelled_field(ui, "Current password", Field::new(&mut self.code_password).password().id(Id::unique("hyrust-account-code")));
                        if ui.add(Button::new("make a new recovery code").enabled(!self.busy && !self.code_password.is_empty())).clicked() {
                            (self.busy, self.said, self.error) = (true, None, None);
                            let (client, tx, wake, password) = (self.client.clone(), self.tx.clone(), ui.ctx().clone(), self.code_password.clone());
                            std::thread::spawn(move || {
                                let _ = tx.send(AccountMsg::Code(client.new_recovery_code(&password).map_err(|e| e.to_string())));
                                wake.request_repaint();
                            });
                        }
                    }
                }
                if let Some(words) = &self.said {
                    note(ui, words);
                }
                if let Some(e) = &self.error {
                    kit::connect::error(ui, e);
                }
            });
            closed
        });
        !(closed || dismissed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_past_read_in_words() {
        let minute = 60_000;
        assert_eq!(ago(10 * minute, 10 * minute - 5), "just now");
        assert_eq!(ago(10 * minute, 9 * minute), "1 minute ago");
        assert_eq!(ago(200 * minute, 20 * minute), "3 hours ago");
        assert_eq!(ago(3 * 1440 * minute, 0), "3 days ago");
    }

    #[test]
    fn copied_text_becomes_tags() {
        assert_eq!(parse_tags("Blue Sky\ncreator:someone\n\nblue sky"), ["blue sky", "creator:someone"]);
        assert_eq!(parse_tags("one, two , ,three"), ["one", "two", "three"]);
        assert!(parse_tags("  ").is_empty());
    }
}
