//! The management view's subscriptions page (`SubscriptionsPage.tsx`): a
//! stack of collection panels, each one header row until it is opened,
//! and at the side a log of checks, failures first.
//!
//! A collection is a site (a downloader) and the things followed there;
//! its timing, limits, tags and route are settings. Following something
//! new is one line in the open panel. Everything is asked for on other
//! threads and answered through a channel the page reads each frame.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Context, Frame, Id, Layout, Margin, Rect, Sense, Shape, Stroke, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{ImportJobParams, InboxScope, JobInfo, JobState, QueryBody, SearchRequest, SortField, SubscriptionBody, SubscriptionInfo, SubscriptionQuery, SubscriptionRun};
use hyrust_client::Client;

use crate::kit::paint::{self, corner};
use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD, SMALL};
use crate::kit::tokens::{self, RADIUS, Tokens, mix};
use crate::kit::{self, Button, Field, MenuItem, MenuSection};
use crate::suggest::{Sep, Suggest};
use crate::share::{self, Shared};

/// `PERIODS`: how often a collection's queries are checked.
const PERIODS: [(u64, &str); 7] = [
    (0, "automatically, by how much it finds"),
    (3600, "every hour"),
    (6 * 3600, "every 6 hours"),
    (12 * 3600, "every 12 hours"),
    (86400, "daily"),
    (3 * 86400, "every 3 days"),
    (7 * 86400, "weekly"),
];
/// The days the strip of checks covers.
const STRIP_DAYS: f64 = 90.0;
/// How long a query shown from the log stays lit.
const FLASH: Duration = Duration::from_secs(5);
/// How often the collections are asked for again: while one is being
/// checked, and otherwise.
const LIVE: Duration = Duration::from_secs(5);
const IDLE: Duration = Duration::from_secs(60);

enum Msg {
    Subs(Result<Vec<SubscriptionInfo>, String>),
    Jobs(Vec<JobInfo>),
    Gugs(Vec<String>),
    Routes(Vec<String>),
    /// Something asked of the server is done; a new collection's id.
    Done(Result<Option<u64>, String>),
    /// A collection's file was chosen and read (none: the dialog was closed).
    Shared(Result<Option<Shared>, String>),
    /// A collection was saved as a file: where (none: the dialog was closed).
    Exported(Result<Option<PathBuf>, String>),
    /// A run's files were removed: how many.
    Discarded(Result<usize, String>),
}

/// What was pressed while the page was drawn, done after it.
enum Act {
    Toggle(u64),
    Run(u64, Option<usize>),
    Pause(u64),
    Resume(u64),
    Save(u64, SubscriptionBody),
    Delete(u64),
    Create(SubscriptionBody),
    /// Take failed checks off "needs attention": one, or all of a collection's.
    Clear(u64, Option<u64>),
    Reveal(u64, String),
    /// Open a run's files as a page: the job and what to call the page.
    Open(u64, String),
    /// Ask whether a run's files should be removed, and remove them.
    AskDiscard(u64, String),
    Discard(u64),
    /// Save a collection as a file to send to somebody.
    Export(u64),
}

/// A collection somebody sent, read from its file and waiting for a
/// decision: join one of the collections kept for its site, or become
/// one of its own.
struct ImportForm {
    shared: Shared,
    /// 0: add it to a collection there is; 1: a new one.
    how: usize,
    into: Option<u64>,
    name: String,
    paused: bool,
}

#[derive(Default)]
struct FollowForm {
    text: String,
    name: String,
    tags: String,
    more: bool,
}

struct SettingsForm {
    name: String,
    /// The sites to choose from: the working ones, and this collection's own.
    gugs: Vec<String>,
    gug: usize,
    /// The timings to choose from, in seconds, and which is chosen.
    periods: Vec<(u64, String)>,
    period: usize,
    initial: String,
    periodic: String,
    tags: String,
    archived: bool,
    route: usize,
}

#[derive(Default)]
struct NewForm {
    name: String,
    gug: usize,
    route: usize,
    query: String,
}

pub struct SubscriptionsPage {
    client: Client,
    /// The tags offered under the fields that tag what comes down.
    suggest: Suggest,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    subs: Option<Arc<Vec<SubscriptionInfo>>>,
    asked: Option<Instant>,
    asking: bool,
    jobs: Arc<Vec<JobInfo>>,
    /// The sites with a working parser, and the server's routes by name.
    gugs: Vec<String>,
    routes: Vec<String>,
    open: HashSet<u64>,
    /// A query shown from the log: its collection, its text, since when,
    /// and whether it has been scrolled to.
    flash: Option<(u64, String, Instant, bool)>,
    creating: bool,
    new: NewForm,
    settings: Option<(u64, SettingsForm)>,
    follow: HashMap<u64, FollowForm>,
    /// The query being edited: its collection, its place, and the form.
    editing: Option<(u64, usize, FollowForm)>,
    menu: Option<(u64, usize)>,
    runs_open: HashSet<u64>,
    confirm_delete: Option<u64>,
    busy: bool,
    error: Option<String>,
    /// What the last thing done came to, and what to say when the thing
    /// being done now has worked.
    notice: Option<String>,
    after: Option<String>,
    /// A collection read from a file, and whether a file dialog is open.
    shared: Option<ImportForm>,
    choosing: bool,
    /// The run whose files are asked about: its job and what it is called.
    discarding: Option<(u64, String)>,
    /// A run whose files were asked to be opened as a page.
    opened: Option<(u64, String)>,
}

impl SubscriptionsPage {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let page = Self {
            suggest: Suggest::tags(client.clone(), false),
            client,
            tx,
            rx,
            subs: None,
            asked: None,
            asking: false,
            jobs: Arc::new(Vec::new()),
            gugs: Vec::new(),
            routes: Vec::new(),
            open: HashSet::new(),
            flash: None,
            creating: false,
            new: NewForm::default(),
            settings: None,
            follow: HashMap::new(),
            editing: None,
            menu: None,
            runs_open: HashSet::new(),
            confirm_delete: None,
            busy: false,
            error: None,
            notice: None,
            after: None,
            shared: None,
            choosing: false,
            discarding: None,
            opened: None,
        };
        page.run(ctx, |client| Msg::Gugs(client.downloaders().map(|d| d.gugs.into_iter().filter(|g| g.functional).map(|g| g.name).collect()).unwrap_or_default()));
        // only an administrator may read the network settings; others get the default route
        page.run(ctx, |client| Msg::Routes(client.network().map(|n| n.settings.routes.into_iter().map(|r| r.name).collect()).unwrap_or_default()));
        page
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&client));
            ctx.request_repaint();
        });
    }

    /// The status bar's line.
    pub fn status(&self) -> String {
        let Some(list) = &self.subs else { return "subscriptions".to_string() };
        let queries: usize = list.iter().map(|s| s.queries.len()).sum();
        let running = list.iter().flat_map(|s| &s.queries).filter(|q| q.last_status == "running").count();
        let mut line = format!("subscriptions: {} \u{b7} {queries} queries", list.len());
        if running > 0 {
            line.push_str(&format!(" \u{b7} {running} checking now"));
        }
        line
    }

    pub fn loading(&self) -> bool {
        self.busy
    }

    /// A run (its job and a name) whose files should be opened as a page.
    pub fn take_opened(&mut self) -> Option<(u64, String)> {
        self.opened.take()
    }

    /// The server said a subscription changed: ask for them again now.
    pub fn nudge(&mut self) {
        self.asked = None;
    }

    /// How many collections there are, for the tab.
    pub fn count(&self) -> Option<usize> {
        self.subs.as_ref().map(|s| s.len())
    }

    fn poll(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Subs(answer) => {
                    self.asking = false;
                    match answer {
                        Ok(list) => self.subs = Some(Arc::new(list)),
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Jobs(jobs) => self.jobs = Arc::new(jobs),
                Msg::Gugs(gugs) => self.gugs = gugs,
                Msg::Routes(routes) => self.routes = routes,
                Msg::Done(answer) => {
                    self.busy = false;
                    self.asked = None;
                    match answer {
                        Ok(made) => {
                            self.error = None;
                            if let Some(said) = self.after.take() {
                                self.notice = Some(said);
                            }
                            if let Some(id) = made {
                                self.creating = false;
                                self.new = NewForm::default();
                                self.open.insert(id);
                            }
                        }
                        Err(e) => (self.error, self.after) = (Some(e), None),
                    }
                }
                Msg::Shared(answer) => {
                    self.choosing = false;
                    match answer {
                        Ok(Some(shared)) => {
                            self.error = None;
                            let same = self.same_site(&shared);
                            self.shared = Some(ImportForm { how: usize::from(same.is_empty()), into: same.first().copied(), name: shared.name.clone(), paused: true, shared });
                        }
                        Ok(None) => {}
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Exported(answer) => {
                    self.choosing = false;
                    match answer {
                        Ok(Some(path)) => (self.error, self.notice) = (None, Some(format!("saved to {}", path.display()))),
                        Ok(None) => {}
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Discarded(answer) => {
                    self.busy = false;
                    self.asked = None;
                    match answer {
                        Ok(n) => (self.error, self.notice) = (None, Some(format!("removed {n} file{} from that run", if n == 1 { "" } else { "s" }))),
                        Err(e) => self.error = Some(e),
                    }
                }
            }
        }
    }

    /// The downloader of this server that `shared` is for, if it has one.
    fn site_of(&self, shared: &Shared) -> Option<String> {
        self.gugs.iter().find(|g| g.to_lowercase() == shared.site.to_lowercase()).cloned()
    }

    /// The collections kept for the site `shared` is for.
    fn same_site(&self, shared: &Shared) -> Vec<u64> {
        let Some(site) = self.site_of(shared) else { return Vec::new() };
        self.subs.as_ref().map(|list| list.iter().filter(|s| s.gug.to_lowercase() == site.to_lowercase()).map(|s| s.id).collect()).unwrap_or_default()
    }

    /// Read the collection file at `path` (chosen, or dropped on the page).
    fn read_shared(&self, ctx: &Context, path: PathBuf) {
        self.run(ctx, move |_| Msg::Shared(read_collection(&path).map(Some)));
    }

    fn refresh(&mut self, ctx: &Context) {
        let live = self.subs.as_ref().is_some_and(|list| list.iter().flat_map(|s| &s.queries).any(|q| q.last_status == "running"));
        let every = if live { LIVE } else { IDLE };
        if !self.asking && self.asked.is_none_or(|at| at.elapsed() >= every) {
            (self.asking, self.asked) = (true, Some(Instant::now()));
            self.run(ctx, |client| Msg::Subs(client.subscriptions().map_err(|e| e.to_string())));
            // a failed check's reason, and what a running one is doing, are on its job
            self.run(ctx, |client| Msg::Jobs(client.jobs().unwrap_or_default()));
        }
        ctx.request_repaint_after(every);
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        self.poll();
        self.refresh(ui.ctx());
        // a collection's file dropped on the page is read as one chosen
        if self.shared.is_none()
            && let Some(path) = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()))
        {
            self.read_shared(ui.ctx(), path);
        }
        let now = now_ms();
        let inner = Rect::from_min_max(space.min + vec2(24.0, 20.0), space.max - vec2(24.0, 8.0));
        let list = self.subs.clone();
        let mut acts = Vec::new();
        // the log at the side, gone in a narrow window
        let side_w = if inner.width() >= 1000.0 { 420.0 } else if inner.width() >= 760.0 { 300.0 } else { 0.0 };
        let main = if side_w > 0.0 {
            let side = Rect::from_min_max(inner.min, pos2(inner.left() + side_w, inner.bottom()));
            ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
                kit::scroll::page(ui, "subs-log", |ui| {
                    ui.spacing_mut().item_spacing.y = 12.0;
                    self.log(ui, list.as_deref().map_or(&[][..], |l| &l[..]), now, &mut acts);
                });
            });
            Rect::from_min_max(pos2(side.right() + 16.0, inner.top()), inner.max)
        } else {
            inner
        };
        ui.scope_builder(UiBuilder::new().max_rect(main), |ui| {
            kit::scroll::page(ui, "subs-inner", |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                match &list {
                    None => {
                        let t = kit::tokens(ui.ctx());
                        kit::say(ui, if self.error.is_some() { "the server did not answer" } else { "asking the server\u{2026}" }, 13.0, REGULAR, t.muted);
                        if let Some(error) = &self.error {
                            words(ui, error, SMALL, t.danger);
                        }
                    }
                    Some(list) => self.collections(ui, list, now, &mut acts),
                }
                ui.add_space(40.0);
            });
        });
        self.menus(ui.ctx(), list.as_deref().map_or(&[][..], |l| &l[..]), &mut acts);
        for act in acts {
            self.act(ui.ctx(), act);
        }
        if self.flash.as_ref().is_some_and(|f| f.2.elapsed() > FLASH) {
            self.flash = None;
        } else if self.flash.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
    }

    fn act(&mut self, ctx: &Context, act: Act) {
        let done = |r: Result<SubscriptionInfo, hyrust_client::ClientError>| Msg::Done(r.map(|_| None).map_err(|e| e.to_string()));
        match act {
            Act::Toggle(id) => {
                if !self.open.remove(&id) {
                    self.open.insert(id);
                }
                return;
            }
            Act::Open(job, name) => {
                self.opened = Some((job, name));
                return;
            }
            Act::AskDiscard(job, label) => {
                self.discarding = Some((job, label));
                return;
            }
            Act::Export(id) => {
                let Some(s) = self.subs.as_ref().and_then(|list| list.iter().find(|s| s.id == id)) else { return };
                if self.choosing {
                    return;
                }
                let (name, text) = (share::file_name(&s.name), share::to_text(&share::share_of(s)));
                let owner = crate::choose::owner();
                self.choosing = true;
                self.run(ctx, move |_| {
                    Msg::Exported(crate::choose::save(owner, "Save the collection to send to somebody", &name, "Hyrust collections", "*.json").and_then(|path| match path {
                        Some(path) => std::fs::write(&path, text).map(|()| Some(path)).map_err(|e| format!("the file could not be written: {e}")),
                        None => Ok(None),
                    }))
                });
                return;
            }
            Act::Discard(job) => self.run(ctx, move |client| Msg::Discarded(discard_run(client, job))),
            Act::Reveal(id, query) => {
                self.open.insert(id);
                self.flash = Some((id, query, Instant::now(), false));
                return;
            }
            Act::Run(id, query) => self.run(ctx, move |client| done(client.subscription_run(id, query))),
            Act::Pause(id) => self.run(ctx, move |client| done(client.subscription_action(id, "pause"))),
            Act::Resume(id) => self.run(ctx, move |client| done(client.subscription_action(id, "resume"))),
            Act::Save(id, body) => self.run(ctx, move |client| done(client.update_subscription(id, &body))),
            Act::Clear(id, started) => self.run(ctx, move |client| done(client.clear_subscription_failures(id, started))),
            Act::Delete(id) => self.run(ctx, move |client| Msg::Done(client.delete_subscription(id).map(|_| None).map_err(|e| e.to_string()))),
            Act::Create(body) => self.run(ctx, move |client| Msg::Done(client.create_subscription(&body).map(|s| Some(s.id)).map_err(|e| e.to_string()))),
        }
        self.busy = true;
    }

    // ------------------------------------------------------------ the log

    /// `ActivityLog`: failed checks that nobody has cleared and no later
    /// check has settled, then every recent check, newest first.
    fn log(&mut self, ui: &mut Ui, list: &[SubscriptionInfo], now: u64, acts: &mut Vec<Act>) {
        let t = kit::tokens(ui.ctx());
        let mut entries: Vec<(&SubscriptionInfo, &SubscriptionRun)> = list.iter().flat_map(|s| s.history.iter().map(move |r| (s, r))).collect();
        entries.sort_by_key(|(_, r)| std::cmp::Reverse(r.started_ms));
        let failures: Vec<_> = entries
            .iter()
            .filter(|(s, r)| r.status == "failed" && !r.cleared && !s.history.iter().any(|o| o.query == r.query && o.started_ms > r.started_ms && (o.status == "done" || o.status == "bandwidth")))
            .take(10)
            .collect();
        kit::card(ui, 14.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                kit::say(ui, "needs attention", 13.0, BOLD, t.danger);
                if !failures.is_empty() {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(Button::new("clear all").link().small()).clicked() {
                            let subs: HashSet<u64> = failures.iter().map(|(s, _)| s.id).collect();
                            acts.extend(subs.into_iter().map(|id| Act::Clear(id, None)));
                        }
                    });
                }
            });
            if failures.is_empty() {
                kit::say(ui, "no failed checks", 12.5, REGULAR, t.muted);
            }
            for (s, r) in &failures {
                self.log_entry(ui, s, r, true, now, acts);
            }
        });
        kit::card(ui, 14.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            kit::say(ui, "recent checks", 13.0, BOLD, t.text);
            if entries.is_empty() {
                kit::say(ui, "nothing has been checked yet", 12.5, REGULAR, t.muted);
            }
            for (s, r) in entries.iter().take(40) {
                self.log_entry(ui, s, r, false, now, acts);
            }
        });
    }

    /// `.log-entry`: a check's state, what was checked (a press shows the
    /// query), when and how it went, and why it failed.
    fn log_entry(&self, ui: &mut Ui, s: &SubscriptionInfo, r: &SubscriptionRun, failure: bool, now: u64, acts: &mut Vec<Act>) {
        let t = kit::tokens(ui.ctx());
        let dot = match r.status.as_str() {
            "done" => tokens::STATE_GOOD,
            "running" => t.accent,
            "bandwidth" => t.muted,
            _ => t.danger,
        };
        let ground = ui.painter().add(Shape::Noop);
        let entry = Frame::NONE.inner_margin(Margin::symmetric(10, 7)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            // the buttons are pinned inside the row's right edge: a row
            // that ran past it widened the card, and every row after it
            let full = ui.available_width();
            let top = ui.cursor().min;
            let clear_w = 56.0;
            let width = (full - clear_w - 8.0).max(60.0);
            ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 1.0;
                let name = s.queries.iter().find(|q| q.text == r.query).map(|q| if q.name.is_empty() { q.text.as_str() } else { q.name.as_str() }).unwrap_or(&r.query);
                let label = clip(&format!("{}: {name}", s.name), 60);
                let g = text::line(ui.ctx(), &label, 12.5, BOLD, t.text, text::NORMAL);
                let (rect, what) = ui.allocate_exact_size(vec2(g.size().x.min(width), g.size().y), Sense::click());
                let ink = if what.hovered() { t.accent } else { t.text };
                ui.painter().with_clip_rect(rect).galley_with_override_text_color(rect.min, g, ink);
                if what.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if what.clicked() {
                    acts.push(Act::Reveal(s.id, r.query.clone()));
                }
                let how = match r.status.as_str() {
                    "done" => format!("{} new", r.new_files),
                    "bandwidth" => format!("{} new, then paused to stay within the download limits", r.new_files),
                    other => other.to_string(),
                };
                words(ui, &format!("{} \u{b7} {how}", fmt_ago(now, Some(r.started_ms))), SMALL, t.muted);
                let job_error = || self.jobs.iter().find(|j| j.id == r.job_id).and_then(|j| j.error.clone());
                if failure {
                    if let Some(why) = r.error.clone().or_else(job_error) {
                        words(ui, &clip(&why, 220), SMALL, t.danger);
                    }
                } else if r.status == "bandwidth"
                    && let Some(note) = &r.error
                {
                    // not a failure: which limit it was and when it carries on
                    words(ui, &clip(note, 220), SMALL, t.muted);
                }
            });
            let buttons = Rect::from_min_size(pos2(top.x + full - clear_w, top.y), vec2(clear_w, 0.0));
            ui.scope_builder(UiBuilder::new().max_rect(buttons).layout(Layout::top_down(Align::Max)), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let open = ui.add(Button::new("open").link().small());
                kit::tooltip(ui, &open, "open this run's files as a page");
                if open.clicked() {
                    acts.push(Act::Open(r.job_id, format!("{}: {}", s.name, r.query)));
                }
                if failure && ui.add(Button::new("clear").link().small()).clicked() {
                    acts.push(Act::Clear(s.id, Some(r.started_ms)));
                }
            });
        });
        });
        // how the check went washes in from the entry's left
        let mut washed = Vec::new();
        let painter = ui.painter().clone();
        let rect = entry.response.rect;
        let from = paint::lerp(Color32::TRANSPARENT, dot, 0.20);
        let reach = (rect.width() * 0.5).max(1.0);
        let mut mesh = egui::Mesh::default();
        let part = Rect::from_min_max(rect.min, pos2(rect.left() + reach, rect.bottom()));
        mesh.colored_vertex(part.left_top(), from);
        mesh.colored_vertex(part.right_top(), Color32::TRANSPARENT);
        mesh.colored_vertex(part.right_bottom(), Color32::TRANSPARENT);
        mesh.colored_vertex(part.left_bottom(), from);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        washed.push(Shape::mesh(mesh));
        painter.set(ground, Shape::Vec(washed));
    }

    // -------------------------------------------------------- collections

    fn collections(&mut self, ui: &mut Ui, list: &[SubscriptionInfo], now: u64, acts: &mut Vec<Act>) {
        let t = kit::tokens(ui.ctx());
        let queries: usize = list.iter().map(|s| s.queries.len()).sum();
        let show_new = self.creating || list.is_empty();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let count = format!("{} collection{} \u{b7} {queries} quer{}", list.len(), if list.len() == 1 { "" } else { "s" }, if queries == 1 { "y" } else { "ies" });
            kit::say(ui, &count, 12.5, REGULAR, t.muted);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !list.is_empty() && ui.add(Button::new("+ new collection").small().primary().enabled(!show_new)).clicked() {
                    self.creating = true;
                }
                let import = ui.add(Button::new("import").small().enabled(crate::choose::AVAILABLE && !self.choosing));
                kit::tooltip(ui, &import, "bring in a collection somebody exported and sent you (or drop its file here)");
                if import.clicked() {
                    self.choosing = true;
                    let owner = crate::choose::owner();
                    self.run(ui.ctx(), move |_| {
                        Msg::Shared(crate::choose::one(owner, "Import a collection", "Hyrust collections", "*.json").and_then(|path| path.map(|p| read_collection(&p)).transpose()))
                    });
                }
                if !list.is_empty() {
                    let all = self.open.len() >= list.len();
                    if ui.add(Button::new(if all { "collapse all" } else { "expand all" }).small()).clicked() {
                        self.open = if all { HashSet::new() } else { list.iter().map(|s| s.id).collect() };
                    }
                }
            });
        });
        if let Some(error) = &self.error {
            words(ui, error, SMALL, t.danger);
        }
        if let Some(notice) = &self.notice {
            words(ui, notice, SMALL, t.muted);
        }
        if show_new {
            self.new_collection(ui, list.is_empty(), acts);
        }
        for s in list {
            self.panel(ui, s, now, acts);
        }
    }

    /// `NewCollection`: a name, a site, and optionally the first thing to
    /// follow, so one form gets a subscription going.
    fn new_collection(&mut self, ui: &mut Ui, first: bool, acts: &mut Vec<Act>) {
        let t = kit::tokens(ui.ctx());
        kit::card(ui, 18.0, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            kit::say(ui, if first { "follow your first thing" } else { "new collection" }, 15.0, BOLD, t.text);
            words(ui, "A collection is one site and the things you follow there. Hyrust checks each one on its own, as often as it finds something new, and downloads only what it has not seen. Timing, limits and tags can be changed later in the collection's settings.", 12.5, t.muted);
            let third = ((ui.available_width() - 24.0) / 3.0).max(120.0);
            self.new.gug = self.new.gug.min(self.gugs.len().saturating_sub(1));
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.allocate_ui(vec2(third, 0.0), |ui| kit::labelled_field(ui, "name", Field::new(&mut self.new.name).hint("favourite artists").width(third)));
                ui.allocate_ui(vec2(third, 0.0), |ui| {
                    let names: Vec<&str> = self.gugs.iter().map(String::as_str).collect();
                    kit::labelled(ui, "site", |ui| kit::select(ui, "subs-new-gug", &mut self.new.gug, &names, third));
                });
                ui.allocate_ui(vec2(third, 0.0), |ui| {
                    let names = route_names(&self.routes);
                    kit::labelled(ui, "network route", |ui| kit::select(ui, "subs-new-route", &mut self.new.route, &names, third));
                });
            });
            kit::labelled_field(ui, "first thing to follow (optional)", Field::new(&mut self.new.query).hint("tags, an artist, a creator id\u{2026}"));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let gug = self.gugs.get(self.new.gug).cloned();
                let ready = !self.busy && !self.new.name.trim().is_empty() && gug.is_some();
                let query = self.new.query.trim().to_string();
                if ui.add(Button::new(if query.is_empty() { "create" } else { "create and follow" }).primary().enabled(ready)).clicked()
                    && let Some(gug) = gug
                {
                    acts.push(Act::Create(SubscriptionBody {
                        name: self.new.name.trim().to_string(),
                        gug,
                        queries: if query.is_empty() { Vec::new() } else { vec![QueryBody { text: query, name: String::new(), tags: Vec::new(), paused: false }] },
                        check_period_secs: 0,
                        initial_file_limit: 100,
                        periodic_file_limit: 100,
                        paused: false,
                        params: ImportJobParams { route: self.new.route.checked_sub(1).and_then(|at| self.routes.get(at)).cloned(), ..ImportJobParams::default() },
                    }));
                }
                if !first && ui.add(Button::new("cancel")).clicked() {
                    self.creating = false;
                }
            });
        });
    }

    /// `CollectionPanel`: the header that says how the collection is, and
    /// under it, when open, the box to follow something and its queries.
    fn panel(&mut self, ui: &mut Ui, s: &SubscriptionInfo, now: u64, acts: &mut Vec<Act>) {
        let t = kit::tokens(ui.ctx());
        let open = self.open.contains(&s.id);
        let state = collection_state(s);
        let tint = state.tint(&t);
        let checking = state == Collection::Checking;
        let settings_open = self.settings.as_ref().is_some_and(|(id, _)| *id == s.id);
        let far = ui.painter().add(Shape::Noop);
        let near = ui.painter().add(Shape::Noop);
        let out = Frame::NONE.fill(t.card).stroke(Stroke::new(1.0, t.line)).corner_radius(corner(RADIUS)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            // the header's ground is the collection's state; it is painted
            // where the header was last frame, before what is on it
            let hero_id = Id::unique(("sub-hero", s.id));
            if let Some(was) = ui.data(|d| d.get_temp::<Rect>(hero_id)) {
                let from = mix(tint, if checking { 0.24 + 0.08 * ((ui.input(|i| i.time) * 2.2).sin() as f32 * 0.5 + 0.5) } else { 0.24 }, t.card);
                let below = if open || settings_open { 0.0 } else { RADIUS - 1.0 };
                let was = was.shrink(1.0);
                paint::gradient_corners(ui.painter(), was, [RADIUS - 1.0, RADIUS - 1.0, below, below], |p| paint::lerp(from, t.card, (((p.x - was.left()) / was.width().max(1.0)) / 0.6).clamp(0.0, 1.0)));
                if checking {
                    ui.ctx().request_repaint();
                }
            }
            let mut pressed = false;
            let hero = Frame::NONE.inner_margin(if open { Margin { left: 16, right: 24, top: 18, bottom: 14 } } else { Margin { left: 16, right: 20, top: 12, bottom: 12 } }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    chevron(ui, s.id, open, t.muted);
                    let title_w = (ui.available_width() - 600.0).max(140.0);
                    ui.allocate_ui_with_layout(vec2(title_w, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        let size = if open { 22.0 } else { 15.0 };
                        let g = text::spaced(ui.ctx(), &s.name, size, 800.0, t.text, 1.2, -0.01 * size);
                        let (rect, _) = ui.allocate_exact_size(vec2(g.size().x.min(title_w), g.size().y), Sense::hover());
                        ui.painter().with_clip_rect(rect).galley(rect.min, g, t.text);
                        if !open {
                            kit::say(ui, &clip(&summarise(s, now), 70), 12.5, REGULAR, t.muted);
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let export = ui.add(Button::new("export").small().enabled(crate::choose::AVAILABLE && !self.choosing));
                        kit::tooltip(ui, &export, "save this collection as a file to send to somebody: the site and what it follows, nothing of your library");
                        if export.clicked() {
                            pressed = true;
                            acts.push(Act::Export(s.id));
                        }
                        if ui.add(Button::new("settings").small().on(settings_open)).clicked() {
                            pressed = true;
                            self.settings = if settings_open { None } else { Some((s.id, self.settings_of(s))) };
                        }
                        if s.paused {
                            if ui.add(Button::new("resume").small().on(true).enabled(!self.busy)).clicked() {
                                pressed = true;
                                acts.push(Act::Resume(s.id));
                            }
                        } else if ui.add(Button::new("pause").small().enabled(!self.busy)).clicked() {
                            pressed = true;
                            acts.push(Act::Pause(s.id));
                        }
                        let check = ui.add(Button::new("check all").small().enabled(!self.busy && !checking && !s.queries.is_empty()));
                        kit::tooltip(ui, &check, "check every query in this collection now");
                        if check.clicked() {
                            pressed = true;
                            acts.push(Act::Run(s.id, None));
                        }
                        ui.add_space(8.0);
                        heat_glyph(ui, s, now);
                    });
                });
                if open {
                    // the facts get a line of their own under the title
                    ui.add_space(8.0);
                    let mut facts = vec![s.gug.clone(), timing_label(s.check_period_secs), format!("{} files on the first check, {} after", limit(s.initial_file_limit), limit(s.periodic_file_limit))];
                    if let Some(route) = &s.params.route {
                        facts.push(format!("via {route}"));
                    }
                    if !s.params.tags.is_empty() {
                        facts.push(format!("{} tag{} on every file", s.params.tags.len(), if s.params.tags.len() == 1 { "" } else { "s" }));
                    }
                    if s.params.archived {
                        facts.push("skips the inbox".to_string());
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(28.0);
                        ui.vertical(|ui| words(ui, &facts.join("  \u{b7}  "), 12.5, t.muted));
                    });
                }
            });
            let hero_rect = hero.response.rect;
            ui.data_mut(|d| d.insert_temp(hero_id, hero_rect));
            let over = ui.rect_contains_pointer(hero_rect);
            if over {
                kit::tooltip(ui, &hero.response, state.hint());
            }
            // the buttons are on the header: a press of one is not a press of it
            if over && !pressed && ui.input(|i| i.pointer.primary_clicked()) && self.menu.is_none() && self.confirm_delete.is_none() && self.shared.is_none() && self.discarding.is_none() {
                acts.push(Act::Toggle(s.id));
            }
            if open || settings_open {
                rule(ui, t.line);
            }
            if settings_open {
                self.settings_form(ui, s, acts);
                if open {
                    rule(ui, t.line);
                }
            }
            if open {
                self.follow_box(ui, s, acts);
                self.queries(ui, s, now, acts);
                self.runs(ui, s, now, acts);
            }
        });
        let rect = out.response.rect;
        ui.painter().set(far, paint::shadow_shape(rect, RADIUS, t.shadow[1]));
        ui.painter().set(near, paint::shadow_shape(rect, RADIUS, t.shadow[0]));
    }

    fn settings_of(&self, s: &SubscriptionInfo) -> SettingsForm {
        let mut gugs = self.gugs.clone();
        if !gugs.contains(&s.gug) {
            gugs.insert(0, s.gug.clone());
        }
        let mut periods: Vec<(u64, String)> = PERIODS.iter().map(|(secs, name)| (*secs, (*name).to_string())).collect();
        if !periods.iter().any(|(secs, _)| *secs == s.check_period_secs) {
            periods.push((s.check_period_secs, timing_label(s.check_period_secs).replacen("checks ", "", 1)));
        }
        SettingsForm {
            name: s.name.clone(),
            gug: gugs.iter().position(|g| *g == s.gug).unwrap_or(0),
            gugs,
            period: periods.iter().position(|(secs, _)| *secs == s.check_period_secs).unwrap_or(0),
            periods,
            initial: s.initial_file_limit.to_string(),
            periodic: s.periodic_file_limit.to_string(),
            tags: s.params.tags.join(", "),
            archived: s.params.archived,
            route: s.params.route.as_ref().and_then(|r| self.routes.iter().position(|x| x == r)).map_or(0, |at| at + 1),
        }
    }

    /// `CollectionSettings`: site, route, timing, limits, tags.
    fn settings_form(&mut self, ui: &mut Ui, s: &SubscriptionInfo, acts: &mut Vec<Act>) {
        let routes = self.routes.clone();
        let busy = self.busy;
        let Some((_, form)) = &mut self.settings else { return };
        let (mut close, mut save, mut delete) = (false, false, false);
        Frame::NONE.inner_margin(Margin::symmetric(20, 14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 12.0;
            let third = ((ui.available_width() - 24.0) / 3.0).max(120.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.allocate_ui(vec2(third, 0.0), |ui| kit::labelled_field(ui, "name", Field::new(&mut form.name).width(third)));
                ui.allocate_ui(vec2(third, 0.0), |ui| {
                    let names: Vec<&str> = form.gugs.iter().map(String::as_str).collect();
                    kit::labelled(ui, "site", |ui| kit::select(ui, "subs-set-gug", &mut form.gug, &names, third));
                });
                ui.allocate_ui(vec2(third, 0.0), |ui| {
                    let names = route_names(&routes);
                    kit::labelled(ui, "network route", |ui| kit::select(ui, "subs-set-route", &mut form.route, &names, third));
                });
            });
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.allocate_ui(vec2(third, 0.0), |ui| {
                    let names: Vec<&str> = form.periods.iter().map(|(_, name)| name.as_str()).collect();
                    kit::labelled(ui, "check timing", |ui| kit::select(ui, "subs-set-period", &mut form.period, &names, third));
                });
                ui.allocate_ui(vec2(third, 0.0), |ui| kit::labelled_field(ui, "files on the first check (0 = all)", Field::new(&mut form.initial).width(third)));
                ui.allocate_ui(vec2(third, 0.0), |ui| kit::labelled_field(ui, "files on later checks (0 = all)", Field::new(&mut form.periodic).width(third)));
            });
            let r = kit::labelled_field(ui, "tags on every file, comma separated", Field::new(&mut form.tags).hint("subscription:favourites"));
            self.suggest.under(ui.ctx(), &r, &mut form.tags, Sep::Comma, false);
            kit::checkbox(ui, &mut form.archived, "skip the inbox");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                save = ui.add(Button::new("save").small().primary().enabled(!busy && !form.name.trim().is_empty())).clicked();
                close = ui.add(Button::new("cancel").small()).clicked();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    delete = ui.add(Button::new("delete collection").small().danger()).clicked();
                });
            });
        });
        if save {
            let mut body = to_body(s);
            body.name = form.name.trim().to_string();
            body.gug = form.gugs.get(form.gug).cloned().unwrap_or(body.gug);
            body.check_period_secs = form.periods.get(form.period).map_or(body.check_period_secs, |(secs, _)| *secs);
            body.initial_file_limit = form.initial.trim().parse().unwrap_or(body.initial_file_limit);
            body.periodic_file_limit = form.periodic.trim().parse().unwrap_or(body.periodic_file_limit);
            body.params.tags = split_tags(&form.tags);
            body.params.archived = form.archived;
            body.params.route = form.route.checked_sub(1).and_then(|at| routes.get(at)).cloned();
            acts.push(Act::Save(s.id, body));
        }
        if delete {
            self.confirm_delete = Some(s.id);
        }
        if save || close {
            self.settings = None;
        }
    }

    /// `FollowBox`: one line to follow something new, and optionally a
    /// name to show for it and tags for just its files.
    fn follow_box(&mut self, ui: &mut Ui, s: &SubscriptionInfo, acts: &mut Vec<Act>) {
        let busy = self.busy;
        let form = self.follow.entry(s.id).or_default();
        let mut go = false;
        Frame::NONE.inner_margin(Margin { left: 20, right: 20, top: 14, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let width = (ui.available_width() - 170.0).max(120.0);
                let field = Field::new(&mut form.text).hint("follow something new: tags, an artist, a creator id\u{2026}").width(width).id(Id::unique(("subs-follow", s.id))).show(ui);
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.add(Button::new(if form.more { "fewer options" } else { "options" }).link().small()).clicked() {
                    form.more = !form.more;
                }
                go = ui.add(Button::new("follow").primary().enabled(!busy && !form.text.trim().is_empty())).clicked() || (enter && !busy && !form.text.trim().is_empty());
            });
            if form.more {
                let half = ((ui.available_width() - 12.0) / 2.0).max(120.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.allocate_ui(vec2(half, 0.0), |ui| kit::labelled_field(ui, "display name", Field::new(&mut form.name).hint("shown instead of the text").width(half)));
                    ui.allocate_ui(vec2(half, 0.0), |ui| {
                        let r = kit::labelled_field(ui, "extra tags for its files, comma separated", Field::new(&mut form.tags).hint("creator:someone").width(half));
                        self.suggest.under(ui.ctx(), &r, &mut form.tags, Sep::Comma, false);
                    });
                });
            }
        });
        if go {
            let mut body = to_body(s);
            body.queries.push(QueryBody { text: form.text.trim().to_string(), name: form.name.trim().to_string(), tags: split_tags(&form.tags), paused: false });
            *form = FollowForm::default();
            acts.push(Act::Save(s.id, body));
        }
    }

    /// `.q-list`: what the collection follows, each with where it stands.
    fn queries(&mut self, ui: &mut Ui, s: &SubscriptionInfo, now: u64, acts: &mut Vec<Act>) {
        let t = kit::tokens(ui.ctx());
        if s.queries.is_empty() {
            Frame::NONE.inner_margin(Margin::symmetric(20, 12)).show(ui, |ui| kit::say(ui, "nothing followed yet. type what you want to follow above.", 12.5, REGULAR, t.muted));
            return;
        }
        for (i, q) in s.queries.iter().enumerate() {
            let state = row_state(q, s);
            let ink = state.color(&t);
            let editing = self.editing.as_ref().is_some_and(|(id, at, _)| *id == s.id && *at == i);
            let flashed = self.flash.as_ref().is_some_and(|(id, text, _, _)| *id == s.id && *text == q.text);
            let ground = ui.painter().add(Shape::Noop);
            let row = Frame::NONE.inner_margin(Margin { left: 20, right: 20, top: 9, bottom: 9 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if editing {
                    self.query_editor(ui, s, i, acts);
                    return;
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let width = (ui.available_width() - 250.0).max(140.0);
                    ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 3.0);
                            if q.name.is_empty() {
                                terms(ui, &q.text, 13.5, SEMIBOLD, &t);
                            } else {
                                kit::say(ui, &q.name, 13.5, SEMIBOLD, t.text);
                                terms(ui, &q.text, SMALL, REGULAR, &t);
                            }
                            for tag in &q.tags {
                                kit::tag_chip(ui, tag);
                            }
                        });
                        let job = q.last_job_id.and_then(|id| self.jobs.iter().find(|j| j.id == id));
                        // why its last check failed: the newest finished run of it that said
                        let reason = s.history.iter().find(|r| r.query == q.text && r.finished_ms.is_some()).and_then(|r| r.error.as_deref());
                        words(ui, &describe(q, state, job, reason, now), 12.5, if state == Row::Failed { ink } else { t.muted });
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let more = ui.add(Button::new("more").small());
                        if more.clicked() {
                            self.menu = Some((s.id, i));
                            kit::open_menu(ui.ctx(), Id::unique("subs-query-menu"), more.rect.left_bottom() + vec2(-150.0, 4.0));
                        }
                        if ui.add(Button::new(if q.paused { "resume" } else { "pause" }).small().enabled(!self.busy)).clicked() {
                            let mut body = to_body(s);
                            body.queries[i].paused = !q.paused;
                            acts.push(Act::Save(s.id, body));
                        }
                        let check = ui.add(Button::new("check now").small().enabled(!self.busy && state != Row::Checking));
                        kit::tooltip(ui, &check, if q.dead { "check now and start following again" } else { "check this now" });
                        if check.clicked() {
                            acts.push(Act::Run(s.id, Some(i)));
                        }
                    });
                });
            });
            let rect = row.response.rect;
            // `.q-row`: the row's state washes in from its left and is gone by a
            // quarter of the way across; lit when shown from the log
            let wash = paint::lerp(Color32::TRANSPARENT, ink, 0.22);
            let reach = (rect.width() * 0.26).max(1.0);
            // the card's last row: its foot is the card's rounded one, and the
            // wash keeps inside it (inside the card's 1px line)
            let foot = if i + 1 == s.queries.len() && s.history.is_empty() { kit::tokens::RADIUS - 1.0 } else { 0.0 };
            let part = Rect::from_min_max(rect.min, pos2(rect.left() + reach, rect.bottom()));
            let mut shapes = vec![paint::gradient_corners_shape(ui.ctx(), part, [0.0, 0.0, 0.0, foot], |p| paint::lerp(wash, Color32::TRANSPARENT, ((p.x - part.left()) / reach).clamp(0.0, 1.0)))];
            if flashed {
                shapes.insert(0, paint::gradient_corners_shape(ui.ctx(), rect, [0.0, 0.0, foot, foot], |_| t.select_soft()));
                if let Some(flash) = &mut self.flash
                    && !flash.3
                {
                    flash.3 = true;
                    row.response.scroll_to_me(Some(Align::Center));
                }
            }
            ui.painter().set(ground, Shape::Vec(shapes));
            if i + 1 < s.queries.len() {
                rule(ui, t.line);
            }
        }
    }

    /// `QueryEditor`: one query's text, name and tags, changed in place.
    fn query_editor(&mut self, ui: &mut Ui, s: &SubscriptionInfo, at: usize, acts: &mut Vec<Act>) {
        let busy = self.busy;
        let Some((_, _, form)) = &mut self.editing else { return };
        let (mut save, mut cancel) = (false, false);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::labelled_field(ui, "query text", Field::new(&mut form.text));
            let half = ((ui.available_width() - 12.0) / 2.0).max(120.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.allocate_ui(vec2(half, 0.0), |ui| kit::labelled_field(ui, "display name", Field::new(&mut form.name).hint("shown instead of the text").width(half)));
                ui.allocate_ui(vec2(half, 0.0), |ui| {
                    let r = kit::labelled_field(ui, "extra tags, comma separated", Field::new(&mut form.tags).hint("creator:someone").width(half));
                    self.suggest.under(ui.ctx(), &r, &mut form.tags, Sep::Comma, false);
                });
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                save = ui.add(Button::new("save").small().primary().enabled(!busy && !form.text.trim().is_empty())).clicked();
                cancel = ui.add(Button::new("cancel").small()).clicked();
            });
        });
        if save {
            let mut body = to_body(s);
            if let Some(q) = body.queries.get_mut(at) {
                q.text = form.text.trim().to_string();
                q.name = form.name.trim().to_string();
                q.tags = split_tags(&form.tags);
            }
            acts.push(Act::Save(s.id, body));
        }
        if save || cancel {
            self.editing = None;
        }
    }

    /// `.sub-runs`: the collection's own recent checks, folded away.
    fn runs(&mut self, ui: &mut Ui, s: &SubscriptionInfo, now: u64, acts: &mut Vec<Act>) {
        if s.history.is_empty() {
            return;
        }
        let t = kit::tokens(ui.ctx());
        rule(ui, t.line);
        Frame::NONE.inner_margin(Margin::symmetric(20, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            let shown = self.runs_open.contains(&s.id);
            let label = format!("recent checks \u{b7} {} run{} {}", s.history.len(), if s.history.len() == 1 { "" } else { "s" }, if shown { "\u{25be}" } else { "\u{25b8}" });
            if ui.add(Button::new(&label).link().small()).clicked() && !self.runs_open.remove(&s.id) {
                self.runs_open.insert(s.id);
            }
            if shown {
                for r in s.history.iter().take(20) {
                    let mut line = format!("{}  {} \u{b7} {}", fmt_ago(now, Some(r.started_ms)), r.query, r.status);
                    if r.status == "done" || r.status == "bandwidth" {
                        line.push_str(&format!(" \u{b7} {} new", r.new_files));
                    }
                    if r.status == "bandwidth"
                        && let Some(note) = &r.error
                    {
                        line.push_str(&format!(" \u{b7} {note}"));
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let width = (ui.available_width() - 170.0).max(80.0);
                        ui.allocate_ui(vec2(width, 0.0), |ui| words(ui, &clip(&line, 200), SMALL, t.muted));
                        if ui.add(Button::new("open").link().small()).clicked() {
                            acts.push(Act::Open(r.job_id, format!("{}: {}", s.name, r.query)));
                        }
                        if ui.add(Button::new("remove its files").link().small()).clicked() {
                            acts.push(Act::AskDiscard(r.job_id, format!("{}: {}", s.name, r.query)));
                        }
                    });
                }
            }
        });
    }

    /// The query's menu, and the question before a collection is deleted.
    fn menus(&mut self, ctx: &Context, list: &[SubscriptionInfo], acts: &mut Vec<Act>) {
        if let Some((sub, at)) = self.menu {
            let ran = list.iter().find(|s| s.id == sub).and_then(|s| s.queries.get(at)).is_some_and(|q| q.last_job_id.is_some());
            let sections = [
                MenuSection { title: None, items: vec![MenuItem::new("edit name, text and tags"), MenuItem::new("open last run").enabled(ran), MenuItem::new("remove the last run's files").enabled(ran)] },
                MenuSection { title: None, items: vec![MenuItem::new("stop following").danger()] },
            ];
            match kit::context_menu(ctx, Id::unique("subs-query-menu"), &sections) {
                Some((0, which @ (1 | 2))) => {
                    if let Some(s) = list.iter().find(|s| s.id == sub)
                        && let Some(q) = s.queries.get(at)
                        && let Some(job) = q.last_job_id
                    {
                        let label = format!("{}: {}", s.name, if q.name.is_empty() { &q.text } else { &q.name });
                        acts.push(if which == 1 { Act::Open(job, label) } else { Act::AskDiscard(job, label) });
                    }
                    self.menu = None;
                }
                Some((0, _)) => {
                    if let Some(q) = list.iter().find(|s| s.id == sub).and_then(|s| s.queries.get(at)) {
                        self.editing = Some((sub, at, FollowForm { text: q.text.clone(), name: q.name.clone(), tags: q.tags.join(", "), more: true }));
                    }
                    self.menu = None;
                }
                Some(_) => {
                    if let Some(s) = list.iter().find(|s| s.id == sub) {
                        let mut body = to_body(s);
                        if at < body.queries.len() {
                            body.queries.remove(at);
                            acts.push(Act::Save(sub, body));
                        }
                    }
                    self.menu = None;
                }
                None => {}
            }
        }
        if let Some((job, label)) = &self.discarding {
            let busy = self.busy;
            let ((yes, no), dismissed) = kit::dialog(ctx, Id::unique("subs-discard"), 480.0, &format!("Remove the files from \u{201c}{}\u{201d}?", clip(label, 60)), |ui| {
                kit::paragraph(ui, "Deletes every file this run imported from disk, from my files and the trash, and keeps no deletion record, so a later subscription or import treats them as new. The collection still remembers the posts it has seen; delete the collection to forget those too.");
                ui.horizontal(|ui| (ui.add(Button::new("Remove the run's files").danger().enabled(!busy)).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
            });
            let yes = yes || kit::dialog_enter(ctx, Id::unique("subs-discard"));
            if yes {
                acts.push(Act::Discard(*job));
            }
            if yes || no || dismissed {
                self.discarding = None;
            }
        }
        self.import_dialog(ctx, list, acts);
        if let Some(id) = self.confirm_delete {
            let Some(s) = list.iter().find(|s| s.id == id) else {
                self.confirm_delete = None;
                return;
            };
            let n = s.queries.len();
            let ((yes, no), dismissed) = kit::dialog(ctx, Id::unique("subs-delete"), 480.0, &format!("Delete \u{201c}{}\u{201d}?", s.name), |ui| {
                kit::paragraph(ui, &format!("Removes this collection and its {n} quer{}, and forgets what they have seen. Files already imported stay in the library.", if n == 1 { "y" } else { "ies" }));
                ui.horizontal(|ui| (ui.add(Button::new("Delete the collection").danger()).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
            });
            let yes = yes || kit::dialog_enter(ctx, Id::unique("subs-delete"));
            if yes {
                acts.push(Act::Delete(id));
                self.settings = None;
            }
            if yes || no || dismissed {
                self.confirm_delete = None;
            }
        }
    }
}

impl SubscriptionsPage {
    /// `ImportCollectionDialog`: what to do with a collection somebody
    /// sent. The file says which site it is for, whatever it was named:
    /// it can join one of the collections already kept for that site, or
    /// become a collection of its own under a name of the receiver's.
    fn import_dialog(&mut self, ctx: &Context, list: &[SubscriptionInfo], acts: &mut Vec<Act>) {
        let Some(form) = &self.shared else { return };
        let t = kit::tokens(ctx);
        let site = self.site_of(&form.shared);
        let same: Vec<&SubscriptionInfo> = site.as_ref().map(|site| list.iter().filter(|s| s.gug.to_lowercase() == site.to_lowercase()).collect()).unwrap_or_default();
        let busy = self.busy;
        let Some(form) = &mut self.shared else { return };
        if same.is_empty() {
            form.how = 1;
        } else if !same.iter().any(|s| Some(s.id) == form.into) {
            form.into = same.first().map(|s| s.id);
        }
        let n = form.shared.queries.len();
        let plural = |k: usize| format!("{k} quer{}", if k == 1 { "y" } else { "ies" });
        let target = same.iter().find(|s| Some(s.id) == form.into).copied();
        let adding = target.map(|s| share::new_queries(&form.shared, s)).unwrap_or_default();
        let merge = form.how == 0;
        let blocked = site.is_none() || busy || if merge { target.is_none() || adding.is_empty() } else { form.name.trim().is_empty() };
        let head = format!("Import \u{201c}{}\u{201d}", clip(&form.shared.name, 60));
        let ((go, cancel), dismissed) = kit::dialog(ctx, Id::unique("subs-import"), 560.0, &head, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::paragraph(ui, &format!("A collection for {} with {}.", site.as_deref().unwrap_or(&form.shared.site), plural(n)));
            if site.is_none() {
                words(ui, &format!("This Hyrust has no working downloader called \u{201c}{}\u{201d}, so there is nothing to check it with. Add that downloader first, then import again.", form.shared.site), 13.0, t.danger);
            }
            if site.is_some() && !same.is_empty() {
                kit::segmented(ui, "subs-import-how", &mut form.how, &["add it to a collection I have", "make it a new collection"]);
            }
            if site.is_some() && form.how == 0 {
                for s in &same {
                    let fresh = share::new_queries(&form.shared, s).len();
                    let label = format!("{}  \u{b7}  {} now \u{b7} {}", clip(&s.name, 40), plural(s.queries.len()), if fresh > 0 { format!("{fresh} new") } else { "nothing new".to_string() });
                    if ui.add(Button::new(&label).small().fill().on(Some(s.id) == form.into)).clicked() {
                        form.into = Some(s.id);
                    }
                }
                if let Some(target) = target {
                    let rest = n - adding.len();
                    let note = if adding.is_empty() {
                        format!("\u{201c}{}\u{201d} already follows everything in this collection.", target.name)
                    } else if rest > 0 {
                        format!("{} will be added to \u{201c}{}\u{201d}; {rest} it already follows are left as they are. Its own settings stay.", plural(adding.len()), target.name)
                    } else {
                        format!("{} will be added to \u{201c}{}\u{201d}. Its own settings stay.", plural(adding.len()), target.name)
                    };
                    words(ui, &note, 12.5, t.muted);
                }
            }
            if site.is_some() && form.how == 1 {
                kit::labelled_field(ui, "name", Field::new(&mut form.name));
                kit::checkbox(ui, &mut form.paused, "start it paused, so nothing downloads until I resume it");
            }
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let label = if form.how == 0 { format!("Add {}", plural(adding.len())) } else { "Create the collection".to_string() };
                (ui.add(Button::new(&label).primary().enabled(!blocked)).clicked(), ui.add(Button::new("Cancel")).clicked())
            })
            .inner
        });
        if go
            && !blocked
            && let Some(site) = &site
        {
            match (merge, target) {
                (true, Some(target)) => {
                    let mut body = to_body(target);
                    self.after = Some(format!("added {} from \u{201c}{}\u{201d} to \u{201c}{}\u{201d}", plural(adding.len()), form.shared.name, target.name));
                    body.queries.extend(adding);
                    self.open.insert(target.id);
                    acts.push(Act::Save(target.id, body));
                }
                _ => {
                    let body = share::as_new(&form.shared, site, &form.name, form.paused);
                    self.after = Some(format!("imported \u{201c}{}\u{201d}{}", body.name, if body.paused { ": it is paused, resume it when you want it to start" } else { "" }));
                    acts.push(Act::Create(body));
                }
            }
        }
        if go || cancel || dismissed {
            self.shared = None;
        }
    }
}

/// Read a collection's file: small, or it is not one.
fn read_collection(path: &std::path::Path) -> Result<Shared, String> {
    let size = path.metadata().map_err(|e| format!("that file could not be read: {e}"))?.len();
    if size > 16 << 20 {
        return Err("that file is not a Hyrust collection (it is far too large)".to_string());
    }
    share::parse(&std::fs::read_to_string(path).map_err(|_| "that file is not a Hyrust collection (it is not text)".to_string())?)
}

/// Remove everything one run imported, as if the run never happened: the
/// files leave my files and the trash, their bytes go, and no deletion
/// record stays, so a later real subscription imports them again. The
/// subscription's own "seen" list is untouched; deleting the
/// subscription clears that.
fn discard_run(client: &Client, job: u64) -> Result<usize, String> {
    let mut ids = Vec::new();
    for domain in ["my files", "trash"] {
        let request = SearchRequest {
            scope: InboxScope::All,
            terms: vec![format!("system:job={job}")],
            file_domain: Some(domain.to_string()),
            tag_domain: None,
            sort: SortField::Id,
            descending: true,
            offset: 0,
            limit: 5000,
            seed: None,
            ids_only: true,
        };
        ids.extend(client.search(&request).map_err(|e| e.to_string())?.result.ids);
    }
    if ids.is_empty() {
        return Ok(0);
    }
    Ok(client.discard(&ids).map_err(|e| e.to_string())?.purged.len())
}

// ------------------------------------------------------------------ words

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A wrapped paragraph of small text.
fn words(ui: &mut Ui, text_: &str, size: f32, ink: Color32) {
    let g = text::wrapped(ui.ctx(), text_, size, REGULAR, ink, 1.4, ui.available_width());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
    ui.painter().galley(rect.min, g, ink);
}

/// A 1px line across, as a border between a panel's parts.
fn rule(ui: &mut Ui, ink: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, ink);
}

/// `.chev`: the mark that turns down when its panel is open.
fn chevron(ui: &mut Ui, key: u64, open: bool, ink: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
    let openness = paint::fade(ui.ctx(), Id::unique(("sub-chev", key)), open, 0.18);
    let turn = openness * std::f32::consts::FRAC_PI_2;
    let (sin, cos) = turn.sin_cos();
    // level with the middle of the two lines beside it while closed, with
    // the large name while open (the row lays it at its top)
    let centre = pos2(rect.center().x, rect.top() + 18.0 - 3.0 * openness);
    let at = |x: f32, y: f32| centre + vec2(x * cos - y * sin, x * sin + y * cos);
    ui.painter().line(vec![at(-2.0, -4.5), at(2.5, 0.0), at(-2.0, 4.5)], Stroke::new(1.8, ink));
}

/// A query's text, each term in its namespace's colour.
fn terms(ui: &mut Ui, text_: &str, size: f32, weight: f32, t: &Tokens) {
    for term in text_.split_whitespace() {
        kit::say(ui, term, size, weight, kit::namespace_color(t, term.trim_start_matches('-')));
    }
}

fn clip(text_: &str, most: usize) -> String {
    if text_.chars().count() <= most {
        return text_.to_string();
    }
    let mut cut: String = text_.chars().take(most.saturating_sub(1)).collect();
    cut.push('\u{2026}');
    cut
}

fn split_tags(tags: &str) -> Vec<String> {
    tags.split(',').map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect()
}

fn route_names(routes: &[String]) -> Vec<&str> {
    let mut names = vec!["default route"];
    names.extend(routes.iter().map(String::as_str));
    names
}

fn limit(n: u32) -> String {
    if n == 0 { "all".to_string() } else { n.to_string() }
}

/// The body that makes a subscription as it is, queries included.
pub fn to_body(s: &SubscriptionInfo) -> SubscriptionBody {
    SubscriptionBody {
        name: s.name.clone(),
        gug: s.gug.clone(),
        queries: s.queries.iter().map(|q| QueryBody { text: q.text.clone(), name: q.name.clone(), tags: q.tags.clone(), paused: q.paused }).collect(),
        check_period_secs: s.check_period_secs,
        initial_file_limit: s.initial_file_limit,
        periodic_file_limit: s.periodic_file_limit,
        paused: s.paused,
        params: s.params.clone(),
    }
}

fn fmt_in(now: u64, t: Option<u64>) -> String {
    let secs = t.map_or(0, |t| t.saturating_sub(now) / 1000);
    match secs {
        0 => "now".to_string(),
        1..3600 => format!("in {} min", (secs / 60).max(1)),
        3600..172_800 => format!("in {} h", secs / 3600),
        _ => format!("in {} days", secs / 86400),
    }
}

fn fmt_ago(now: u64, t: Option<u64>) -> String {
    let Some(t) = t else { return "never".to_string() };
    let secs = now.saturating_sub(t) / 1000;
    match secs {
        0..60 => "just now".to_string(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..172_800 => format!("{} h ago", secs / 3600),
        _ => format!("{} days ago", secs / 86400),
    }
}

fn timing_label(secs: u64) -> String {
    if secs == 0 {
        return "checks automatically".to_string();
    }
    if let Some((_, name)) = PERIODS.iter().find(|(s, _)| *s == secs) {
        return format!("checks {name}");
    }
    if secs.is_multiple_of(86400) {
        format!("checks every {} days", secs / 86400)
    } else if secs.is_multiple_of(3600) {
        format!("checks every {} hours", secs / 3600)
    } else {
        format!("checks every {} minutes", (secs + 30) / 60)
    }
}

// ----------------------------------------------------------------- states

/// What a whole collection is doing: the colour of its header.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Collection {
    Checking,
    Paused,
    Failed,
    Dormant,
    Empty,
    Active,
}

impl Collection {
    fn tint(self, t: &Tokens) -> Color32 {
        match self {
            Collection::Checking => tokens::STATE_CHECKING,
            Collection::Paused => tokens::STATE_PAUSED,
            Collection::Failed => tokens::STATE_FAILED,
            Collection::Dormant => tokens::STATE_DEAD,
            Collection::Empty => t.line_strong,
            Collection::Active => tokens::STATE_GOOD,
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Collection::Checking => "checking now",
            Collection::Paused => "paused: nothing in it is checked",
            Collection::Failed => "a check failed; see the log on the left",
            Collection::Dormant => "dormant: nothing new in months",
            Collection::Empty => "nothing followed yet",
            Collection::Active => "active",
        }
    }
}

fn collection_state(s: &SubscriptionInfo) -> Collection {
    if s.queries.iter().any(|q| q.last_status == "running") {
        Collection::Checking
    } else if s.paused {
        Collection::Paused
    } else if s.queries.is_empty() {
        Collection::Empty
    } else if s.queries.iter().any(|q| !q.paused && (q.last_status == "failed" || q.last_status == "cancelled")) {
        Collection::Failed
    } else if s.queries.iter().all(|q| q.dead || q.paused) {
        if s.queries.iter().any(|q| q.dead) { Collection::Dormant } else { Collection::Paused }
    } else {
        Collection::Active
    }
}

/// Where one query stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Checking,
    Paused,
    Dormant,
    Failed,
    Fresh,
    Ok,
}

impl Row {
    fn color(self, t: &Tokens) -> Color32 {
        match self {
            Row::Checking => tokens::STATE_CHECKING,
            Row::Paused => tokens::STATE_PAUSED,
            Row::Dormant => tokens::STATE_DEAD,
            Row::Failed => tokens::STATE_FAILED,
            Row::Fresh => t.line_strong,
            Row::Ok => tokens::STATE_GOOD,
        }
    }
}

fn row_state(q: &SubscriptionQuery, s: &SubscriptionInfo) -> Row {
    if q.last_status == "running" {
        Row::Checking
    } else if s.paused || q.paused {
        Row::Paused
    } else if q.last_status == "bandwidth" {
        // stopped for the day's bandwidth: it carries on by itself
        Row::Ok
    } else if q.dead {
        Row::Dormant
    } else if q.last_status == "failed" || q.last_status == "cancelled" {
        Row::Failed
    } else if q.last_check_ms.is_none() {
        Row::Fresh
    } else {
        Row::Ok
    }
}

/// What a running check is doing, from its job.
fn live_of(job: Option<&JobInfo>) -> String {
    let Some(job) = job else { return "starting".to_string() };
    match job.state {
        JobState::Queued => return "waiting for a free download slot".to_string(),
        JobState::Paused => return "paused in downloads".to_string(),
        _ if job.total == 0 => return "reading the gallery".to_string(),
        _ => {}
    }
    let mut parts = vec![format!("{} of {} posts", job.done + job.skipped + job.failed, job.total)];
    if job.files > 0 {
        parts.push(format!("{} new", job.files));
    }
    if job.failed > 0 {
        parts.push(format!("{} failed", job.failed));
    }
    parts.join(" \u{b7} ")
}

/// One plain sentence about where a query stands: the four things
/// Hydrus lists (last new file, last check, next check, file velocity).
fn describe(q: &SubscriptionQuery, state: Row, job: Option<&JobInfo>, reason: Option<&str>, now: u64) -> String {
    let pace = (q.velocity_window_secs > 0).then(|| {
        let days = ((q.velocity_window_secs as f64 / 86400.0).round() as u64).max(1);
        format!("{} file{} in the last {days} day{}", q.velocity_files, if q.velocity_files == 1 { "" } else { "s" }, if days == 1 { "" } else { "s" })
    });
    let last_new = q.last_new_file_ms.map_or("no new files yet".to_string(), |t| format!("last new file {}", fmt_ago(now, Some(t))));
    let last_check = q.last_check_ms.map_or("not checked yet".to_string(), |t| format!("last check {}", fmt_ago(now, Some(t))));
    let next = match state {
        Row::Paused => Some("next check when resumed".to_string()),
        Row::Dormant => Some("no check planned".to_string()),
        Row::Checking => None,
        _ => q.next_check_ms.map(|t| format!("next check {}", fmt_in(now, Some(t)))),
    };
    let facts = [Some(last_new.clone()), Some(last_check), next, pace.clone()].into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ");
    match state {
        Row::Checking => format!("checking now\u{2026} {} \u{b7} {facts}", live_of(job)),
        Row::Dormant => format!("dormant: nothing new for three months. check now to start following it again. \u{b7} {facts}"),
        Row::Failed => {
            let mut line = format!("last check {} {}", q.last_status, fmt_ago(now, q.last_check_ms));
            if let Some(reason) = reason {
                line.push_str(&format!(": {}", clip(reason, 200)));
            }
            line.push_str(&format!(" \u{b7} tries again {} \u{b7} {last_new}", fmt_in(now, q.next_check_ms)));
            if let Some(pace) = pace {
                line.push_str(&format!(" \u{b7} {pace}"));
            }
            line
        }
        _ => facts,
    }
}

/// One line for a closed collection: how much it follows and when the
/// next check is due.
fn summarise(s: &SubscriptionInfo, now: u64) -> String {
    let n = s.queries.len();
    let count = if n == 0 { "nothing followed yet".to_string() } else { format!("{n} quer{}", if n == 1 { "y" } else { "ies" }) };
    if s.paused {
        return format!("{count} \u{b7} paused");
    }
    if s.queries.iter().any(|q| q.last_status == "running") {
        return format!("{count} \u{b7} checking now");
    }
    match s.queries.iter().filter(|q| !q.paused && !q.dead).map(|q| q.next_check_ms.unwrap_or(0)).min() {
        Some(due) => format!("{count} \u{b7} next check {}", fmt_in(now, Some(due))),
        None => count,
    }
}

// ------------------------------------------------------------------- heat

/// How hot a collection runs: files a day over its queries' own windows,
/// on a log scale where one file a day is "hot". A window shorter than a
/// day counts as a day: a first check that found 86 files in three
/// minutes is 86 a day, not 42,703.
fn heat_of(s: &SubscriptionInfo) -> (u32, f32, &'static str, String) {
    let files: u32 = s.queries.iter().map(|q| q.velocity_files).sum();
    let per_day: f64 = s.queries.iter().filter(|q| q.velocity_window_secs > 0).map(|q| f64::from(q.velocity_files) / (q.velocity_window_secs as f64 / 86400.0).max(1.0)).sum();
    let score = if per_day <= 0.0 { 0.0 } else { ((per_day.log10() + 2.0) / 3.0).clamp(0.0, 1.0) };
    let word = match score {
        0.0 => "cold",
        s if s < 0.35 => "cool",
        s if s < 0.6 => "warm",
        s if s < 0.85 => "hot",
        _ => "blazing",
    };
    let rate = if per_day >= 10.0 {
        format!("{} a day", per_day.round())
    } else if per_day >= 1.0 {
        format!("{per_day:.1} a day")
    } else if per_day * 7.0 >= 1.0 {
        format!("{:.1} a week", per_day * 7.0)
    } else if per_day > 0.0 {
        format!("{:.1} a month", per_day * 30.0)
    } else {
        "nothing lately".to_string()
    };
    (files, score as f32, word, rate)
}

/// A drop shape: a point at the top over a round bottom.
fn flame(centre: egui::Pos2, radius: f32, height: f32) -> Vec<egui::Pos2> {
    let mut points = vec![pos2(centre.x, centre.y - height)];
    // around the bottom, from the right shoulder to the left one
    for step in 0..=16 {
        let a = -0.45 + (std::f32::consts::PI + 0.9) * step as f32 / 16.0;
        points.push(pos2(centre.x + radius * a.cos(), centre.y + radius * a.sin()));
    }
    points
}

/// `HeatGlyph`: a flame that glows with the collection's pace, and a
/// 90-day strip where every check is a tick placed by when it ran: tall
/// for many new files, flat for none, red when it failed.
fn heat_glyph(ui: &mut Ui, s: &SubscriptionInfo, now: u64) {
    let t = kit::tokens(ui.ctx());
    let (files, score, word, rate) = heat_of(s);
    const W: f32 = 168.0;
    const BASE: f32 = 22.0;
    // right to left: the strip, the words, the flame
    let (strip, strip_r) = ui.allocate_exact_size(vec2(W, 26.0), Sense::hover());
    let painter = ui.painter();
    painter.line_segment([pos2(strip.left(), strip.top() + BASE + 0.5), pos2(strip.right(), strip.top() + BASE + 0.5)], Stroke::new(1.0, t.line_strong));
    for days in [30.0, 60.0] {
        let x = strip.left() + (1.0 - days / STRIP_DAYS as f32) * W;
        painter.line_segment([pos2(x, strip.top() + BASE + 1.0), pos2(x, strip.top() + BASE + 4.0)], Stroke::new(1.0, t.line_strong));
    }
    let runs: Vec<&SubscriptionRun> = s.history.iter().filter(|r| (now.saturating_sub(r.started_ms) as f64) < STRIP_DAYS * 86_400_000.0).collect();
    let most = runs.iter().map(|r| r.new_files).max().unwrap_or(0).max(1) as f32;
    let mut failed = 0;
    for r in &runs {
        let age = (now.saturating_sub(r.started_ms) as f64 / 86_400_000.0 / STRIP_DAYS) as f32;
        let x = (strip.left() + (1.0 - age) * W).clamp(strip.left() + 1.0, strip.right() - 1.0);
        let bad = r.status == "failed" || r.status == "cancelled";
        failed += usize::from(bad);
        let (h, ink) = if r.finished_ms.is_none() {
            (12.0, tokens::STATE_CHECKING)
        } else if bad {
            (7.0, t.danger)
        } else if r.new_files == 0 {
            (2.5, t.muted)
        } else {
            (5.0 + 15.0 * (r.new_files as f32 / most).sqrt(), t.accent)
        };
        let tick = Rect::from_min_max(pos2(x - 1.25, strip.top() + BASE - h), pos2(x + 1.25, strip.top() + BASE));
        painter.rect_filled(tick, 1.2, ink.gamma_multiply(0.4 + 0.6 * (1.0 - age)));
    }
    if runs.is_empty() {
        let g = text::line(ui.ctx(), "no checks here yet", 10.5, REGULAR, t.muted, text::NORMAL);
        painter.galley(pos2(strip.center().x - g.size().x / 2.0, strip.top() + 3.0), g, t.muted);
    }
    // grey when cold, deepening from amber to orange-red as it heats
    let hue = 42.0 - 28.0 * score;
    let outer = if score == 0.0 { t.muted } else { kit::hsl(hue, 0.92, 0.48 + 0.10 * score) };
    let top = text::line(ui.ctx(), word, 11.5, BOLD, t.text, text::NORMAL);
    let under = text::line(ui.ctx(), &rate, 11.0, REGULAR, t.muted, text::NORMAL);
    let (label, _) = ui.allocate_exact_size(vec2(top.size().x.max(under.size().x), top.size().y + under.size().y), Sense::hover());
    ui.painter().galley(label.min, top.clone(), t.text);
    ui.painter().galley(pos2(label.left(), label.top() + top.size().y), under, t.muted);
    let (glyph, glyph_r) = ui.allocate_exact_size(vec2(20.0, 24.0), Sense::hover());
    let foot = pos2(glyph.center().x, glyph.bottom() - 8.5);
    ui.painter().add(Shape::convex_polygon(flame(foot, 7.0, 14.0), outer.gamma_multiply(0.3 + 0.7 * score), Stroke::NONE));
    if score > 0.0 {
        let k = 0.6 + 0.6 * score;
        let core = kit::hsl(hue + 14.0, 1.0, (0.72 + 0.20 * score).min(0.95));
        ui.painter().add(Shape::convex_polygon(flame(pos2(foot.x, foot.y + 2.5), 3.4 * k, 6.5 * k), core.gamma_multiply(score), Stroke::NONE));
    }
    let n = s.queries.len();
    let hint = format!(
        "{word}: {rate}, {files} file{} found lately across {n} quer{}\n{} check{} in the last 90 days{}",
        if files == 1 { "" } else { "s" },
        if n == 1 { "y" } else { "ies" },
        runs.len(),
        if runs.len() == 1 { "" } else { "s" },
        if failed > 0 { format!(", {failed} failed") } else { String::new() }
    );
    kit::tooltip(ui, &strip_r.union(glyph_r), &hint);
}
