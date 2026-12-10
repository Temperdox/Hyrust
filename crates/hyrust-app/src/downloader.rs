//! The management view's downloader page (`DownloaderPage.tsx`): a new
//! import at the side (files of this computer, file urls, paths on the
//! server, a gallery search), the server's jobs beside it, and the chosen
//! job's items and log under them.
//!
//! Urls, paths and galleries become jobs the daemon runs and that go on
//! with the app closed; files of this computer are sent from here, one at
//! a time. Everything is asked for on other threads and answered through
//! a channel the page reads each frame.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Context, Frame, Layout, Margin, Rect, ScrollArea, Sense, Shape, Stroke, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{CreateJobBody, DownloadersInfo, ImportJobParams, ImportStatus, JobInfo, JobItemInfo, JobItemStatus, JobKind, JobLogLineInfo, JobState, LogLevel, UploadQuery};
use hyrust_client::Client;

use crate::kit::paint::corner;
use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD, SMALL};
use crate::kit::tokens::{self, RADIUS_SM};
use crate::kit::{self, Button, Field, State};
use crate::suggest::{Sep, Suggest};
use crate::search::{commas, size_words};

const SOURCES: [&str; 4] = ["local files", "file urls", "server paths", "gallery"];
/// The item filters, as the API names them (the first is every item).
const FILTERS: [Option<&str>; 4] = [None, Some("done"), Some("skipped"), Some("failed")];
/// Items asked for of a job, as the web app.
const ITEMS: usize = 5000;
const LOG_LINES: usize = 500;
/// How often the jobs are asked for again: while one is going, and when
/// none is.
const LIVE: Duration = Duration::from_secs(3);
const IDLE: Duration = Duration::from_secs(30);

/// A file of this computer on its way to the library.
struct Upload {
    name: String,
    size: u64,
    state: UploadState,
}

enum UploadState {
    Queued,
    Uploading,
    Done(ImportStatus),
    Failed(String),
}

/// Which job's items and log are shown: the job, the filter, and when the
/// job last changed (so they are asked for again when it has).
type DetailKey = (u64, usize, u64);

enum Msg {
    Jobs(Result<Vec<JobInfo>, String>),
    Downloaders(Option<DownloadersInfo>),
    Routes(Vec<String>),
    /// The new job's id.
    Created(Result<u64, String>),
    Acted(Result<(), String>),
    Detail(DetailKey, Vec<JobItemInfo>, Vec<JobLogLineInfo>),
    Upload(usize, UploadState),
    Imported(Result<String, String>),
    /// The files picked in the system's dialog.
    Chosen(Result<Vec<PathBuf>, String>),
}

pub struct DownloaderPage {
    client: Client,
    /// The tags offered under the field that tags what is imported.
    suggest: Suggest,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    source: usize,
    tags: String,
    archived: bool,
    allow_deleted: bool,
    /// The server's routes by name; `route` 0 is the default one.
    routes: Vec<String>,
    route: usize,
    name: String,
    text: String,
    downloaders: Option<DownloadersInfo>,
    gug: usize,
    query: String,
    limit: String,
    /// The box for Hydrus downloader definitions is open.
    importing: bool,
    hydrus_json: String,
    import_note: Option<String>,
    jobs: Vec<JobInfo>,
    asked: Option<Instant>,
    asking: bool,
    selected: Option<u64>,
    filter: usize,
    items: Vec<JobItemInfo>,
    log: Vec<JobLogLineInfo>,
    /// What `items` and `log` are of, and what has been asked for.
    detail: Option<DetailKey>,
    detail_asked: Option<DetailKey>,
    uploads: Vec<Upload>,
    /// The system's file dialog is open.
    choosing: bool,
    /// Files picked in it, to send on the next frame.
    chosen: Vec<PathBuf>,
    creating: bool,
    error: Option<String>,
    /// The library may have changed: the counts should be asked for again.
    changed: bool,
    /// A job whose files were asked to be opened as a page.
    opened: Option<(u64, String)>,
}

impl DownloaderPage {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let page = Self {
            suggest: Suggest::tags(client.clone(), false),
            client,
            tx,
            rx,
            source: 1,
            tags: String::new(),
            archived: false,
            allow_deleted: false,
            routes: Vec::new(),
            route: 0,
            name: String::new(),
            text: String::new(),
            downloaders: None,
            gug: 0,
            query: String::new(),
            limit: String::new(),
            importing: false,
            hydrus_json: String::new(),
            import_note: None,
            jobs: Vec::new(),
            asked: None,
            asking: false,
            selected: None,
            filter: 0,
            items: Vec::new(),
            log: Vec::new(),
            detail: None,
            detail_asked: None,
            uploads: Vec::new(),
            choosing: false,
            chosen: Vec::new(),
            creating: false,
            error: None,
            changed: false,
            opened: None,
        };
        page.run(ctx, |client| Msg::Downloaders(client.downloaders().ok()));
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
        let count = |state: JobState| self.jobs.iter().filter(|j| j.state == state).count();
        format!("downloader: {} running, {} queued", count(JobState::Running), count(JobState::Queued))
    }

    /// Something is being sent or made.
    pub fn loading(&self) -> bool {
        self.creating || self.uploads.iter().any(|u| matches!(u.state, UploadState::Queued | UploadState::Uploading))
    }

    /// True once after the library may have changed.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// A job (its id and name) whose files should be opened as a page.
    pub fn take_opened(&mut self) -> Option<(u64, String)> {
        self.opened.take()
    }

    /// The server said a job changed: ask for the jobs again now.
    pub fn nudge(&mut self) {
        self.asked = None;
    }

    fn poll(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Jobs(answer) => {
                    self.asking = false;
                    match answer {
                        Ok(jobs) => {
                            // a job that has moved on may have added files
                            let before: u32 = self.jobs.iter().map(|j| j.done).sum();
                            if !self.jobs.is_empty() && jobs.iter().map(|j| j.done).sum::<u32>() != before {
                                self.changed = true;
                            }
                            self.jobs = jobs;
                            if !self.selected.is_some_and(|id| self.jobs.iter().any(|j| j.id == id)) {
                                self.selected = self.jobs.first().map(|j| j.id);
                            }
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Downloaders(info) => {
                    if let Some(info) = &info {
                        self.gug = info.gugs.iter().position(|g| g.functional).unwrap_or(0);
                    }
                    self.downloaders = info;
                }
                Msg::Routes(routes) => self.routes = routes,
                Msg::Created(answer) => {
                    self.creating = false;
                    match answer {
                        Ok(id) => {
                            self.text.clear();
                            self.error = None;
                            self.selected = Some(id);
                            self.asked = None;
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Acted(answer) => {
                    if let Err(e) = answer {
                        self.error = Some(e);
                    }
                    self.asked = None;
                    self.changed = true;
                }
                Msg::Detail(key, items, log) => {
                    if self.detail_asked == Some(key) {
                        (self.detail, self.items, self.log) = (Some(key), items, log);
                    }
                }
                Msg::Upload(at, state) => {
                    if matches!(state, UploadState::Done(_)) {
                        self.changed = true;
                    }
                    if let Some(upload) = self.uploads.get_mut(at) {
                        upload.state = state;
                    }
                }
                Msg::Chosen(answer) => {
                    self.choosing = false;
                    match answer {
                        Ok(paths) => self.chosen = paths,
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Imported(answer) => {
                    if answer.is_ok() {
                        self.hydrus_json.clear();
                        self.run_downloaders();
                    }
                    self.import_note = Some(answer.unwrap_or_else(|e| e));
                }
            }
        }
    }

    fn run_downloaders(&self) {
        let (client, tx) = (self.client.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Downloaders(client.downloaders().ok()));
        });
    }

    /// Ask for the jobs when it is time, and for the chosen job's items
    /// and log when the job, the filter or the job's state has changed.
    fn refresh(&mut self, ctx: &Context) {
        let live = self.jobs.iter().any(|j| !j.state.is_final());
        let every = if live { LIVE } else { IDLE };
        if !self.asking && self.asked.is_none_or(|at| at.elapsed() >= every) {
            (self.asking, self.asked) = (true, Some(Instant::now()));
            self.run(ctx, |client| Msg::Jobs(client.jobs().map_err(|e| e.to_string())));
        }
        ctx.request_repaint_after(every);
        let want = self.selected.and_then(|id| self.jobs.iter().find(|j| j.id == id)).map(|j| (j.id, self.filter, j.updated_ms));
        match want {
            Some(key) if self.detail_asked != Some(key) => {
                self.detail_asked = Some(key);
                let status = FILTERS[key.1];
                self.run(ctx, move |client| {
                    let items = client.job_items(key.0, 0, ITEMS, status).map(|r| r.items).unwrap_or_default();
                    Msg::Detail(key, items, client.job_log(key.0, 0, LOG_LINES).unwrap_or_default())
                });
            }
            None if self.detail.is_some() => {
                (self.detail, self.detail_asked) = (None, None);
                self.items.clear();
                self.log.clear();
            }
            _ => {}
        }
    }

    /// The tags typed for every file, split at commas.
    fn tag_list(&self) -> Vec<String> {
        self.tags.split(',').map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect()
    }

    /// Files dropped on the window while the page is on "local files", and
    /// files picked in the system's dialog, are sent to the library.
    fn drops(&mut self, ctx: &Context) {
        let mut paths = std::mem::take(&mut self.chosen);
        if self.source == 0 {
            paths.extend(ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect::<Vec<_>>()));
        }
        self.send(ctx, paths);
    }

    /// Send files of this computer to the library, one after another.
    fn send(&mut self, ctx: &Context, paths: Vec<PathBuf>) {
        let files: Vec<(usize, PathBuf)> = paths
            .into_iter()
            .filter(|p| p.is_file())
            .map(|p| {
                let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
                self.uploads.push(Upload { name, size: p.metadata().map_or(0, |m| m.len()), state: UploadState::Queued });
                (self.uploads.len() - 1, p)
            })
            .collect();
        if files.is_empty() {
            return;
        }
        let opts = UploadQuery { tags: self.tag_list(), tag_service: None, archived: self.archived, allow_deleted: self.allow_deleted, url: None, page: None };
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            for (at, path) in files {
                let _ = tx.send(Msg::Upload(at, UploadState::Uploading));
                ctx.request_repaint();
                let sent = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|bytes| client.upload(bytes, &opts).map_err(|e| e.to_string()));
                let _ = tx.send(Msg::Upload(at, match sent {
                    Ok(answer) => UploadState::Done(answer.result.status),
                    Err(e) => UploadState::Failed(e),
                }));
                ctx.request_repaint();
            }
        });
    }

    fn create(&mut self, ctx: &Context, kind: JobKind, urls: Vec<String>, paths: Vec<PathBuf>, gallery: Option<(String, String)>) {
        let (gug, query) = gallery.unzip();
        let body = CreateJobBody {
            kind,
            name: Some(self.name.trim().to_string()).filter(|n| !n.is_empty()),
            urls,
            paths,
            params: ImportJobParams {
                tags: self.tag_list(),
                archived: self.archived,
                allow_deleted: self.allow_deleted,
                gug,
                query,
                file_limit: if kind == JobKind::Gallery { self.limit.trim().parse().unwrap_or(0) } else { 0 },
                route: self.route.checked_sub(1).and_then(|at| self.routes.get(at)).cloned(),
                ..ImportJobParams::default()
            },
        };
        self.creating = true;
        self.run(ctx, move |client| Msg::Created(client.create_job(&body).map(|job| job.id).map_err(|e| e.to_string())));
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        self.poll();
        self.refresh(ui.ctx());
        self.drops(ui.ctx());
        let inner = Rect::from_min_max(space.min + vec2(24.0, 20.0), space.max - vec2(24.0, 8.0));
        // 420 wide, less in a narrow window
        let side_w = if inner.width() >= 900.0 { 420.0 } else { (inner.width() * 0.45).max(240.0) };
        let side = Rect::from_min_max(inner.min, pos2(inner.left() + side_w, inner.bottom()));
        ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
            kit::scroll::page(ui, "dl-side", |ui| self.new_import(ui));
        });
        let main = Rect::from_min_max(pos2(side.right() + 16.0, inner.top()), inner.max);
        ui.scope_builder(UiBuilder::new().max_rect(main), |ui| self.main(ui, main));
    }

    /// `.dl-new`: the card a new import is described in.
    fn new_import(&mut self, ui: &mut Ui) {
        let t = kit::tokens(ui.ctx());
        let ctx = ui.ctx().clone();
        kit::card(ui, 18.0, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            kit::say(ui, "new import", 14.0, BOLD, t.text);
            kit::segmented(ui, "dl-source", &mut self.source, &SOURCES);
            let r = kit::labelled_field(ui, "tags for every file (comma separated)", Field::new(&mut self.tags).hint("source:phone, creator:me"));
            self.suggest.under(ui.ctx(), &r, &mut self.tags, Sep::Comma, false);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                kit::checkbox(ui, &mut self.archived, "skip the inbox");
                kit::checkbox(ui, &mut self.allow_deleted, "re-import previously deleted");
            });
            if self.source != 0 {
                let mut names = vec!["default route"];
                names.extend(self.routes.iter().map(String::as_str));
                let width = ui.available_width();
                kit::labelled(ui, "network route", |ui| kit::select(ui, "dl-route", &mut self.route, &names, width));
            }
            match self.source {
                0 => self.local_files(ui),
                1 | 2 => {
                    let urls = self.source == 1;
                    kit::labelled_field(ui, "job name (optional)", Field::new(&mut self.name).hint(if urls { "urls from e926.net" } else { "paths" }));
                    let (caption, hint) = if urls {
                        ("urls, one per line", "https://e926.net/posts/123456")
                    } else {
                        ("paths on the server, one per line (folders are recursed)", "/path/to/incoming")
                    };
                    kit::labelled(ui, caption, |ui| kit::text_area(ui, &mut self.text, hint, None, 8));
                    let lines: Vec<String> = self.text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
                    let unit = if urls { "url" } else { "path" };
                    let label = match lines.len() {
                        0 => format!("queue {unit}s"),
                        1 => format!("queue 1 {unit}"),
                        n => format!("queue {n} {unit}s"),
                    };
                    if ui.add(Button::new(&label).primary().fill().enabled(!lines.is_empty() && !self.creating)).clicked() {
                        if urls {
                            self.create(&ctx, JobKind::ImportUrls, lines, Vec::new(), None);
                        } else {
                            self.create(&ctx, JobKind::ImportPaths, Vec::new(), lines.into_iter().map(PathBuf::from).collect(), None);
                        }
                    }
                    if urls {
                        note(ui, "File urls download directly. Post urls and gallery urls from known sites (e621, e926 and e6ai built in, plus anything imported from Hydrus) are fetched and parsed for the file, tags, sources and notes.");
                    }
                }
                _ => self.gallery(ui),
            }
            if let Some(error) = &self.error {
                note_in(ui, error, t.danger);
            }
        });
    }

    /// "local files": the place to drop them, and how each one went.
    fn local_files(&mut self, ui: &mut Ui) {
        let t = kit::tokens(ui.ctx());
        let over = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        // a click opens the system's own file dialog, where there is one
        let (rect, zone) = ui.allocate_exact_size(vec2(ui.available_width(), 78.0), if crate::choose::AVAILABLE { Sense::click() } else { Sense::hover() });
        if zone.clicked() && !self.choosing {
            self.choosing = true;
            self.error = None;
            let owner = crate::choose::owner();
            self.run(ui.ctx(), move |_| Msg::Chosen(crate::choose::files(owner, "Import files into Hyrust")));
        }
        let dropping = over;
        let over = over || (zone.hovered() && crate::choose::AVAILABLE);
        if zone.hovered() && crate::choose::AVAILABLE {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let (ink, ground) = if over { (t.accent, t.accent_soft) } else { (t.muted, t.card_soft) };
        let painter = ui.painter();
        painter.rect_filled(rect, corner(RADIUS_SM), ground);
        let r = rect.shrink(1.0);
        let edge = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
        painter.extend(Shape::dashed_line(&edge, Stroke::new(2.0, if over { t.accent } else { t.line_strong }), 7.0, 5.0));
        let words = if self.choosing {
            "choosing files\u{2026}"
        } else if dropping {
            "drop to import"
        } else if crate::choose::AVAILABLE {
            "drag files here, or click to choose"
        } else {
            "drag files here from this computer"
        };
        let g = text::line(ui.ctx(), words, 13.0, SEMIBOLD, ink, text::NORMAL);
        painter.galley(rect.center() - g.size() / 2.0, g, ink);
        if self.uploads.is_empty() {
            return;
        }
        Frame::NONE.fill(t.card_soft).stroke(Stroke::new(1.0, t.line)).corner_radius(corner(RADIUS_SM)).inner_margin(Margin::same(4)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ScrollArea::vertical().id_salt("dl-uploads").max_height(240.0).stick_to_bottom(true).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for upload in &self.uploads {
                    let (words, ink) = match &upload.state {
                        UploadState::Queued => ("queued".to_string(), t.muted),
                        UploadState::Uploading => ("uploading".to_string(), t.accent),
                        UploadState::Done(status) => (import_words(*status).to_string(), t.text),
                        UploadState::Failed(why) => (format!("failed: {why}"), t.danger),
                    };
                    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
                    let state = text::line(ui.ctx(), &clip(&words, 40), SMALL, REGULAR, ink, text::NORMAL);
                    let size = text::line(ui.ctx(), &size_words(upload.size), SMALL, REGULAR, t.muted, text::NORMAL);
                    let right = row.right() - 8.0 - state.size().x;
                    let middle = right - 10.0 - size.size().x;
                    let name = text::line(ui.ctx(), &upload.name, SMALL, REGULAR, ink, text::NORMAL);
                    let y = |h: f32| row.center().y - h / 2.0;
                    let name_clip = Rect::from_min_max(row.min, pos2(middle - 10.0, row.bottom()));
                    ui.painter().with_clip_rect(name_clip).galley(pos2(row.left() + 8.0, y(name.size().y)), name, ink);
                    ui.painter().galley(pos2(middle, y(size.size().y)), size, t.muted);
                    ui.painter().galley(pos2(right, y(state.size().y)), state, ink);
                }
            });
        });
    }

    /// "gallery": a site's search, downloaded whole or up to a limit.
    fn gallery(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let gugs = self.downloaders.as_ref().map(|d| d.gugs.clone()).unwrap_or_default();
        if gugs.is_empty() {
            note(ui, if self.downloaders.is_some() { "This server has no gallery downloaders." } else { "Asking the server for its downloaders\u{2026}" });
        } else {
            let names: Vec<String> = gugs.iter().map(|g| if g.functional { g.name.clone() } else { format!("{} (no parser)", g.name) }).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            self.gug = self.gug.min(gugs.len() - 1);
            let width = ui.available_width();
            kit::labelled(ui, "downloader", |ui| kit::select(ui, "dl-gug", &mut self.gug, &names, width));
            let gug = &gugs[self.gug];
            let caption = if gug.initial_search_text.is_empty() { "search query" } else { &gug.initial_search_text };
            kit::labelled_field(ui, caption, Field::new(&mut self.query).hint(&gug.example_search_text));
            kit::labelled_field(ui, "file limit (0 or empty = everything)", Field::new(&mut self.limit).hint("0"));
            let suggested = if self.query.trim().is_empty() { String::new() } else { format!("{}: {}", gug.name, self.query.trim()) };
            kit::labelled_field(ui, "job name (optional)", Field::new(&mut self.name).hint(&suggested));
            let ready = gug.functional && !self.query.trim().is_empty() && !self.creating;
            if ui.add(Button::new("search and download").primary().fill().enabled(ready)).clicked() {
                self.create(&ctx, JobKind::Gallery, Vec::new(), Vec::new(), Some((gug.name.clone(), self.query.trim().to_string())));
            }
            if !gug.example_url.is_empty() {
                note(ui, &format!("First page: {}", gug.example_url));
            }
        }
        // `.dl-import`: definitions brought over from Hydrus
        if ui.add(Button::new(if self.importing { "import Hydrus downloaders \u{25be}" } else { "import Hydrus downloaders \u{25b8}" }).link()).clicked() {
            self.importing = !self.importing;
        }
        if self.importing {
            note(ui, "Paste the JSON of Hydrus url classes, parsers or gallery url generators (an object, a list, or a whole network domain manager dump). They are kept and loaded on every start.");
            kit::text_area(ui, &mut self.hydrus_json, "[50, \"my url class\", 15, [...]]", None, 4);
            if ui.add(Button::new("import").small().enabled(!self.hydrus_json.trim().is_empty())).clicked() {
                let json = self.hydrus_json.clone();
                self.run(&ctx, move |client| {
                    Msg::Imported(client.import_downloaders(&json).map_err(|e| e.to_string()).map(|r| {
                        format!(
                            "imported {} object{}; {} url classes, {} parsers, {} gallery generators in all",
                            r.imported,
                            if r.imported == 1 { "" } else { "s" },
                            r.downloaders.url_classes,
                            r.downloaders.parsers,
                            r.downloaders.gugs.len()
                        )
                    }))
                });
            }
            if let Some(said) = &self.import_note {
                note(ui, said);
            }
        }
    }

    /// `.dl-main`: the jobs, and the chosen one's items and log.
    fn main(&mut self, ui: &mut Ui, space: Rect) {
        let t = kit::tokens(ui.ctx());
        let ctx = ui.ctx().clone();
        ui.spacing_mut().item_spacing.y = 16.0;
        let mut act: Option<(u64, &'static str)> = None;
        kit::card(ui, 14.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "jobs", 14.0, BOLD, t.text);
            if self.jobs.is_empty() {
                kit::say(ui, if self.asked.is_some() && !self.asking { "no jobs yet" } else { "asking the server\u{2026}" }, 13.0, REGULAR, t.muted);
                return;
            }
            // `.jobs-card { max-height: 46vh }`
            ScrollArea::vertical().id_salt("dl-jobs").max_height((space.height() * 0.46 - 60.0).max(90.0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for job in &self.jobs {
                    let (chosen, pressed) = job_row(ui, job, self.selected == Some(job.id));
                    if let Some(action) = pressed {
                        act = Some((job.id, action));
                    } else if chosen {
                        self.selected = Some(job.id);
                    }
                }
            });
        });
        if let Some((id, "open")) = act {
            self.opened = self.jobs.iter().find(|j| j.id == id).map(|j| (j.id, j.name.clone()));
        } else if let Some((id, action)) = act {
            self.run(&ctx, move |client| {
                let done = if action == "remove" { client.delete_job(id).map(|_| ()) } else { client.job_action(id, action).map(|_| ()) };
                Msg::Acted(done.map_err(|e| e.to_string()))
            });
        }
        let Some(job) = self.selected.and_then(|id| self.jobs.iter().find(|j| j.id == id)).cloned() else { return };
        let tall = ui.available_height() - 28.0;
        if tall < 120.0 {
            return;
        }
        kit::card(ui, 14.0, |ui| {
            ui.set_min_height(tall);
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                kit::say(ui, &clip(&format!("#{} {}", job.id, job.name), 44), 14.0, BOLD, t.text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let labels = [format!("all {}", job.total), format!("done {}", job.done), format!("skipped {}", job.skipped), format!("failed {}", job.failed)];
                    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                    kit::segmented(ui, "dl-filter", &mut self.filter, &labels);
                });
            });
            // the log takes a quarter of the card, the items the rest
            let log_h = if self.log.is_empty() { 0.0 } else { (tall * 0.26).clamp(60.0, 150.0) };
            let items_h = (ui.available_height() - log_h - if log_h > 0.0 { 10.0 } else { 0.0 }).max(40.0);
            let fresh = self.detail.is_some_and(|key| key.0 == job.id && key.1 == self.filter);
            let rows = if fresh { &self.items[..] } else { &[] };
            ScrollArea::vertical().id_salt("dl-items").max_height(items_h).auto_shrink(false).show_rows(ui, 28.0, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for item in &rows[range] {
                    item_row(ui, item);
                }
            });
            if rows.is_empty() {
                // over the empty list, not under it
                let at = ui.min_rect().left_top() + vec2(0.0, 44.0);
                let g = text::line(ui.ctx(), if fresh { "no items" } else { "asking the server\u{2026}" }, 13.0, REGULAR, t.muted, text::NORMAL);
                ui.painter().galley(at, g, t.muted);
            }
            if log_h > 0.0 {
                Frame::NONE.fill(t.card_soft).stroke(Stroke::new(1.0, t.line)).corner_radius(corner(RADIUS_SM)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
                    ScrollArea::vertical().id_salt("dl-log").max_height(log_h - 14.0).auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for line in &self.log {
                            let ink = match line.level {
                                LogLevel::Info => t.text,
                                LogLevel::Warn => tokens::STATE_PAUSED,
                                LogLevel::Error => t.danger,
                            };
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                kit::say(ui, &crate::dialogs::ago(now, line.time_ms), SMALL, REGULAR, t.muted);
                                kit::say(ui, &clip(&line.text, 160), SMALL, REGULAR, ink);
                            });
                        }
                    });
                });
            }
        });
    }
}

/// `.small-note`: a muted paragraph of small text.
fn note(ui: &mut Ui, words: &str) {
    let t = kit::tokens(ui.ctx());
    note_in(ui, words, t.muted);
}

fn note_in(ui: &mut Ui, words: &str, ink: egui::Color32) {
    let g = text::wrapped(ui.ctx(), words, SMALL, REGULAR, ink, 1.45, ui.available_width());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
    ui.painter().galley(rect.min, g, ink);
}

/// Text cut to `most` characters, with an ellipsis when it was longer.
fn clip(words: &str, most: usize) -> String {
    if words.chars().count() <= most {
        return words.to_string();
    }
    let mut cut: String = words.chars().take(most.saturating_sub(1)).collect();
    cut.push('\u{2026}');
    cut
}

fn import_words(status: ImportStatus) -> &'static str {
    match status {
        ImportStatus::Added => "added",
        ImportStatus::AlreadyPresent => "already present",
        ImportStatus::Restored => "restored",
        ImportStatus::SkippedDeleted => "skipped: deleted before",
    }
}

fn kind_words(kind: JobKind) -> &'static str {
    match kind {
        JobKind::ImportPaths => "import paths",
        JobKind::ImportUrls => "import urls",
        JobKind::Gallery => "gallery",
        JobKind::Subscription => "subscription",
        JobKind::RecoverFiles => "recover files",
    }
}

fn state_of(state: JobState) -> (&'static str, State) {
    match state {
        JobState::Queued => ("QUEUED", State::Waiting),
        JobState::Running => ("RUNNING", State::Busy),
        JobState::Paused => ("PAUSED", State::Paused),
        JobState::Done => ("DONE", State::Good),
        JobState::Failed => ("FAILED", State::Dead),
        JobState::Cancelled => ("CANCELLED", State::Dead),
    }
}

/// `.job-row`: a job's state, name and counts over its bar. Says whether
/// the row was clicked, and which of its buttons was pressed.
fn job_row(ui: &mut Ui, job: &JobInfo, selected: bool) -> (bool, Option<&'static str>) {
    let t = kit::tokens(ui.ctx());
    let mut pressed = None;
    let line = if selected { t.select() } else { t.line };
    let out = Frame::NONE.fill(t.card_soft).stroke(Stroke::new(1.0, line)).corner_radius(corner(RADIUS_SM)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
        let finished = job.done + job.skipped + job.failed;
        ui.horizontal(|ui| {
            let (words, state) = state_of(job.state);
            kit::state_pill(ui, words, state);
            kit::say(ui, &clip(&format!("#{} {}", job.id, job.name), 36), 12.5, BOLD, t.text);
            kit::say(ui, kind_words(job.kind), 11.0, REGULAR, t.muted);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let done = job.state.is_final();
                let open = ui.add(Button::new("open").small());
                kit::tooltip(ui, &open, "open this job's files as a page");
                if open.clicked() {
                    pressed = Some("open");
                }
                if done && ui.add(Button::new("remove").small()).clicked() {
                    pressed = Some("remove");
                }
                if !done && ui.add(Button::new("cancel").small().danger()).clicked() {
                    pressed = Some("cancel");
                }
                if matches!(job.state, JobState::Paused | JobState::Failed) && ui.add(Button::new("resume").small()).clicked() {
                    pressed = Some("resume");
                }
                if matches!(job.state, JobState::Running | JobState::Queued) && ui.add(Button::new("pause").small()).clicked() {
                    pressed = Some("pause");
                }
                ui.add_space(6.0);
                let mut counts = format!("{} / {}", commas(u64::from(finished)), commas(u64::from(job.total)));
                if job.skipped > 0 {
                    counts.push_str(&format!(" \u{b7} {} skipped", job.skipped));
                }
                if job.failed > 0 {
                    counts.push_str(&format!(" \u{b7} {} failed", job.failed));
                }
                kit::say(ui, &counts, 12.5, REGULAR, t.text);
            });
        });
        let share = if job.total > 0 { finished as f32 / job.total as f32 } else { 0.0 };
        kit::progress(ui, Some(share), None);
        if let Some(error) = &job.error {
            kit::say(ui, &clip(error, 120), SMALL, REGULAR, t.danger);
        }
    });
    let rect = out.response.rect;
    // the buttons are inside the row: a click on one is not a click on the row
    let chosen = pressed.is_none() && ui.rect_contains_pointer(rect) && ui.input(|i| i.pointer.primary_clicked());
    (chosen, pressed)
}

/// `.job-item`: one line of a job: its state, where it came from, what
/// was said of it, and the file it became.
fn item_row(ui: &mut Ui, item: &JobItemInfo) {
    let t = kit::tokens(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let dot = match item.status {
        JobItemStatus::Pending => t.line_strong,
        JobItemStatus::Working => t.accent,
        JobItemStatus::Done => tokens::STATE_GOOD,
        JobItemStatus::Skipped => t.muted,
        JobItemStatus::Failed => t.danger,
    };
    let painter = ui.painter();
    // its state washes in from the left
    kit::paint::wash(painter, rect, 6.0, dot, 0.22, 0.26);
    let file = item.file_id.map(|id| text::line(ui.ctx(), &format!("#{id}"), SMALL, SEMIBOLD, t.accent, text::NORMAL));
    let right = rect.right() - 8.0 - file.as_ref().map_or(0.0, |g| g.size().x + 10.0);
    let left = rect.left() + 10.0;
    // the source takes what it needs up to 60% of the row, the note the rest
    let source = text::line(ui.ctx(), &item.source, SMALL, REGULAR, t.text, text::NORMAL);
    let source_w = source.size().x.min((right - left) * 0.6);
    let y = |h: f32| rect.center().y - h / 2.0;
    painter.with_clip_rect(Rect::from_min_max(pos2(left, rect.top()), pos2(left + source_w, rect.bottom()))).galley(pos2(left, y(source.size().y)), source, t.text);
    if !item.note.is_empty() {
        let note = text::line(ui.ctx(), &item.note, SMALL, REGULAR, t.muted, text::NORMAL);
        let at = left + source_w + 12.0;
        painter.with_clip_rect(Rect::from_min_max(pos2(at, rect.top()), pos2(right, rect.bottom()))).galley(pos2(at, y(note.size().y)), note, t.muted);
    }
    if let Some(g) = file {
        painter.galley(pos2(rect.right() - 8.0 - g.size().x, y(g.size().y)), g, t.accent);
    }
}
