//! Where the library lives, for the owner (`LibrarySetup.tsx`): the
//! settings page's library card (where it is, moving over from Hydrus,
//! opening another library, restoring a backup, saying where the files
//! went, the database backups and the repair), and the gate the whole
//! view has: the welcome on a new, empty library, the progress of an
//! import or a switch, and a warning when the files' folder is missing.
//!
//! Every folder is the server's: they are browsed through it
//! (`/setup/folders`), never through a dialog of this computer's. A key
//! that may not read `/setup` sees none of this.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Context, Id, Layout, ScrollArea, Sense, Stroke, StrokeKind, Ui, vec2};
use hyrust_api_types::{BackupEntry, BackupSettingsBody, BackupStatus, FolderKind, FolderListing, HydrusCheck, RecoverScan, SetupStatus, SetupTask, SetupTaskState};
use hyrust_client::Client;

use crate::keys::{note, wrapped};
use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::{STATE_GOOD, Tokens};
use crate::kit::{self, Button, Field};
use crate::search::{commas, size_words};
use crate::stats::{Date, date};

/// The frame the settings card last showed its dialog in: the gate
/// leaves its own away then, so one task is not shown twice.
static CARD_DIALOG: AtomicU64 = AtomicU64::new(0);

/// What the library dialog shows.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    Welcome,
    Import,
    Open,
    Restore,
    Files,
}

enum Msg {
    Status(Result<SetupStatus, String>),
    Folders(u8, String, Result<FolderListing, String>),
    Hydrus(String, Result<HydrusCheck, String>),
    Backups(String, Result<Vec<BackupEntry>, String>),
    /// A change of library was taken on (or not).
    Started(Result<(), String>),
    Welcomed(Result<(), String>),
    Backup(Result<BackupStatus, String>, bool),
    Scan(Result<RecoverScan, String>),
    Queued(Result<String, String>),
}

fn kind_name(kind: FolderKind) -> Option<&'static str> {
    match kind {
        FolderKind::Folder => None,
        FolderKind::Hydrus => Some("Hydrus"),
        FolderKind::Hyrust => Some("Hyrust"),
        FolderKind::Backup => Some("backups"),
    }
}

/// `FolderPicker`: the server's folders. A press opens a folder; the
/// folder shown is the one picked.
pub(crate) struct Picker {
    which: u8,
    path: String,
    typed: String,
    listing: Option<Result<FolderListing, String>>,
    /// The path asked for and not yet answered.
    asked: Option<String>,
    /// The listing has just come: its folder is picked once.
    fresh: bool,
}

impl Picker {
    pub(crate) fn new(which: u8, start: &str) -> Self {
        Self { which, path: start.to_string(), typed: start.to_string(), listing: None, asked: None, fresh: false }
    }

    /// The folder the server last listed, when it could be read.
    pub(crate) fn shown(&self) -> Option<&str> {
        self.listing.as_ref().and_then(|l| l.as_ref().ok()).map(|l| l.path.as_str()).filter(|p| !p.is_empty())
    }

    fn go(&mut self, path: String) {
        (self.typed, self.listing, self.asked) = (path.clone(), None, None);
        self.path = path;
    }

    pub(crate) fn take(&mut self, path: String, result: Result<FolderListing, String>) {
        if self.asked.as_deref() == Some(&path) && self.path == path {
            (self.listing, self.fresh) = (Some(result), true);
        }
    }

    /// Draws the picker. Gives the path to ask the server for, if one is
    /// due, and the folder picked, when its listing has just come.
    pub(crate) fn ui(&mut self, ui: &mut Ui, t: &Tokens, want: FolderKind, compact: bool) -> (Option<String>, Option<(String, FolderKind)>) {
        let ask = (self.asked.as_deref() != Some(&self.path)).then(|| {
            self.asked = Some(self.path.clone());
            self.path.clone()
        });
        let mut picked = None;
        if std::mem::take(&mut self.fresh)
            && let Some(Ok(l)) = &self.listing
            && l.path == self.path
            && !self.path.is_empty()
        {
            picked = Some((l.path.clone(), l.kind));
        }
        let mut to = None;
        // `.folder-path`
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let parent = self.listing.as_ref().and_then(|l| l.as_ref().ok()).and_then(|l| l.parent.clone());
            let up = ui.add(Button::new("up").small().enabled(parent.is_some()));
            kit::tooltip(ui, &up, "up one folder");
            if up.clicked() {
                to = parent;
            }
            let field = Field::new(&mut self.typed).hint("drives").width((ui.available_width() - 56.0).max(120.0)).id(Id::unique(("folder-typed", self.which))).show(ui);
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add(Button::new("go").small()).clicked() || entered {
                to = Some(self.typed.trim().to_string());
            }
        });
        // `.folder-list`
        let tall = if compact { 110.0 } else { 220.0 };
        let (frame, _) = ui.allocate_exact_size(vec2(ui.available_width(), tall), Sense::hover());
        ui.painter().rect_filled(frame, 10.0, t.card_soft);
        ui.painter().rect_stroke(frame, 10.0, Stroke::new(1.0, t.line), StrokeKind::Inside);
        ui.scope_builder(egui::UiBuilder::new().max_rect(frame.shrink(4.0)), |ui| {
            ScrollArea::vertical().id_salt(("folder-list", self.which)).auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                match &self.listing {
                    None => drop(kit::say(ui, "loading\u{2026}", 12.5, REGULAR, t.muted)),
                    Some(Err(e)) => wrapped(ui, e, 12.5, t.danger),
                    Some(Ok(l)) if l.folders.is_empty() => drop(kit::say(ui, "no folders here", 12.5, REGULAR, t.muted)),
                    Some(Ok(l)) => {
                        for f in &l.folders {
                            let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                            if response.hovered() {
                                ui.painter().rect_filled(row, 6.0, t.card);
                            }
                            let wanted = f.kind == want && want != FolderKind::Folder;
                            let ink = if wanted { t.accent } else { t.text };
                            let g = text::line(ui.ctx(), &f.name, 13.0, if wanted { SEMIBOLD } else { REGULAR }, ink, 1.3);
                            let mut x = row.left() + 8.0 + g.size().x + 8.0;
                            ui.painter().with_clip_rect(row).galley(egui::pos2(row.left() + 8.0, row.center().y - g.size().y / 2.0), g, ink);
                            // `.folder-tag`
                            if let Some(name) = kind_name(f.kind) {
                                let g = text::line(ui.ctx(), name, 11.0, BOLD, t.text, 1.3);
                                let pill = egui::Rect::from_min_size(egui::pos2(x, row.center().y - g.size().y / 2.0 - 2.0), g.size() + vec2(14.0, 4.0));
                                ui.painter().rect_filled(pill, pill.height() / 2.0, t.accent_soft);
                                ui.painter().galley(pill.min + vec2(7.0, 2.0), g, t.text);
                                x = pill.right();
                            }
                            let _ = x;
                            if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                to = Some(f.path.clone());
                            }
                        }
                    }
                }
            });
        });
        if let Some(to) = to {
            self.go(to);
        }
        (ask, picked)
    }
}

/// What the gate asks of the view around it.
#[derive(Default)]
pub struct Gate {
    /// The server came back on another library, or with its files in
    /// another folder: the view is to start afresh there.
    pub moved: bool,
}

pub struct Library {
    client: Client,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    /// Tells this one's widgets from the other's (the card's, the gate's).
    gate: bool,
    /// None: not read yet, or this key may not (nothing is shown).
    status: Option<SetupStatus>,
    asked: Option<Instant>,
    asking: bool,
    /// The library and its files' folder when first seen.
    first: Option<String>,
    moved: bool,
    step: Option<Step>,
    /// The welcome was closed here.
    closed: bool,
    error: Option<String>,
    /// A task was started here: its outcome is shown.
    started: bool,
    starting: bool,
    /// The task once seen: a restarting server knows of none.
    seen: Option<SetupTask>,
    picker: Picker,
    folder: String,
    kind: Option<FolderKind>,
    check: Option<HydrusCheck>,
    beside: bool,
    backups: Vec<BackupEntry>,
    chosen: usize,
    root: String,
    // the database backups
    backup: Option<BackupStatus>,
    dir: Option<String>,
    every: Option<String>,
    keep: Option<String>,
    browse: Option<Picker>,
    backup_busy: Option<&'static str>,
    backup_error: Option<String>,
    // the repair
    scan: Option<RecoverScan>,
    repairing: bool,
    said: Option<String>,
    repair_error: Option<String>,
}

impl Library {
    /// `gate`: the one the whole view has, not the settings page's card.
    pub fn new(client: Client, gate: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            client,
            tx,
            rx,
            gate,
            status: None,
            asked: None,
            asking: false,
            first: None,
            moved: false,
            step: None,
            closed: false,
            error: None,
            started: false,
            starting: false,
            seen: None,
            picker: Picker::new(0, ""),
            folder: String::new(),
            kind: None,
            check: None,
            beside: true,
            backups: Vec::new(),
            chosen: 0,
            root: String::new(),
            backup: None,
            dir: None,
            every: None,
            keep: None,
            browse: None,
            backup_busy: None,
            backup_error: None,
            scan: None,
            repairing: false,
            said: None,
            repair_error: None,
        }
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&client));
            ctx.request_repaint();
        });
    }

    fn task(&self) -> Option<&SetupTask> {
        self.status.as_ref().and_then(|s| s.task.as_ref()).or(self.seen.as_ref())
    }

    /// An import is running, or the server is restarting on another library.
    fn busy(&self) -> bool {
        self.task().is_some_and(|t| t.state == SetupTaskState::Running || (t.state == SetupTaskState::Done && t.restarting))
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Status(result) => {
                    self.asking = false;
                    match result {
                        Ok(s) => {
                            // the server came back elsewhere: the view starts afresh there
                            let now = format!("{}\n{}", s.root, s.files_root);
                            match &self.first {
                                None => self.first = Some(now),
                                Some(first) if *first != now => self.moved = true,
                                _ => {}
                            }
                            if let Some(task) = &s.task {
                                self.seen = Some(task.clone());
                            }
                            self.status = Some(s);
                        }
                        // while it restarts the server does not answer: what was known stays
                        Err(_) if self.busy() => {}
                        Err(_) => self.status = None,
                    }
                }
                Msg::Folders(which, path, result) => {
                    if which == 0 {
                        self.picker.take(path, result);
                    } else if let Some(browse) = &mut self.browse {
                        browse.take(path, result);
                    }
                }
                Msg::Hydrus(folder, result) if folder == self.folder => match result {
                    Ok(check) => self.check = Some(check),
                    Err(e) => self.error = Some(e),
                },
                Msg::Backups(folder, result) if folder == self.folder => match result {
                    Ok(backups) => (self.backups, self.chosen) = (backups, 0),
                    Err(e) => self.error = Some(e),
                },
                Msg::Hydrus(..) | Msg::Backups(..) => {}
                Msg::Started(result) => {
                    self.starting = false;
                    match result {
                        Ok(()) => (self.started, self.asked) = (true, None),
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Welcomed(result) => match result {
                    Ok(()) => (self.step, self.closed, self.asked) = (None, true, None),
                    Err(e) => self.error = Some(e),
                },
                Msg::Backup(result, acted) => {
                    if acted {
                        self.backup_busy = None;
                    }
                    match result {
                        Ok(b) => {
                            if acted {
                                (self.dir, self.every, self.keep, self.backup_error) = (None, None, None, None);
                            }
                            self.backup = Some(b);
                        }
                        Err(e) if acted => self.backup_error = Some(e),
                        Err(_) => self.backup = None,
                    }
                }
                Msg::Scan(result) => {
                    self.repairing = false;
                    match result {
                        Ok(scan) => (self.scan, self.repair_error) = (Some(scan), None),
                        Err(e) => self.repair_error = Some(e),
                    }
                }
                Msg::Queued(result) => {
                    self.repairing = false;
                    match result {
                        Ok(said) => (self.said, self.repair_error) = (Some(said), None),
                        Err(e) => self.repair_error = Some(e),
                    }
                }
            }
        }
        // fast while something is happening (an import, a restart), then now and again
        let every = Duration::from_secs(if self.busy() { 1 } else { 60 });
        if !self.asking && self.asked.is_none_or(|at| at.elapsed() >= every) {
            (self.asking, self.asked) = (true, Some(Instant::now()));
            self.run(ctx, |c| Msg::Status(c.setup().map_err(|e| e.to_string())));
            if !self.gate {
                self.run(ctx, |c| Msg::Backup(c.backup_status().map_err(|e| e.to_string()), false));
            }
        }
        if self.busy() || self.step.is_some() {
            ctx.request_repaint_after(every);
        }
    }

    fn open(&mut self, step: Step) {
        (self.step, self.error, self.started) = (Some(step), None, false);
        (self.picker, self.folder, self.kind, self.check, self.backups) = (Picker::new(0, ""), String::new(), None, None, Vec::new());
        self.root = self.status.as_ref().map(|s| format!("{}-restored", s.root)).unwrap_or_default();
    }

    /// The whole view's part: the welcome on a new, empty library, the
    /// progress of an import or a restart, and the warning when the
    /// files' folder is not there.
    pub fn gate(&mut self, ui: &mut Ui, over: egui::Rect, t: &Tokens) -> Gate {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let Some(status) = self.status.clone() else { return Gate::default() };
        // `.setup-banner`
        if status.files_missing {
            let mut locate = false;
            egui::Area::new(Id::unique("library-banner")).order(egui::Order::Middle).fixed_pos(over.center_top() + vec2(-(over.width() * 0.4).min(420.0), 8.0)).show(&ctx, |ui| {
                egui::Frame::new().fill(t.card).stroke(Stroke::new(1.0, t.danger)).corner_radius(12.0).inner_margin(10.0).show(ui, |ui| {
                    ui.set_max_width((over.width() * 0.8).min(840.0));
                    ui.spacing_mut().item_spacing.y = 6.0;
                    wrapped(ui, &format!("The library's files folder is not there: {}. If it is on an external drive, plug the drive in. Pictures and videos will not open until it is back.", status.files_root), 12.5, t.danger);
                    locate = ui.add(Button::new("the files are somewhere else\u{2026}").small()).clicked();
                });
            });
            if locate {
                self.open(Step::Files);
            }
        }
        // the settings card's own dialog shows the same task: not twice
        let card_has_it = CARD_DIALOG.load(Ordering::Relaxed) + 1 >= ctx.cumulative_frame_nr();
        if self.step.is_none() && !card_has_it && (self.busy() || (status.needs_welcome && !self.closed)) {
            self.open(Step::Welcome);
        }
        if !card_has_it {
            self.dialog(&ctx, &status, t);
        }
        Gate { moved: std::mem::take(&mut self.moved) }
    }

    /// `LibraryCard`: where the library is, and the ways to change it.
    pub fn card(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let Some(status) = self.status.clone() else { return };
        let mut open = None;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "library", 14.0, BOLD, t.text);
            // `.setup-where`
            let row = |ui: &mut Ui, name: &str, path: &str, missing: bool| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let g = text::line(ui.ctx(), name, 12.5, REGULAR, t.muted, 1.3);
                    let (rect, _) = ui.allocate_exact_size(vec2(90.0, g.size().y), Sense::hover());
                    ui.painter().galley(rect.min, g, t.muted);
                    let g = text::mono(ui.ctx(), path, 12.0, REGULAR, t.text, 1.3, 0.0);
                    let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                    ui.painter().galley(rect.min, g, t.text);
                    if missing {
                        kit::say(ui, "not found", 12.5, SEMIBOLD, t.danger);
                    }
                });
            };
            row(ui, "library", &status.root, false);
            row(ui, "files", &status.files_root, status.files_missing);
            if status.thumbs_root != status.files_root {
                row(ui, "thumbnails", &status.thumbs_root, false);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                for (label, step) in [("move over from Hydrus\u{2026}", Step::Import), ("open another library\u{2026}", Step::Open), ("restore from a backup\u{2026}", Step::Restore), ("files are in another folder\u{2026}", Step::Files)] {
                    if ui.add(Button::new(label)).clicked() {
                        open = Some(step);
                    }
                }
            });
            if !status.desktop {
                note(ui, "After switching, restart hyrustd with the new library's folder as --root.", t);
            }
            self.backup_ui(ui, t);
            self.repair_ui(ui, &status, t);
        });
        if let Some(step) = open {
            self.open(step);
        }
        if self.step.is_some() {
            CARD_DIALOG.store(ctx.cumulative_frame_nr(), Ordering::Relaxed);
            self.dialog(&ctx, &status, t);
        }
    }

    /// `LibraryDialog`: the welcome choices, a change of library, or the
    /// task under way.
    fn dialog(&mut self, ctx: &Context, status: &SetupStatus, t: &Tokens) {
        let Some(step) = self.step else { return };
        let busy = self.busy();
        let salt = if self.gate { "library-gate" } else { "library-card" };
        let head = if status.needs_welcome { "Welcome to Hyrust" } else { "Library" };
        let task = self.task().filter(|_| busy || self.started).cloned();
        let ((), dismissed) = kit::dialog(ctx, Id::unique(salt), 660.0, head, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            if let Some(task) = &task {
                self.task_ui(ui, task, status.desktop, t);
            } else {
                match step {
                    Step::Welcome => self.welcome_ui(ui, status, t),
                    Step::Import => self.import_ui(ui, status, t),
                    Step::Open => self.open_ui(ui, status, t),
                    Step::Restore => self.restore_ui(ui, t),
                    Step::Files => self.files_ui(ui, status, t),
                }
            }
            if let Some(e) = &self.error {
                wrapped(ui, e, 12.5, t.danger);
            }
        });
        // nothing closes it while the library is being changed
        if dismissed && !busy {
            (self.step, self.closed) = (None, true);
        }
    }

    fn welcome_ui(&mut self, ui: &mut Ui, status: &SetupStatus, t: &Tokens) {
        kit::say(ui, if status.needs_welcome { "This library is new and empty. How would you like to start?" } else { "Where should Hyrust's library be?" }, 13.0, REGULAR, t.muted);
        let fresh = format!("Keep this empty library at {} and add files yourself.", status.root);
        let mut choices = vec![
            ("Move over from Hydrus", "Bring in a Hydrus database, tags, subscriptions and all. Hyrust takes over its files where they are, on another drive too.", 0),
            ("Open another library", "Use a Hyrust library in another folder or on an external drive, or make a new one there.", 1),
            ("Restore from a backup", "Get a library back from a database backup Hyrust made, after losing a drive or the database.", 2),
        ];
        if status.needs_welcome {
            choices.push(("Start fresh", fresh.as_str(), 3));
        }
        let mut chosen = None;
        // `.setup-choice`
        for (title, words, which) in choices {
            let width = ui.available_width();
            let body = text::wrapped(ui.ctx(), words, 12.5, REGULAR, t.muted, 1.4, width - 28.0);
            let (rect, response) = ui.allocate_exact_size(vec2(width, 14.0 + 20.0 + body.size().y + 14.0), Sense::click());
            ui.painter().rect_filled(rect, 12.0, if response.hovered() { t.card_soft } else { t.card });
            ui.painter().rect_stroke(rect, 12.0, Stroke::new(1.0, if response.hovered() { t.accent } else { t.line_strong }), StrokeKind::Inside);
            let g = text::line(ui.ctx(), title, 14.0, BOLD, t.text, 1.3);
            ui.painter().galley(rect.min + vec2(14.0, 12.0), g, t.text);
            ui.painter().galley(rect.min + vec2(14.0, 14.0 + 20.0), body, t.muted);
            if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                chosen = Some(which);
            }
        }
        match chosen {
            Some(0) => self.open(Step::Import),
            Some(1) => self.open(Step::Open),
            Some(2) => self.open(Step::Restore),
            Some(_) => self.run(ui.ctx(), |c| Msg::Welcomed(c.setup_welcomed().map_err(|e| e.to_string()))),
            None => {}
        }
        if !status.needs_welcome || chosen.is_none() {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(Button::new("close").small()).clicked() {
                        (self.step, self.closed) = (None, true);
                    }
                });
            });
        }
    }

    /// The picker of a step, asking the server as it goes. Gives the
    /// folder picked, when its listing has just come.
    fn pick(&mut self, ui: &mut Ui, t: &Tokens, want: FolderKind, compact: bool) -> Option<(String, FolderKind)> {
        let (ask, picked) = self.picker.ui(ui, t, want, compact);
        if let Some(path) = ask {
            self.run(ui.ctx(), move |c| {
                let found = c.folders(&path).map_err(|e| e.to_string());
                Msg::Folders(0, path, found)
            });
        }
        if let Some((path, kind)) = &picked {
            (self.folder, self.kind, self.error) = (path.clone(), Some(*kind), None);
        }
        picked
    }

    /// `back` at the left, the step's own button at the right. Says
    /// whether the button was pressed.
    fn actions(&mut self, ui: &mut Ui, back: &str, label: &str, enabled: bool) -> bool {
        let mut go = false;
        ui.horizontal(|ui| {
            if ui.add(Button::new(back)).clicked() {
                // back to the choices; a step with nothing before it only closes
                (self.step, self.error) = ((back == "back").then_some(Step::Welcome), None);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                go = ui.add(Button::new(label).primary().enabled(enabled && !self.starting)).clicked();
            });
        });
        if go {
            (self.starting, self.error) = (true, None);
        }
        go
    }

    fn import_ui(&mut self, ui: &mut Ui, status: &SetupStatus, t: &Tokens) {
        wrapped(ui, "Close Hydrus first, for good: Hyrust takes its place. Then find the folder that holds client.db (Hydrus's db folder). Folders marked Hydrus are ones.", 12.5, t.muted);
        let found = self.check.as_ref().is_some_and(|c| c.problem.is_none());
        if let Some((folder, _)) = self.pick(ui, t, FolderKind::Hydrus, found) {
            self.check = None;
            self.run(ui.ctx(), move |c| {
                let check = c.check_hydrus(&folder).map_err(|e| e.to_string());
                Msg::Hydrus(folder, check)
            });
        }
        let mut root = String::new();
        if let Some(check) = self.check.clone() {
            // `.setup-check`
            if let Some(problem) = &check.problem {
                wrapped(ui, problem, 12.5, t.danger);
            } else {
                if let Some(warning) = &check.warning {
                    wrapped(ui, warning, 12.5, t.text);
                }
                let files = check.files_dir.clone().unwrap_or_default();
                let thumbs = check.thumbs_dir.clone().filter(|d| *d != files).map(|d| format!(" and its thumbnails in {d}")).unwrap_or_default();
                wrapped(ui, &format!("{} files in this Hydrus database. Its files are in {files}{thumbs}; Hyrust uses them where they are, nothing is copied.", commas(check.files)), 12.5, t.text);
                kit::say(ui, "Where should Hyrust keep its library (tags, search index, settings)?", 12.5, SEMIBOLD, t.text);
                for (beside, title, path, words) in [
                    (true, "Beside the Hydrus database", check.beside_root.as_str(), "Everything stays together on that drive, and keeps working when the drive's letter changes or it is plugged into another computer."),
                    (false, "On this computer", status.local_root.as_str(), "Faster on a slow drive; the drive still has to be plugged in for pictures and videos."),
                ] {
                    let mut on = self.beside == beside;
                    if kit::checkbox(ui, &mut on, &format!("{title}: {path}")).changed() && on {
                        self.beside = beside;
                    }
                    note(ui, words, t);
                }
                wrapped(ui, &format!("After importing, Hyrust uses {files} as its own files folder: keep it, even when you uninstall Hydrus. Do not run Hydrus on it again, as the two would not know of each other's changes. Subscriptions carry on in Hyrust as they were (paused ones stay paused). Hydrus's database is only read and left as it was, so it stays a copy of your library as it is today."), 12.0, t.muted);
                root = if self.beside { check.beside_root.clone() } else { status.local_root.clone() };
            }
        }
        let label = if self.starting { "starting\u{2026}" } else { "import" };
        if self.actions(ui, "back", label, !root.is_empty()) {
            let folder = self.folder.clone();
            self.run(ui.ctx(), move |c| Msg::Started(c.import_hydrus(&folder, &root).map(|_| ()).map_err(|e| e.to_string())));
        }
    }

    fn open_ui(&mut self, ui: &mut Ui, status: &SetupStatus, t: &Tokens) {
        wrapped(ui, "Choose a folder holding a Hyrust library (marked Hyrust), or an empty folder for a new library.", 12.5, t.muted);
        self.pick(ui, t, FolderKind::Hyrust, false);
        let current = self.folder == status.root;
        if !self.folder.is_empty() {
            let words = match self.kind {
                _ if current => "This is the library in use.".to_string(),
                Some(FolderKind::Hyrust) => format!("Hyrust will restart on the library in {}.", self.folder),
                Some(FolderKind::Hydrus) => "That is a Hydrus database: go back and choose Move over from Hydrus.".to_string(),
                _ => format!("A new, empty library will be made in {}.", self.folder),
            };
            wrapped(ui, &words, 12.5, t.muted);
        }
        let label = if self.kind == Some(FolderKind::Hyrust) { "open" } else { "make library here" };
        if self.actions(ui, "back", label, !self.folder.is_empty() && !current && self.kind != Some(FolderKind::Hydrus)) {
            let folder = self.folder.clone();
            self.run(ui.ctx(), move |c| Msg::Started(c.open_library(&folder).map(|_| ()).map_err(|e| e.to_string())));
        }
    }

    fn restore_ui(&mut self, ui: &mut Ui, t: &Tokens) {
        wrapped(ui, "Find the folder Hyrust keeps its database backups in (marked backups). The backup holds the tags, urls and everything else Hyrust knows; the pictures and videos themselves are used where they were, when they are still there.", 12.5, t.muted);
        if let Some((folder, _)) = self.pick(ui, t, FolderKind::Backup, !self.backups.is_empty()) {
            self.backups.clear();
            self.run(ui.ctx(), move |c| {
                let found = c.backups_in(&folder).map_err(|e| e.to_string());
                Msg::Backups(folder, found)
            });
        }
        if !self.folder.is_empty() && self.backups.is_empty() {
            kit::say(ui, "No backups in this folder.", 12.5, REGULAR, t.muted);
        }
        if !self.backups.is_empty() {
            let names: Vec<String> = self.backups.iter().map(|b| format!("{} ({})", date(b.created_ms, Date::Long), size_words(b.size))).collect();
            self.chosen = self.chosen.min(names.len() - 1);
            kit::labelled(ui, "backup", |ui| kit::select(ui, "library-backup", &mut self.chosen, &names.iter().map(String::as_str).collect::<Vec<_>>(), 320.0));
            kit::labelled_field(ui, "new library folder", Field::new(&mut self.root).id(Id::unique("library-restore-root")));
            wrapped(ui, "A backup is never restored over a library: it goes into a new folder, and the library in use now is left as it is. Afterwards, the library card's repair can find files that are missing and download them again.", 12.0, t.muted);
        }
        let label = if self.starting { "restoring\u{2026}" } else { "restore" };
        let root = self.root.trim().to_string();
        if self.actions(ui, "back", label, !self.backups.is_empty() && !root.is_empty()) {
            let backup = self.backups[self.chosen].path.clone();
            self.run(ui.ctx(), move |c| Msg::Started(c.restore_backup(&backup, &root).map(|_| ()).map_err(|e| e.to_string())));
        }
    }

    fn files_ui(&mut self, ui: &mut Ui, status: &SetupStatus, t: &Tokens) {
        wrapped(ui, &format!("The library looks for its files in {}. If they were moved, choose the folder that holds f00 to fff now. If they are lost, choose an empty folder: Hyrust can then download again the files it has urls for.", status.files_root), 12.5, t.muted);
        self.pick(ui, t, FolderKind::Folder, false);
        if self.actions(ui, "cancel", "use this folder", !self.folder.is_empty() && self.folder != status.files_root) {
            let folder = self.folder.clone();
            self.run(ui.ctx(), move |c| Msg::Started(c.set_files_location(&folder).map(|_| ()).map_err(|e| e.to_string())));
        }
    }

    /// `TaskView`: an import's progress and outcome. After a switch the
    /// server restarts on the new library, and the view starts afresh
    /// when it is back.
    fn task_ui(&mut self, ui: &mut Ui, task: &SetupTask, desktop: bool, t: &Tokens) {
        match task.state {
            SetupTaskState::Running => {
                wrapped(ui, &format!("Working on {}\u{2026} This can take a while for a big library; keep this window open.", task.root), 13.0, t.text);
                if let Some(last) = task.log.last() {
                    let g = text::mono(ui.ctx(), last, 12.0, REGULAR, t.muted, 1.3, 0.0);
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
                    ui.painter().with_clip_rect(rect).galley(rect.min, g, t.muted);
                }
            }
            SetupTaskState::Failed => {
                wrapped(ui, &format!("It did not work: {}", task.error.as_deref().unwrap_or("no reason was given")), 13.0, t.danger);
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if ui.add(Button::new("try again")).clicked() {
                        (self.started, self.seen) = (false, None);
                    }
                });
            }
            SetupTaskState::Done => {
                if !task.report.is_empty() {
                    let same = task.report.iter().all(|l| l.hydrus == l.hyrust);
                    kit::say(ui, if same { "Done. All counts match Hydrus." } else { "Done. Some counts differ from Hydrus (see below)." }, 13.0, SEMIBOLD, if same { STATE_GOOD } else { t.text });
                    // `.setup-report`
                    ScrollArea::vertical().id_salt("library-report").max_height(260.0).show(ui, |ui| {
                        for (what, hydrus, hyrust, ink) in std::iter::once(("what".to_string(), "Hydrus".to_string(), "Hyrust".to_string(), t.muted)).chain(task.report.iter().map(|l| (l.what.clone(), commas(l.hydrus), commas(l.hyrust), if l.hydrus == l.hyrust { t.text } else { t.danger }))) {
                            ui.horizontal(|ui| {
                                for (words, wide) in [(what, 280.0), (hydrus, 120.0), (hyrust, 120.0)] {
                                    let g = text::line(ui.ctx(), &words, 12.5, REGULAR, ink, 1.3);
                                    let (rect, _) = ui.allocate_exact_size(vec2(wide, g.size().y), Sense::hover());
                                    ui.painter().with_clip_rect(rect).galley(rect.min, g, ink);
                                }
                            });
                        }
                    });
                    for n in &task.notes {
                        note(ui, n, t);
                    }
                }
                if task.restarting {
                    wrapped(ui, &format!("Hyrust is restarting on {}\u{2026}", task.root), 13.0, t.text);
                } else {
                    let how = if desktop { "Done.".to_string() } else { format!("Done. Restart hyrustd on the new library to use it: hyrustd --root \"{}\"", task.root) };
                    wrapped(ui, &how, 13.0, t.text);
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if ui.add(Button::new("close")).clicked() {
                            (self.step, self.started, self.closed) = (None, false, true);
                        }
                    });
                }
            }
        }
    }

    /// `BackupSettings`: where the database is copied to, how often, how
    /// many are kept.
    fn backup_ui(&mut self, ui: &mut Ui, t: &Tokens) {
        let Some(b) = self.backup.clone() else { return };
        ui.add_space(4.0);
        kit::say(ui, "database backups", 13.0, BOLD, t.text);
        note(ui, "Copies of the database (tags, urls, ratings, subscriptions: everything but the pictures and videos themselves), kept in a folder of your choice. Put it on another drive than the library. With a backup, a lost database is restored, and lost files are downloaded again from their urls.", t);
        let mut dir = self.dir.clone().unwrap_or_else(|| b.dir.clone().unwrap_or_default());
        let mut every = self.every.clone().unwrap_or_else(|| b.every_hours.to_string());
        let mut keep = self.keep.clone().unwrap_or_else(|| b.keep.to_string());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            kit::say(ui, "backup folder", 12.5, SEMIBOLD, t.muted);
            if Field::new(&mut dir).hint("none: backups are off").width((ui.available_width() - 100.0).max(160.0)).id(Id::unique("library-backup-dir")).show(ui).changed() {
                self.dir = Some(dir.clone());
            }
            if ui.add(Button::new(if self.browse.is_some() { "done" } else { "browse\u{2026}" }).small()).clicked() {
                self.browse = if self.browse.is_some() { None } else { Some(Picker::new(1, &dir)) };
            }
        });
        if let Some(browse) = &mut self.browse {
            let (ask, picked) = browse.ui(ui, t, FolderKind::Backup, true);
            if let Some(path) = ask {
                self.run(ui.ctx(), move |c| {
                    let found = c.folders(&path).map_err(|e| e.to_string());
                    Msg::Folders(1, path, found)
                });
            }
            if let Some((path, _)) = picked {
                self.dir = Some(path.clone());
                dir = path;
            }
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            kit::say(ui, "back up every", 12.5, SEMIBOLD, t.muted);
            if Field::new(&mut every).width(70.0).id(Id::unique("library-backup-every")).show(ui).changed() {
                self.every = Some(every.clone());
            }
            let hours = every.trim().parse::<u32>().unwrap_or(0);
            kit::say(ui, if hours == 0 { "hours (only by hand)" } else { "hours" }, 12.5, REGULAR, t.muted);
            ui.add_space(12.0);
            kit::say(ui, "keep the newest", 12.5, SEMIBOLD, t.muted);
            if Field::new(&mut keep).width(70.0).id(Id::unique("library-backup-keep")).show(ui).changed() {
                self.keep = Some(keep.clone());
            }
        });
        if b.dir_missing {
            wrapped(ui, "The backup folder is not there. If it is on an external drive, plug the drive in.", 12.5, t.danger);
        }
        if let Some(e) = &b.last_error {
            wrapped(ui, &format!("The last backup failed: {e}"), 12.5, t.danger);
        }
        if let Some(e) = &self.backup_error {
            wrapped(ui, e, 12.5, t.danger);
        }
        let (hours, kept) = (every.trim().parse::<u32>().unwrap_or(0), keep.trim().parse::<u32>().unwrap_or(1).max(1));
        let changed = dir.trim() != b.dir.as_deref().unwrap_or("") || hours != b.every_hours || kept != b.keep;
        let idle = self.backup_busy.is_none();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if ui.add(Button::new("save").primary().enabled(changed && idle)).clicked() {
                self.backup_busy = Some("save");
                let body = BackupSettingsBody { dir: Some(dir.trim().to_string()).filter(|d| !d.is_empty()), every_hours: hours, keep: kept };
                self.run(ui.ctx(), move |c| Msg::Backup(c.save_backup_settings(&body).map_err(|e| e.to_string()), true));
            }
            let running = self.backup_busy == Some("run") || b.running;
            if ui.add(Button::new(if running { "backing up\u{2026}" } else { "back up now" }).enabled(b.dir.is_some() && !changed && idle && !b.running)).clicked() {
                self.backup_busy = Some("run");
                self.run(ui.ctx(), |c| Msg::Backup(c.run_backup().map_err(|e| e.to_string()), true));
            }
            kit::say(ui, &format!("the database is {}", size_words(b.database_size)), 12.0, REGULAR, t.muted);
        });
        // `.backup-list`
        for x in &b.backups {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                kit::say(ui, &date(x.created_ms, Date::Long), 12.5, REGULAR, t.text);
                kit::say(ui, &size_words(x.size), 12.5, REGULAR, t.muted);
            });
        }
    }

    /// `Repair`: the database against the files folder.
    fn repair_ui(&mut self, ui: &mut Ui, status: &SetupStatus, t: &Tokens) {
        ui.add_space(4.0);
        kit::say(ui, "repair", 13.0, BOLD, t.text);
        note(ui, "Check that every file the library knows is on disk, and that every file on disk is in the library. Lost files are downloaded again from the urls recorded for them, at the sites' usual pace; only a download that is exactly the lost file is kept.", t);
        let busy = self.repairing;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if ui.add(Button::new(if busy { "working\u{2026}" } else { "check files" }).enabled(!busy && !status.files_missing)).clicked() {
                self.repairing = true;
                self.run(ui.ctx(), |c| Msg::Scan(c.recover_scan().map_err(|e| e.to_string())));
            }
            if status.files_missing {
                kit::say(ui, "the files folder has to be there first", 12.0, REGULAR, t.muted);
            }
        });
        if let Some(scan) = self.scan.clone() {
            wrapped(ui, &format!("{} files checked: {} missing from disk, {} on disk the library does not know.", commas(scan.checked), commas(scan.missing), commas(scan.unknown)), 12.5, t.text);
            if scan.missing > 0 {
                let lost = scan.missing - scan.missing_with_urls.min(scan.missing);
                let none = if lost > 0 { format!("; {} have none and can only come back from a copy of the file", commas(lost)) } else { String::new() };
                wrapped(ui, &format!("{} of the missing files have a url to download them from again{none}.", commas(scan.missing_with_urls)), 12.5, t.text);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                if scan.missing_with_urls > 0 && ui.add(Button::new(&format!("download {} lost files again", commas(scan.missing_with_urls))).primary().enabled(!busy)).clicked() {
                    self.repairing = true;
                    self.run(ui.ctx(), |c| Msg::Queued(c.recover_missing().map(|j| format!("Queued: {}. It runs with the other downloads; its progress is under downloads.", j.name)).map_err(|e| e.to_string())));
                }
                if scan.unknown > 0 && ui.add(Button::new(&format!("bring in {} files found on disk", commas(scan.unknown))).enabled(!busy)).clicked() {
                    self.repairing = true;
                    self.run(ui.ctx(), |c| Msg::Queued(c.recover_unknown().map(|j| format!("Queued: {}. They arrive in the inbox.", j.name)).map_err(|e| e.to_string())));
                }
            });
        }
        if let Some(said) = &self.said {
            wrapped(ui, said, 12.5, t.muted);
        }
        if let Some(e) = &self.repair_error {
            wrapped(ui, e, 12.5, t.danger);
        }
    }
}
