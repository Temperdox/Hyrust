//! Three cards of the accounts page, each its own piece as in the web
//! app: reported posts (`ReportsCard.tsx`), subscription requests
//! (`RequestsCard.tsx`) and the services that may sign people in
//! (`IdentityCard.tsx`). Each reads and writes for itself and hands the
//! page a line for the status bar when it has done something.

use std::collections::{BTreeSet, HashMap};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Context, Id, Layout, Rect, Sense, Stroke, StrokeKind, TextureHandle, Ui, pos2, vec2};
use hyrust_api_types::{FileSummary, IdentitySettings, QueryBody, ReportAction, ReportUser, ReportedPost, ResolveReportsBody, Role, RoleMap, SubRequestDecision, SubRequestInfo, SubRequestStatus, SubscriptionInfo, SyncSource};
use hyrust_client::Client;

use crate::keys::{head, list_of, note, tags_of, wrapped};
use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::{STATE_GOOD, Tokens};
use crate::kit::{self, Button, Field};
use crate::suggest::{Sep, Suggest};
use crate::viewer::Viewer;
use crate::search::decode;
use crate::stats::{Date, date};
use crate::subs::to_body;

/// How often a card asks again: reports and requests arrive on their own.
const EVERY: Duration = Duration::from_secs(30);

fn spawn<M: Send + 'static>(client: &Client, tx: &mpsc::Sender<M>, ctx: &Context, work: impl FnOnce(&Client) -> M + Send + 'static) {
    let (client, tx, ctx) = (client.clone(), tx.clone(), ctx.clone());
    std::thread::spawn(move || {
        let _ = tx.send(work(&client));
        ctx.request_repaint();
    });
}

/// `.key-row`: a bordered row inside a card.
fn row(ui: &mut Ui, t: &Tokens, contents: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE.stroke(Stroke::new(1.0, t.line)).corner_radius(10.0).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.0;
        contents(ui);
    });
}

fn posts(n: usize) -> String {
    format!("{n} {}", if n == 1 { "post" } else { "posts" })
}

// ------------------------------------------------------------- reports

enum ReportMsg {
    Users(Option<Vec<ReportUser>>),
    Posts(u32, String, Result<Vec<ReportedPost>, String>),
    /// The files of the posts shown, for the viewer, and which to open at.
    Opened(Result<(Vec<FileSummary>, usize), String>),
    Thumb(u32, Option<egui::ColorImage>),
    Resolved(Result<String, String>),
}

/// Posts people reported on the booru. The list is of the accounts with
/// reports waiting, so it stays short; opening one shows what that
/// account reported as a grid that can be searched by tags. The picked
/// posts are deleted (sent to the trash), blocked for that account
/// alone, or the reports dismissed; or tags are blocked for that
/// account. Every one of those is in the audit log and can be undone
/// there.
pub struct ReportsCard {
    client: Client,
    tx: mpsc::Sender<ReportMsg>,
    rx: mpsc::Receiver<ReportMsg>,
    /// None: not read yet, or this key may not review (the card stays away).
    users: Option<Vec<ReportUser>>,
    asked: Instant,
    open: Option<u32>,
    typed: String,
    q: String,
    posts: Option<Vec<ReportedPost>>,
    picked: BTreeSet<u32>,
    /// Tags to block for the account, picked from those its reports named.
    block: BTreeSet<String>,
    /// Any other tags the reviewer chooses to block, as typed.
    other: String,
    thumbs: HashMap<u32, Option<TextureHandle>>,
    busy: bool,
    error: Option<String>,
    said: Option<String>,
    /// The tags offered under the search (as a search shows them) and
    /// under the tags to block (as they are stored).
    searching: Suggest,
    blocking: Suggest,
    /// A reported file opened whole, with the files of the posts shown
    /// so the arrows go through them.
    viewer: Option<(Viewer, Vec<FileSummary>)>,
}

impl ReportsCard {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let (searching, blocking) = (Suggest::tags(client.clone(), true), Suggest::tags(client.clone(), false));
        let card = Self { viewer: None, searching, blocking, client, tx, rx, users: None, asked: Instant::now(), open: None, typed: String::new(), q: String::new(), posts: None, picked: BTreeSet::new(), block: BTreeSet::new(), other: String::new(), thumbs: HashMap::new(), busy: false, error: None, said: None };
        card.load(ctx);
        card
    }

    fn load(&self, ctx: &Context) {
        spawn(&self.client, &self.tx, ctx, |c| ReportMsg::Users(c.report_users().ok()));
    }

    fn load_posts(&self, ctx: &Context) {
        if let Some(user) = self.open {
            let q = self.q.clone();
            spawn(&self.client, &self.tx, ctx, move |c| {
                let found = c.reported_posts(user, &q).map_err(|e| e.to_string());
                ReportMsg::Posts(user, q, found)
            });
        }
    }

    /// Open a reported file whole. The viewer needs each file's facts,
    /// which a report does not carry, so they are asked for first.
    fn open_file(&mut self, ctx: &Context, file: u32, shown: Vec<u32>) {
        spawn(&self.client, &self.tx, ctx, move |c| {
            // a file that has gone since it was reported is left out
            let files: Vec<FileSummary> = shown.iter().filter_map(|id| c.detail(*id).ok()).map(|d| d.summary).collect();
            ReportMsg::Opened(files.iter().position(|f| f.id == file).map(|index| (files, index)).ok_or_else(|| format!("file {file} could not be read")))
        });
    }

    /// The opened file over `rect`, if one is open: the page's own
    /// viewer, without its archive and trash (what happens to a reported
    /// file is decided on the card). Says whether it is showing.
    pub fn view(&mut self, ui: &mut Ui, rect: Rect) -> bool {
        let Some((viewer, files)) = &mut self.viewer else { return false };
        let keys = !ui.ctx().egui_wants_keyboard_input();
        let thumbs = &self.thumbs;
        let events = viewer.ui(ui, rect, files, files.len() as u64, &|id| thumbs.get(&id).cloned().flatten(), keys, false);
        if let Some(notice) = events.notice {
            self.said = Some(notice);
        }
        if events.close {
            self.viewer = None;
        }
        true
    }

    pub fn take_said(&mut self) -> Option<String> {
        self.said.take()
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                ReportMsg::Users(users) => {
                    if let (Some(open), Some(list)) = (self.open, &users)
                        && !list.iter().any(|u| u.user == open)
                    {
                        self.open = None;
                    }
                    self.users = users;
                }
                ReportMsg::Posts(user, q, found) if self.open == Some(user) && self.q == q => match found {
                    Ok(list) => {
                        // what is no longer listed is no longer picked
                        self.picked.retain(|f| list.iter().any(|p| p.file == *f));
                        for p in &list {
                            if let std::collections::hash_map::Entry::Vacant(slot) = self.thumbs.entry(p.file) {
                                slot.insert(None);
                                let file = p.file;
                                spawn(&self.client, &self.tx, ctx, move |c| ReportMsg::Thumb(file, c.thumbnail(file).ok().and_then(|b| decode(&b))));
                            }
                        }
                        self.posts = Some(list);
                    }
                    Err(e) => self.error = Some(e),
                },
                ReportMsg::Posts(..) => {}
                ReportMsg::Opened(Ok((files, index))) => self.viewer = Some((Viewer::new(self.client.clone(), index).plain(), files)),
                ReportMsg::Opened(Err(e)) => self.error = Some(e),
                ReportMsg::Thumb(file, image) => {
                    if let Some(image) = image {
                        self.thumbs.insert(file, Some(ctx.load_texture(format!("reported-{file}"), image, egui::TextureOptions::LINEAR)));
                    }
                }
                ReportMsg::Resolved(done) => {
                    self.busy = false;
                    match done {
                        Ok(said) => {
                            (self.error, self.said) = (None, Some(said));
                            self.picked.clear();
                            self.block.clear();
                            self.other.clear();
                        }
                        Err(e) => self.error = Some(e),
                    }
                    self.load(ctx);
                    self.load_posts(ctx);
                }
            }
        }
        if self.asked.elapsed() >= EVERY {
            self.asked = Instant::now();
            self.load(ctx);
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let Some(users) = self.users.clone() else { return };
        let total: u32 = users.iter().map(|u| u.count).sum();
        let mut toggle = None;
        kit::attention_card(ui, 16.0, total > 0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            head(ui, "post review", total as usize, &if total > 0 { t.on_gradient() } else { t.clone() });
            if users.is_empty() {
                kit::say(ui, "no reported posts are waiting", 12.5, REGULAR, t.muted);
            }
            for u in &users {
                let open = self.open == Some(u.user);
                row(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        kit::say(ui, &u.user_name, 13.0, BOLD, t.text);
                        kit::say(ui, &format!("{} reported {}, the newest {}", u.count, if u.count == 1 { "post" } else { "posts" }, date(u.newest_ms, Date::Long)), 12.0, REGULAR, t.muted);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(Button::new(if open { "close" } else { "review" }).small().link()).clicked() {
                                toggle = Some(u.user);
                            }
                        });
                    });
                    if open {
                        self.reported(ui, u, t);
                    }
                });
            }
        });
        if let Some(user) = toggle {
            self.open = if self.open == Some(user) { None } else { Some(user) };
            (self.posts, self.typed, self.q, self.error) = (None, String::new(), String::new(), None);
            self.picked.clear();
            self.block.clear();
            self.other.clear();
            self.load_posts(&ctx);
        }
    }

    /// `Reported`: what one account reported, and what to do about it.
    fn reported(&mut self, ui: &mut Ui, user: &ReportUser, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let list = self.posts.clone().unwrap_or_default();
        let mut search = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let width = (ui.available_width() - 260.0).max(160.0);
            let field = Field::new(&mut self.typed).hint(&format!("search {}'s reported posts by tags", user.user_name)).width(width).id(Id::unique(("reported-search", user.user))).show(ui);
            // Enter on a lit suggestion takes it; otherwise it searches
            let took = self.searching.under(ui.ctx(), &field, &mut self.typed, Sep::Space, true);
            let entered = !took && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add(Button::new("search").small()).clicked() || entered {
                search = Some(self.typed.trim().to_string());
            }
            if !self.q.is_empty() && ui.add(Button::new("show all").small()).clicked() {
                self.typed.clear();
                search = Some(String::new());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let all = !list.is_empty() && self.picked.len() == list.len();
                if ui.add(Button::new(if all { "pick none" } else { "pick all" }).small().enabled(!list.is_empty())).clicked() {
                    self.picked = if all { BTreeSet::new() } else { list.iter().map(|p| p.file).collect() };
                }
            });
        });
        if let Some(q) = search {
            self.q = q;
            self.load_posts(&ctx);
        }
        if list.is_empty() {
            let words = if self.posts.is_none() { "loading" } else if self.q.is_empty() { "nothing left to review" } else { "none of the reported posts match" };
            kit::say(ui, words, 12.5, REGULAR, t.muted);
        }
        let mut open = None;
        // `.reported-grid`: the thumbnail, the tags named and what was said under it
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for p in &list {
                let picked = self.picked.contains(&p.file);
                let (rect, response) = ui.allocate_exact_size(vec2(140.0, 184.0), Sense::click());
                ui.painter().rect_filled(rect, 10.0, if picked { t.select_soft() } else { t.card_soft });
                ui.painter().rect_stroke(rect, 10.0, Stroke::new(if picked { 2.0 } else { 1.0 }, if picked { t.select() } else { t.line }), StrokeKind::Inside);
                let frame = Rect::from_min_size(rect.min + vec2(6.0, 6.0), vec2(128.0, 128.0));
                if let Some(Some(texture)) = self.thumbs.get(&p.file) {
                    let size = texture.resolution_vec2();
                    let fit = (frame.width() / size.x).min(frame.height() / size.y);
                    ui.painter().image(texture.id(), Rect::from_center_size(frame.center(), size * fit), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                let clip = ui.painter().with_clip_rect(Rect::from_min_max(pos2(rect.left() + 6.0, frame.bottom()), rect.max - vec2(6.0, 4.0)).intersect(ui.clip_rect()));
                let named = if p.tags.is_empty() { "no tags named".to_string() } else { p.tags.join(", ") };
                let g = text::line(ui.ctx(), &named, 11.5, SEMIBOLD, t.text, 1.3);
                clip.galley(pos2(rect.left() + 6.0, frame.bottom() + 6.0), g, t.text);
                if !p.reason.is_empty() {
                    let g = text::line(ui.ctx(), &p.reason, 11.5, REGULAR, t.muted, 1.3);
                    clip.galley(pos2(rect.left() + 6.0, frame.bottom() + 24.0), g, t.muted);
                }
                let said = [named, p.reason.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{b7} ");
                kit::tooltip(ui, &response, &format!("post {} \u{b7} {said}", p.file));
                // `.reported-open`: the file whole, in the viewer
                let g = text::line(ui.ctx(), "open", 11.0, SEMIBOLD, t.text, 1.3);
                let pill = Rect::from_min_size(pos2(frame.right() - g.size().x - 14.0, frame.top() + 2.0), g.size() + vec2(14.0, 4.0));
                let opener = ui.interact(pill, Id::unique(("reported-open", p.file)), Sense::click());
                ui.painter().rect_filled(pill, pill.height() / 2.0, if opener.hovered() { t.card } else { t.card.gamma_multiply(0.82) });
                ui.painter().galley(pill.min + vec2(7.0, 2.0), g, t.text);
                kit::tooltip(ui, &opener, "open the file in the viewer");
                if opener.clicked() {
                    open = Some(p.file);
                } else if response.clicked() && !self.picked.remove(&p.file) {
                    self.picked.insert(p.file);
                }
            }
        });
        if let Some(file) = open {
            self.open_file(&ctx, file, list.iter().map(|p| p.file).collect());
        }
        if let Some(e) = &self.error {
            wrapped(ui, e, 12.5, t.danger);
        }
        // the tags the picked reports named, the most named first
        let mut named: Vec<(String, usize)> = Vec::new();
        for tag in list.iter().filter(|p| self.picked.contains(&p.file)).flat_map(|p| &p.tags) {
            match named.iter_mut().find(|n| n.0 == *tag) {
                Some(n) => n.1 += 1,
                None => named.push((tag.clone(), 1)),
            }
        }
        named.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        // a tag no picked report names any more is no longer picked to block
        self.block.retain(|tag| named.iter().any(|n| n.0 == *tag));
        if !self.picked.is_empty() {
            note(ui, &format!("to block tags for {} on the booru: {}", user.user_name, if named.is_empty() { "type any tag" } else { "pick from the tags the picked reports name, or type any other" }), t);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (tag, n) in &named {
                    let on = self.block.contains(tag);
                    let label = if named.len() > 1 && self.picked.len() > 1 { format!("{tag} ({n})") } else { tag.clone() };
                    let button = Button::new(&label).small();
                    if ui.add(if on { button.primary() } else { button }).clicked() && !self.block.remove(tag) {
                        self.block.insert(tag.clone());
                    }
                }
            });
            let r = Field::new(&mut self.other).hint("any other tag to block (separate with spaces, use _ inside a tag)").width(ui.available_width()).id(Id::unique(("reported-other", user.user))).show(ui);
            self.blocking.under(ui.ctx(), &r, &mut self.other, Sep::Space, false);
        }
        let mut to_block: Vec<String> = self.block.iter().cloned().collect();
        for tag in tags_of(&self.other) {
            if !to_block.contains(&tag) {
                to_block.push(tag);
            }
        }
        let none = self.picked.is_empty() || self.busy;
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            kit::say(ui, &format!("{} picked", self.picked.len()), 12.0, REGULAR, t.muted);
            let response = ui.add(Button::new("dismiss").small().enabled(!none));
            kit::tooltip(ui, &response, "leave the posts as they are and clear the reports");
            if response.clicked() {
                action = Some(ReportAction::Dismiss);
            }
            let response = ui.add(Button::new(&format!("block {} for {}", if self.picked.len() == 1 { "this image" } else { "these images" }, user.user_name)).small().primary().enabled(!none));
            kit::tooltip(ui, &response, &format!("hide the picked posts from {} on the booru, and nobody else", user.user_name));
            if response.clicked() {
                action = Some(ReportAction::Blacklist);
            }
            let what = match to_block.len() {
                0 => "a tag".to_string(),
                1 => "the tag".to_string(),
                n => format!("{n} tags"),
            };
            let response = ui.add(Button::new(&format!("block {what} for {}", user.user_name)).small().primary().enabled(!none && !to_block.is_empty()));
            kit::tooltip(ui, &response, if to_block.is_empty() { "pick or type the tags to block above" } else { "hide every post with one of these tags from the account on the booru, and nobody else" });
            if response.clicked() {
                action = Some(ReportAction::BlockTags);
            }
            let response = ui.add(Button::new("delete").small().danger().enabled(!none));
            kit::tooltip(ui, &response, "send the posts to the trash: gone for everyone");
            if response.clicked() {
                action = Some(ReportAction::Remove);
            }
        });
        if let Some(action) = action {
            let (id, name) = (user.user, user.user_name.clone());
            let tags = if action == ReportAction::BlockTags { to_block } else { Vec::new() };
            let body = ResolveReportsBody { files: self.picked.iter().copied().collect(), action, tags: tags.clone() };
            self.busy = true;
            spawn(&self.client, &self.tx, &ctx, move |c| {
                ReportMsg::Resolved(c.resolve_reports(id, &body).map_err(|e| e.to_string()).map(|files| {
                    let n = posts(files as usize);
                    match action {
                        ReportAction::Remove => format!("deleted {n}"),
                        ReportAction::Blacklist => format!("blocked {n} for {name}"),
                        ReportAction::BlockTags => format!("blocked {} for {name}", tags.join(", ")),
                        ReportAction::Dismiss => format!("dismissed {n}"),
                    }
                }))
            });
        }
    }
}

// ------------------------------------------------------------ requests

enum RequestMsg {
    Loaded(Option<Vec<SubRequestInfo>>, Vec<SubscriptionInfo>),
    Done(Result<String, String>),
}

/// Requests people made on the booru for the library to subscribe to
/// something: accept (optionally adding the query to one of the
/// subscriptions in the same step) or deny, with a word back either way.
pub struct RequestsCard {
    client: Client,
    tx: mpsc::Sender<RequestMsg>,
    rx: mpsc::Receiver<RequestMsg>,
    /// None: not read yet, or this key may not see them (the card stays away).
    requests: Option<Vec<SubRequestInfo>>,
    subs: Vec<SubscriptionInfo>,
    asked: Instant,
    /// For each waiting request: the word back, and which subscription
    /// to add it to (0: none).
    forms: HashMap<u64, (String, usize)>,
    decided: bool,
    busy: bool,
    error: Option<String>,
    said: Option<String>,
}

impl RequestsCard {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let card = Self { client, tx, rx, requests: None, subs: Vec::new(), asked: Instant::now(), forms: HashMap::new(), decided: false, busy: false, error: None, said: None };
        card.load(ctx);
        card
    }

    fn load(&self, ctx: &Context) {
        spawn(&self.client, &self.tx, ctx, |c| RequestMsg::Loaded(c.sub_requests(true).ok(), c.subscriptions().unwrap_or_default()));
    }

    pub fn take_said(&mut self) -> Option<String> {
        self.said.take()
    }

    fn act(&mut self, ctx: &Context, done: String, work: impl FnOnce(&Client) -> hyrust_client::Result<()> + Send + 'static) {
        self.busy = true;
        spawn(&self.client, &self.tx, ctx, move |c| RequestMsg::Done(work(c).map(|()| done).map_err(|e| e.to_string())));
    }

    pub fn ui(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                RequestMsg::Loaded(requests, subs) => (self.requests, self.subs) = (requests, subs),
                RequestMsg::Done(done) => {
                    self.busy = false;
                    match done {
                        Ok(said) => (self.error, self.said) = (None, Some(said)),
                        Err(e) => self.error = Some(e),
                    }
                    self.load(&ctx);
                }
            }
        }
        if self.asked.elapsed() >= EVERY {
            self.asked = Instant::now();
            self.load(&ctx);
        }
        let Some(requests) = self.requests.clone() else { return };
        let (waiting, decided): (Vec<&SubRequestInfo>, Vec<&SubRequestInfo>) = requests.iter().partition(|r| r.status == SubRequestStatus::Pending);
        let mut names = vec!["accept without adding it".to_string()];
        names.extend(self.subs.iter().map(|s| format!("add to {}", s.name)));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (mut decide, mut remove) = (None, None);
        kit::attention_card(ui, 16.0, !waiting.is_empty(), |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            head(ui, "subscription requests", waiting.len(), &if waiting.is_empty() { t.clone() } else { t.on_gradient() });
            if waiting.is_empty() {
                kit::say(ui, "no requests are waiting", 12.5, REGULAR, t.muted);
            }
            for r in &waiting {
                let form = self.forms.entry(r.id).or_default();
                row(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        kit::say(ui, &r.user_name, 13.0, BOLD, t.text);
                        kit::say(ui, "asks for", 13.0, REGULAR, t.text);
                        let g = text::mono(ui.ctx(), &r.query, 12.0, REGULAR, t.text, 0.0, 0.0);
                        let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                        ui.painter().galley(rect.min, g, t.text);
                        kit::say(ui, "on", 13.0, REGULAR, t.text);
                        kit::say(ui, &r.site, 13.0, BOLD, t.text);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| kit::say(ui, &date(r.created_ms, Date::Long), 12.0, REGULAR, t.muted));
                    });
                    if !r.note.is_empty() {
                        note(ui, &r.note, t);
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if names.len() > 1 {
                            form.1 = form.1.min(names.len() - 1);
                            kit::select(ui, &format!("request-into-{}", r.id), &mut form.1, &names, 240.0);
                        }
                        let width = (ui.available_width() - 150.0).max(120.0);
                        Field::new(&mut form.0).hint("a word back (optional)").width(width).id(Id::unique(("request-reply", r.id))).show(ui);
                        if ui.add(Button::new("accept").small().primary().enabled(!self.busy)).clicked() {
                            decide = Some(((*r).clone(), true));
                        }
                        if ui.add(Button::new("deny").small().enabled(!self.busy)).clicked() {
                            decide = Some(((*r).clone(), false));
                        }
                    });
                });
            }
            if let Some(e) = &self.error {
                wrapped(ui, e, 12.5, t.danger);
            }
            if !decided.is_empty() {
                // `details.requests-decided`
                if ui.add(Button::new(&format!("{} decided ({})", if self.decided { "hide" } else { "show" }, decided.len())).small().link()).clicked() {
                    self.decided = !self.decided;
                }
                for r in decided.iter().filter(|_| self.decided) {
                    row(ui, t, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let (word, ink) = if r.status == SubRequestStatus::Accepted { ("accepted", STATE_GOOD) } else { ("denied", t.danger) };
                            kit::say(ui, word, 12.0, BOLD, ink);
                            kit::say(ui, &format!("{}:", r.user_name), 13.0, BOLD, t.text);
                            let g = text::mono(ui.ctx(), &r.query, 12.0, REGULAR, t.text, 0.0, 0.0);
                            let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                            ui.painter().galley(rect.min, g, t.text);
                            kit::say(ui, &format!("on {}", r.site), 13.0, REGULAR, t.text);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(Button::new("remove").small().enabled(!self.busy)).clicked() {
                                    remove = Some(r.id);
                                }
                                let by = r.decided_by.as_ref().map_or(String::new(), |by| format!("by {by} "));
                                kit::say(ui, &format!("{by}{}", r.decided_ms.map_or(String::new(), |ms| date(ms, Date::Long))), 12.0, REGULAR, t.muted);
                            });
                        });
                        if !r.reply.is_empty() {
                            note(ui, &format!("reply: {}", r.reply), t);
                        }
                    });
                }
            }
        });
        if let Some((r, accept)) = decide {
            let (reply, into) = self.forms.remove(&r.id).unwrap_or_default();
            let into = if accept { into.checked_sub(1).and_then(|i| self.subs.get(i)).cloned() } else { None };
            let done = if accept { format!("accepted {}'s request{}", r.user_name, into.as_ref().map_or(String::new(), |s| format!(" and added it to {}", s.name))) } else { format!("denied {}'s request", r.user_name) };
            self.act(&ctx, done, move |c| {
                if let Some(sub) = &into
                    && !sub.queries.iter().any(|q| q.text.eq_ignore_ascii_case(&r.query))
                {
                    let mut body = to_body(sub);
                    body.queries.push(QueryBody { text: r.query.clone(), name: String::new(), tags: Vec::new(), paused: false });
                    c.update_subscription(sub.id, &body)?;
                }
                c.decide_request(r.id, &SubRequestDecision { accept, reply, subscription: into.map(|s| s.id) })
            });
        }
        if let Some(id) = remove {
            self.act(&ctx, "removed the request from the list".to_string(), move |c| c.delete_request(id));
        }
    }
}

// ------------------------------------------------------------ identity

enum IdentityMsg {
    Loaded(Option<Box<IdentitySettings>>),
    Saved(Result<Box<IdentitySettings>, String>),
}

/// A role map's three group lists, as typed.
#[derive(Default)]
struct Groups([String; 3]);

impl Groups {
    fn of(map: &RoleMap) -> Self {
        Self([map.admins.join(", "), map.moderators.join(", "), map.users.join(", ")])
    }
}

/// The owner's choice of where accounts may come from besides signing
/// up here: a trusted reverse proxy's headers, an OpenID Connect
/// provider, and services that push accounts through the sync API.
/// Whoever controls these controls who is an admin, so only the owner
/// is shown this card.
pub struct IdentityCard {
    client: Client,
    tx: mpsc::Sender<IdentityMsg>,
    rx: mpsc::Receiver<IdentityMsg>,
    current: Option<IdentitySettings>,
    draft: Option<IdentitySettings>,
    oidc_groups: Groups,
    proxy_groups: Groups,
    trusted: String,
    ca: bool,
    busy: bool,
    error: Option<String>,
    said: Option<String>,
}

impl IdentityCard {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let card = Self { client, tx, rx, current: None, draft: None, oidc_groups: Groups::default(), proxy_groups: Groups::default(), trusted: String::new(), ca: false, busy: false, error: None, said: None };
        spawn(&card.client, &card.tx, ctx, |c| IdentityMsg::Loaded(c.identity_settings().ok().map(Box::new)));
        card
    }

    pub fn take_said(&mut self) -> Option<String> {
        self.said.take()
    }

    fn take(&mut self, s: IdentitySettings) {
        (self.oidc_groups, self.proxy_groups, self.trusted) = (Groups::of(&s.oidc.roles), Groups::of(&s.proxy.roles), s.proxy.trusted.join(", "));
        (self.current, self.draft) = (Some(s.clone()), Some(s));
    }

    pub fn ui(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                IdentityMsg::Loaded(Some(s)) => self.take(*s),
                IdentityMsg::Loaded(None) => {}
                IdentityMsg::Saved(saved) => {
                    self.busy = false;
                    match saved {
                        Ok(s) => {
                            self.take(*s);
                            (self.error, self.said) = (None, Some("sign-in services saved".to_string()));
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
            }
        }
        let server = self.client.server().trim_end_matches('/').to_string();
        let dirty = self.draft != self.current;
        let Some(s) = &mut self.draft else { return };
        let mut save = false;
        let title = |ui: &mut Ui, words: &str| drop(kit::say(ui, words, 13.0, BOLD, t.text));
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "sign-in services", 14.0, BOLD, t.text);
            note(ui, "Let another service decide who people are and what role they have. Accounts it vouches for appear in the list with their source; their roles change there, not here. Nobody becomes owner this way.", t);
            let full = ui.available_width();
            let half = (full - 12.0) / 2.0;
            let two = |ui: &mut Ui, a: (&str, &mut String, &str, bool), b: (&str, &mut String, &str, bool), salt: &str| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for (n, (label, value, hint, secret)) in [a, b].into_iter().enumerate() {
                        let field = Field::new(value).hint(hint).width(half).id(Id::unique((salt, n)));
                        kit::labelled_field(ui, label, if secret { field.password() } else { field });
                    }
                });
            };

            title(ui, "OpenID Connect");
            let o = &mut s.oidc;
            kit::checkbox(ui, &mut o.enabled, "offer single sign-on (Authentik, Keycloak, Authelia, Zitadel, Google \u{2026})");
            kit::labelled_field(ui, "issuer", Field::new(&mut o.issuer).hint("https://auth.example.net/application/o/hyrust").width(full).id(Id::unique("identity-issuer")));
            let stored = if o.has_secret { "stored; type to replace" } else { "" };
            two(ui, ("client id", &mut o.client_id, "", false), ("client secret", &mut o.client_secret, stored, true), "identity-client");
            kit::labelled_field(ui, "this server's public URL", Field::new(&mut o.public_url).hint(&server).width(full).id(Id::unique("identity-public")));
            kit::labelled_field(ui, "the booru's public URL (for single sign-on on the booru too)", Field::new(&mut o.booru_url).hint("https://booru.example.net").width(full).id(Id::unique("identity-booru")));
            let callback = format!("{}/api/v1/auth/oidc/callback", if o.public_url.trim().is_empty() { &server } else { o.public_url.trim().trim_end_matches('/') });
            let booru = o.booru_url.trim().trim_end_matches('/');
            note(ui, &if booru.is_empty() { format!("Register this redirect URI with the provider: {callback}") } else { format!("Register these redirect URIs with the provider: {callback} and {booru}/auth/oidc/callback") }, t);
            two(ui, ("name claim", &mut o.username_claim, "", false), ("groups claim", &mut o.groups_claim, "", false), "identity-claims");
            two(ui, ("scopes", &mut o.scopes, "", false), ("button label", &mut o.label, "", false), "identity-scopes");
            role_map(ui, &mut o.roles, &mut self.oidc_groups, "identity-oidc-groups", full);
            if ui.add(Button::new(if self.ca { "hide the provider's private CA" } else { "provider on a private CA" }).small().link()).clicked() {
                self.ca = !self.ca;
            }
            if self.ca {
                kit::text_area(ui, &mut o.ca_pem, "-----BEGIN CERTIFICATE-----", Some(full), 4);
            }

            title(ui, "trusted proxy headers");
            let p = &mut s.proxy;
            kit::checkbox(ui, &mut p.enabled, "believe a reverse proxy that has already signed people in");
            if kit::labelled_field(ui, "proxy addresses (IPs or CIDR ranges)", Field::new(&mut self.trusted).hint("127.0.0.1, 172.16.0.0/12").width(full).id(Id::unique("identity-trusted"))).changed() {
                p.trusted = list_of(&self.trusted);
            }
            two(ui, ("user header", &mut p.user_header, "", false), ("groups header", &mut p.groups_header, "", false), "identity-headers");
            note(ui, "Only list the proxy itself: anyone who can connect from these addresses can claim to be anyone.", t);
            role_map(ui, &mut p.roles, &mut self.proxy_groups, "identity-proxy-groups", full);

            title(ui, "role sync");
            note(ui, "A service with its own user list pushes accounts and roles to POST /api/v1/accounts/sync with an access key registered here.", t);
            let mut remove = None;
            let unit = ((full - 200.0 - 70.0 - 24.0) / 2.0).max(100.0);
            for (i, source) in s.sync.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    Field::new(&mut source.name).hint("name").width(unit).id(Id::unique(("identity-sync-name", i))).show(ui);
                    Field::new(&mut source.key_prefix).hint("key prefix (8)").width(unit).id(Id::unique(("identity-sync-key", i))).show(ui);
                    const UP_TO: [(Role, &str); 3] = [(Role::User, "up to user"), (Role::Moderator, "up to moderator"), (Role::Admin, "up to admin")];
                    let mut at = UP_TO.iter().position(|r| r.0 == source.max_role).unwrap_or(0);
                    if kit::select(ui, &format!("identity-sync-role-{i}"), &mut at, &UP_TO.map(|r| r.1), 200.0) {
                        source.max_role = UP_TO[at].0;
                    }
                    if ui.add(Button::new("remove").small().link()).clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                s.sync.remove(i);
            }
            if ui.add(Button::new("add a sync source").small()).clicked() {
                s.sync.push(SyncSource { name: String::new(), key_prefix: String::new(), max_role: Role::User });
            }
            save = ui.add(Button::new(if self.busy { "saving\u{2026}" } else { "save sign-in services" }).primary().enabled(dirty && !self.busy)).clicked();
            if let Some(e) = &self.error {
                wrapped(ui, e, 12.5, t.danger);
            }
        });
        if save && let Some(body) = self.draft.clone() {
            self.busy = true;
            spawn(&self.client, &self.tx, &ctx, move |c| IdentityMsg::Saved(c.set_identity_settings(&body).map(Box::new).map_err(|e| e.to_string())));
        }
    }
}

/// `RoleMapFields`: the groups that make an admin, a moderator, a user,
/// and whether people in none of them are refused.
fn role_map(ui: &mut Ui, map: &mut RoleMap, typed: &mut Groups, salt: &str, width: f32) {
    for (n, (label, hint)) in [("admins: groups", "e.g. hyrust-admins"), ("moderators: groups", "e.g. hyrust-mods"), ("users: groups", "e.g. family, friends")].into_iter().enumerate() {
        if kit::labelled_field(ui, label, Field::new(&mut typed.0[n]).hint(hint).width(width).id(Id::unique((salt, n)))).changed() {
            let list = list_of(&typed.0[n]);
            match n {
                0 => map.admins = list,
                1 => map.moderators = list,
                _ => map.users = list,
            }
        }
    }
    kit::checkbox(ui, &mut map.require_group, "refuse people in none of these groups (otherwise they are users)");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_maps_groups_are_typed_as_lists() {
        let map = RoleMap { admins: vec!["hyrust-admins".to_string()], moderators: Vec::new(), users: vec!["family".to_string(), "friends".to_string()], require_group: true };
        let typed = Groups::of(&map);
        assert_eq!(typed.0, ["hyrust-admins".to_string(), String::new(), "family, friends".to_string()]);
        assert_eq!(list_of(&typed.0[2]), map.users);
        assert_eq!((posts(1).as_str(), posts(3).as_str()), ("1 post", "3 posts"));
    }
}
