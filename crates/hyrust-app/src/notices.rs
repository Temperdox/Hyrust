//! Notifications (`Notifications.tsx`, `state/notifications.ts`,
//! `SiteSetupDialog.tsx`, `RichText.tsx`): the daemon's notices and this
//! app's own, the bell in the top bar with its unread count and panel, the
//! toasts at the bottom right, and the dialog for a site that needs setting
//! up. Reads and dismissals go back to the daemon, so every open app agrees.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Align, Color32, Context, FontFamily, FontId, Frame, Galley, Id, Layout, Margin, Order, Rect, ScrollArea, Sense, Stroke, TextFormat, Ui, pos2, vec2};
use hyrust_api_types::{NoticeInfo, NoticeKind};
use hyrust_client::Client;

use crate::kit::paint::{self, corner};
use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::{self, RADIUS_SM, Tokens};
use crate::kit::{self, Button, icon};
use crate::stream::Scope;

/// What a notice's button does.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// The page of what a job brought in, under that name.
    OpenJob(u64, String),
    /// The site-setup dialog for this notice.
    SiteSetup(String),
    OpenInbox,
    /// A game's page in the game library.
    OpenGame(u64),
}

impl Act {
    fn label(&self) -> &'static str {
        match self {
            Act::OpenJob(..) => "open",
            Act::SiteSetup(_) => "how to fix",
            Act::OpenInbox => "open inbox",
            Act::OpenGame(_) => "open",
        }
    }
}

/// What the shell is asked to do: which page to open.
#[allow(clippy::enum_variant_names)]
#[derive(Clone, Debug, PartialEq)]
pub enum Press {
    OpenJob(u64, String),
    OpenInbox,
    OpenSettings,
    OpenSubscriptions,
    OpenGame(u64),
}

#[derive(Clone, Debug)]
pub struct Notice {
    id: String,
    remote: Option<u64>,
    kind: NoticeKind,
    title: String,
    body: Option<String>,
    at_ms: u64,
    /// How long the toast shows; `None` until dismissed.
    ttl: Option<Duration>,
    /// The toast is on screen, with how long it has left (paused while
    /// hovered).
    toast: bool,
    left: Option<Duration>,
    read: bool,
    key: Option<String>,
    action: Option<Act>,
}

enum Msg {
    List(Vec<NoticeInfo>),
}

pub struct Notices {
    client: Client,
    list: Vec<Notice>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    stale: bool,
    asked: Option<Instant>,
    panel: bool,
    site_setup: Option<String>,
    last_frame: Option<Instant>,
    /// The game library's notices show, not the files'.
    nexus: bool,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// "just now", "4 min ago", "2 h ago", "3 d ago".
pub fn ago(at_ms: u64) -> String {
    let s = now_ms().saturating_sub(at_ms) / 1000;
    match s {
        0..60 => "just now".to_string(),
        60..3600 => format!("{} min ago", (s as f64 / 60.0).round()),
        3600..86400 => format!("{} h ago", (s as f64 / 3600.0).round()),
        _ => format!("{} d ago", (s as f64 / 86400.0).round()),
    }
}

impl Notice {
    /// The game library's own, which show only on its pages; the rest
    /// show only on the file pages.
    fn is_nexus(&self) -> bool {
        self.id.starts_with(NEXUS)
    }

    /// The game it is about.
    fn game(&self) -> Option<u32> {
        match self.action {
            Some(Act::OpenGame(id)) => Some(id as u32),
            _ => None,
        }
    }
}

/// How the game library's notices' ids begin.
pub const NEXUS: &str = "nexus:";

impl Notices {
    pub fn new(client: Client) -> Self {
        let (tx, rx) = channel();
        Self { client, list: Vec::new(), tx, rx, stale: true, asked: None, panel: false, site_setup: None, last_frame: None, nexus: false }
    }

    /// Which page's notices show: the game library's, or the files'.
    pub fn set_nexus(&mut self, nexus: bool) {
        if self.nexus != nexus {
            self.nexus = nexus;
            self.panel = false;
        }
    }

    /// Whether a notice belongs to the page showing.
    fn here(&self, n: &Notice) -> bool {
        n.is_nexus() == self.nexus && !n.game().is_some_and(|g| Scope::Nexus.hidden(g))
    }

    /// A notice as it may be shown: one about a game stream mode blurs
    /// does not say which, or what happened to it in words of its own.
    fn said(n: &Notice) -> Notice {
        let mut n = n.clone();
        if n.game().is_some_and(|g| Scope::Nexus.blurred(g)) {
            n.title = if n.kind == NoticeKind::Danger { "Something went wrong with a blurred game" } else { "News of a blurred game" }.to_string();
            n.body = None;
        }
        // the server's word of new versions names the games it found
        if n.key.as_deref() == Some("nexus-updates") && Scope::Nexus.mode().on() {
            n.body = None;
        }
        n
    }

    /// A notice event was heard: ask for the list again.
    pub fn nudge(&mut self) {
        self.stale = true;
    }

    pub fn unread(&self) -> usize {
        self.list.iter().filter(|n| !n.read && self.here(n)).count()
    }

    /// One of this app's own (`notify`): a toast, and a line in the panel
    /// until dismissed. The same `id` replaces an earlier one.
    pub fn notify(&mut self, id: &str, kind: NoticeKind, title: String, body: Option<String>, ttl_ms: Option<u64>, action: Option<Act>) {
        self.list.retain(|n| n.id != id);
        let ttl = ttl_ms.map(Duration::from_millis);
        self.list.insert(0, Notice { id: id.to_string(), remote: None, kind, title, body, at_ms: now_ms(), ttl, toast: true, left: ttl, read: false, key: None, action });
    }

    /// Read what came, and ask again when a notice was heard (or a minute
    /// has gone by, as the web's `refetchInterval`).
    fn tick(&mut self, ctx: &Context) {
        while let Ok(Msg::List(list)) = self.rx.try_recv() {
            self.set_remote(list);
        }
        if self.stale || self.asked.is_none_or(|at| at.elapsed() >= Duration::from_secs(60)) {
            (self.stale, self.asked) = (false, Some(Instant::now()));
            let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                if let Ok(list) = client.notices() {
                    let _ = tx.send(Msg::List(list));
                    ctx.request_repaint();
                }
            });
        }
        // the toasts' timers run down, except under the pointer
        let now = Instant::now();
        let dt = self.last_frame.map_or(Duration::ZERO, |at| now - at);
        self.last_frame = Some(now);
        let hovered: Option<String> = ctx.data(|d| d.get_temp(Id::unique("notice-toast-hovered")));
        let mut ran_out = Vec::new();
        for n in &mut self.list {
            if n.toast
                && hovered.as_deref() != Some(n.id.as_str())
                && let Some(left) = &mut n.left
            {
                *left = left.saturating_sub(dt);
                if left.is_zero() {
                    ran_out.push(n.id.clone());
                }
            }
        }
        for id in ran_out {
            self.hide_toast(&id);
        }
        if self.list.iter().any(|n| n.toast && n.left.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    /// `setRemote`: the daemon's list replaces its notices here. A toast
    /// shows for an unread one whose time has not run out; one already
    /// taken off the screen stays off. A job's notice (unless it failed)
    /// and a site-setup one have no toast.
    fn set_remote(&mut self, list: Vec<NoticeInfo>) {
        let now = now_ms();
        let before: Vec<Notice> = self.list.iter().filter(|n| n.remote.is_some()).cloned().collect();
        let mut merged: Vec<Notice> = list
            .into_iter()
            .map(|n| {
                let old = before.iter().find(|o| o.remote == Some(n.id));
                let ttl = match n.ttl_ms {
                    None => Some(Duration::from_millis(15_000)),
                    Some(0) => None,
                    Some(ms) => Some(Duration::from_millis(ms)),
                };
                let live = ttl.is_none_or(|ttl| n.at_ms + ttl.as_millis() as u64 > now);
                let site = n.key.as_deref().is_some_and(|k| k.starts_with("site-setup:"));
                let quiet = (n.job.is_some() && n.kind != NoticeKind::Danger) || site;
                let toast = !quiet && old.map_or(!n.read && live, |o| o.toast && !n.read);
                let id = format!("r{}", n.id);
                let action = if site {
                    Some(Act::SiteSetup(id.clone()))
                } else {
                    n.job.map(|job| Act::OpenJob(job, crate::notices::plain(&n.title).split(" subscription ").next().and_then(|s| s.split(" download").next()).map_or_else(|| format!("job {job}"), str::to_string)))
                };
                Notice { id, remote: Some(n.id), kind: n.kind, title: n.title, body: n.body, at_ms: n.at_ms, ttl, toast, left: old.and_then(|o| o.left).or(ttl), read: n.read, key: n.key, action }
            })
            .collect();
        merged.extend(self.list.iter().filter(|n| n.remote.is_none()).cloned());
        merged.sort_by_key(|n| std::cmp::Reverse(n.at_ms));
        self.list = merged;
    }

    fn spawn(&self, work: impl FnOnce(&Client) + Send + 'static) {
        let client = self.client.clone();
        std::thread::spawn(move || work(&client));
    }

    /// `hideToast`: off the screen, still in the panel; the daemon's
    /// counts as read, so it does not come back.
    fn hide_toast(&mut self, id: &str) {
        if let Some(n) = self.list.iter_mut().find(|n| n.id == id && n.toast) {
            n.toast = false;
            if let Some(remote) = n.remote.filter(|_| !n.read) {
                n.read = true;
                self.spawn(move |c| drop(c.mark_notices_read(&[remote], false)));
            }
        }
    }

    fn mark_read(&mut self, id: &str) {
        if let Some(n) = self.list.iter_mut().find(|n| n.id == id) {
            (n.toast, n.read) = (false, true);
            if let Some(remote) = n.remote {
                self.spawn(move |c| drop(c.mark_notices_read(&[remote], false)));
            }
        }
    }

    fn dismiss(&mut self, id: &str) {
        if let Some(at) = self.list.iter().position(|n| n.id == id)
            && let Some(remote) = self.list.remove(at).remote
        {
            self.spawn(move |c| drop(c.delete_notice(remote)));
        }
    }

    fn clear_all(&mut self) {
        let nexus = self.nexus;
        let remote = !nexus && self.list.iter().any(|n| n.remote.is_some());
        self.list.retain(|n| n.is_nexus() != nexus);
        if remote {
            self.spawn(|c| drop(c.clear_notices()));
        }
    }

    fn mark_all_read(&mut self) {
        let nexus = self.nexus;
        let unread = !nexus && self.list.iter().any(|n| !n.read && n.remote.is_some());
        for n in self.list.iter_mut().filter(|n| n.is_nexus() == nexus) {
            n.read = true;
        }
        if unread {
            self.spawn(|c| drop(c.mark_notices_read(&[], true)));
        }
    }

    /// `clearToasts`: every toast off the screen at once.
    fn clear_toasts(&mut self) {
        let nexus = self.nexus;
        let ids: Vec<u64> = self.list.iter().filter(|n| n.toast && !n.read && n.is_nexus() == nexus).filter_map(|n| n.remote).collect();
        for n in self.list.iter_mut().filter(|n| n.is_nexus() == nexus) {
            if n.toast {
                n.toast = false;
                if n.remote.is_some() {
                    n.read = true;
                }
            }
        }
        if !ids.is_empty() {
            self.spawn(move |c| drop(c.mark_notices_read(&ids, false)));
        }
    }

    /// Run a notice's action; what the shell must do comes back.
    fn run(&mut self, act: &Act) -> Option<Press> {
        match act {
            Act::OpenJob(job, name) => Some(Press::OpenJob(*job, name.clone())),
            Act::OpenInbox => Some(Press::OpenInbox),
            Act::OpenGame(game) => Some(Press::OpenGame(*game)),
            Act::SiteSetup(id) => {
                self.site_setup = Some(id.clone());
                None
            }
        }
    }

    /// The bell was pressed: the panel opens or closes.
    pub fn toggle(&mut self) {
        self.panel = !self.panel;
    }

    pub fn panel_open(&self) -> bool {
        self.panel
    }

    /// Everything drawn above the pages: the bell's panel, the toasts
    /// (above the status bar, `bottom` being its top), and the site-setup
    /// dialog. Called once a frame after the bars.
    pub fn overlays(&mut self, ctx: &Context, bell: Option<Rect>, bottom: f32) -> Vec<Press> {
        self.tick(ctx);
        let mut pressed = Vec::new();
        if let Some(bell) = bell.filter(|_| self.panel) {
            self.panel(ctx, bell, &mut pressed);
        } else {
            self.panel = false;
        }
        self.toasts(ctx, bottom, &mut pressed);
        self.site_setup_dialog(ctx, &mut pressed);
        pressed
    }

    fn panel(&mut self, ctx: &Context, bell: Rect, pressed: &mut Vec<Press>) {
        let t = kit::tokens(ctx);
        if self.unread() > 0 {
            self.mark_all_read();
        }
        let screen = ctx.content_rect();
        let width = 380.0_f32.min(screen.width() - 24.0);
        let (mut dismiss, mut run, mut clear) = (None, None, false);
        let here: Vec<Notice> = self.list.iter().filter(|n| self.here(n)).map(Self::said).collect();
        let area = egui::Area::new(Id::unique("notice-panel")).order(Order::Foreground).pivot(egui::Align2::RIGHT_TOP).fixed_pos(pos2(bell.right(), bell.bottom() + 8.0)).show(ctx, |ui| {
            let shadow = ui.painter().add(egui::Shape::Noop);
            // an Area keeps to the size it had; this one may grow to 70% of the window
            ui.set_max_height(screen.height() * 0.7);
            let out = Frame::NONE.fill(t.card).stroke(Stroke::new(1.0, t.line_strong)).corner_radius(corner(14.0)).inner_margin(Margin::same(6)).show(ui, |ui| {
                ui.set_width(width - 12.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                // .panel-head
                Frame::NONE.inner_margin(Margin { left: 10, right: 10, top: 8, bottom: 6 }).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        kit::say(ui, "notifications", 13.0, BOLD, t.text);
                        if !here.is_empty() {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(Button::new("clear all").small().link()).clicked() {
                                    clear = true;
                                }
                            });
                        }
                    });
                });
                if here.is_empty() {
                    Frame::NONE.inner_margin(Margin::symmetric(12, 18)).show(ui, |ui| {
                        ui.vertical_centered(|ui| kit::say(ui, "nothing to see. new notices land here.", 13.0, REGULAR, t.muted));
                    });
                    return;
                }
                // the rows a fixed width: the scroll bar floats over their margin
                ScrollArea::vertical().id_salt("notice-list").auto_shrink([false, true]).max_height(screen.height() * 0.7 - 60.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for n in &here {
                        let (d, r) = notice_row(ui, n, &t, width - 12.0);
                        if d {
                            dismiss = Some(n.id.clone());
                        }
                        if r {
                            run = n.action.clone();
                        }
                    }
                });
            });
            ui.painter().set(shadow, paint::shadow_shape(out.response.rect, 14.0, t.shadow_pop));
        });
        if clear {
            self.clear_all();
        }
        if let Some(id) = dismiss {
            self.dismiss(&id);
        }
        if let Some(act) = run {
            self.panel = false;
            pressed.extend(self.run(&act));
        }
        let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !bell.contains(p)));
        if outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.panel = false;
        }
    }

    /// `.toasts`: up to five, newest on top, 360 wide, 20 from the right
    /// and just above the status bar; "dismiss all" under them while any
    /// stays until dismissed.
    fn toasts(&mut self, ctx: &Context, bottom: f32, pressed: &mut Vec<Press>) {
        let shown: Vec<Notice> = self.list.iter().filter(|n| n.toast && self.here(n)).take(5).map(Self::said).collect();
        let mut hovered = None;
        if shown.is_empty() {
            ctx.data_mut(|d| d.remove::<String>(Id::unique("notice-toast-hovered")));
            return;
        }
        let t = kit::tokens(ctx);
        let screen = ctx.content_rect();
        let width = 360.0_f32.min(screen.width() - 32.0);
        let permanent = shown.iter().any(|n| n.ttl.is_none());
        let (mut hide, mut run, mut clear) = (None, None, false);
        egui::Area::new(Id::unique("notice-toasts")).order(Order::Foreground).pivot(egui::Align2::RIGHT_BOTTOM).fixed_pos(pos2(screen.right() - 20.0, bottom - 8.0)).show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 8.0;
            for n in &shown {
                let border = match n.kind {
                    NoticeKind::Warn => tokens::mix(tokens::STATE_PAUSED, 0.55, t.line_strong),
                    NoticeKind::Danger => tokens::mix(t.danger, 0.55, t.line_strong),
                    NoticeKind::Success => tokens::mix(tokens::STATE_GOOD, 0.55, t.line_strong),
                    NoticeKind::Info => t.line_strong,
                };
                let shadow = ui.painter().add(egui::Shape::Noop);
                let out = Frame::NONE.fill(t.card).stroke(Stroke::new(1.0, border)).corner_radius(corner(RADIUS_SM)).inner_margin(Margin { left: 12, right: 12, top: 10, bottom: 12 }).show(ui, |ui| {
                    ui.set_width(width - 24.0);
                    ui.spacing_mut().item_spacing.y = 6.0;
                    // the buttons first, from the right; the title has what
                    // is left of the row, 8 clear of them (.toast-head's gap).
                    // The row is as tall as the buttons: a layout centred
                    // across takes all the height it is given, and the toast
                    // once stretched up the whole window.
                    let row = vec2(ui.available_width(), 30.0);
                    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                        ui.set_height(30.0);
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let cross = ui.add(Button::new("\u{d7}").small());
                        kit::tooltip(ui, &cross, "dismiss");
                        if cross.clicked() {
                            hide = Some(n.id.clone());
                        }
                        if let Some(act) = &n.action
                            && ui.add(Button::new(act.label()).small()).clicked()
                        {
                            (hide, run) = (Some(n.id.clone()), Some(act.clone()));
                        }
                        let title = rich(ui.ctx(), &n.title, 13.0, BOLD, t.text, &t, None);
                        // as tall as the buttons beside it, the title centred in it
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().max(0.0), title.size().y.max(30.0)), Sense::hover());
                        ui.painter().with_clip_rect(r).galley(pos2(r.left(), r.center().y - title.size().y / 2.0), title, t.text);
                    });
                    if let Some(body) = &n.body {
                        let g = rich(ui.ctx(), body, 13.0, REGULAR, t.text, &t, Some(width - 24.0));
                        let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                        ui.painter().galley(r.min, g, t.text);
                    }
                });
                let rect = out.response.rect;
                ui.painter().set(shadow, paint::shadow_shape(rect, RADIUS_SM, t.shadow_pop));
                if ui.rect_contains_pointer(rect) {
                    hovered = Some(n.id.clone());
                }
                // .toast-timer: 3 high along the bottom, running down, cut
                // to the toast's rounded corners (the web clips it so)
                if let (Some(ttl), Some(left)) = (n.ttl, n.left) {
                    let inner = rect.shrink(1.0);
                    let share = (left.as_secs_f32() / ttl.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
                    let strip = |x1: f32, fill: Color32| egui::Shape::convex_polygon(timer_strip(inner, RADIUS_SM - 1.0, 3.0, x1), fill, Stroke::NONE);
                    ui.painter().add(strip(inner.right(), t.card_soft));
                    ui.painter().add(strip(inner.left() + inner.width() * share, tokens::STATE_PAUSED));
                }
            }
            if permanent {
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    let all = ui.add(Button::new("dismiss all").small());
                    kit::tooltip(ui, &all, "take every finished toast off the screen; notices stay in the bell's panel");
                    if all.clicked() {
                        clear = true;
                    }
                });
            }
        });
        ctx.data_mut(|d| match &hovered {
            Some(id) => drop(d.insert_temp(Id::unique("notice-toast-hovered"), id.clone())),
            None => d.remove::<String>(Id::unique("notice-toast-hovered")),
        });
        if clear {
            self.clear_toasts();
        }
        if let Some(id) = hide {
            self.hide_toast(&id);
        }
        if let Some(act) = run {
            pressed.extend(self.run(&act));
        }
    }

    /// The daemon would not reach pixiv or fanbox (no exit in Japan, or no
    /// FlareSolverr): its notice as a dialog with what to do, shown while
    /// the notice is unread or when "how to fix" was pressed.
    fn site_setup_dialog(&mut self, ctx: &Context, pressed: &mut Vec<Press>) {
        let all = || self.list.iter().filter(|n| n.key.as_deref().is_some_and(|k| k.starts_with("site-setup:")));
        let Some(n) = all().find(|n| Some(&n.id) == self.site_setup.as_ref()).or_else(|| all().find(|n| !n.read)).cloned() else {
            self.site_setup = None;
            return;
        };
        let t = kit::tokens(ctx);
        let site = n.key.as_deref().unwrap_or_default().trim_start_matches("site-setup:").to_string();
        let title = plain(&n.title);
        let mut closed = false;
        let (choice, dismissed) = kit::dialog(ctx, Id::unique("site-setup"), 640.0, &title, |ui| {
            let mut choice = None;
            ui.spacing_mut().item_spacing.y = 8.0;
            let width = ui.available_width();
            if let Some(body) = &n.body {
                let g = rich(ui.ctx(), body, 13.5, REGULAR, t.text, &t, Some(width));
                let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                ui.painter().galley(r.min, g, t.text);
            }
            ScrollArea::vertical().id_salt("site-setup-body").max_height(ctx.content_rect().height() * 0.6).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for (head, lines) in site_setup_steps(&site) {
                    ui.add_space(4.0);
                    kit::say(ui, head, 14.0, BOLD, t.text);
                    for line in lines {
                        let g = rich(ui.ctx(), &line, 13.0, REGULAR, t.text_soft, &t, Some(width - 8.0));
                        let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                        ui.painter().galley(r.min, g, t.text_soft);
                    }
                }
            });
            ui.add_space(6.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if ui.add(Button::new("open settings").primary()).clicked() {
                    choice = Some(Press::OpenSettings);
                }
                if ui.add(Button::new("open subscriptions")).clicked() {
                    choice = Some(Press::OpenSubscriptions);
                }
                if ui.add(Button::new("close")).clicked() {
                    closed = true;
                }
            });
            choice
        });
        if choice.is_some() || closed || dismissed || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.mark_read(&n.id);
            self.site_setup = None;
            pressed.extend(choice);
        }
    }
}

/// The steps of `SiteSetupDialog`, in the notice markup.
fn site_setup_steps(site: &str) -> Vec<(&'static str, Vec<String>)> {
    vec![
        (
            "1. Make Hyrust come out in Japan",
            vec![
                format!("<muted>{site} serves accounts and files properly only to connections in Japan. Any one of these does it:</muted>"),
                "\u{2022} <b>A VPN app on this computer.</b> Connect it to a server in Japan. Everything on the computer then goes through Japan while it is on.".to_string(),
                "\u{2022} <b>Split tunnelling, if your VPN has it.</b> Add Hyrust to the apps that use the VPN (the program is <code>hyrustd.exe</code> in Hyrust's install folder) and leave the rest of the computer as it is. Some VPNs, Bitdefender VPN among them, also let you choose a location per app: set Hyrust's to Japan.".to_string(),
                "\u{2022} <b>A proxy that exits in Japan</b> (a VPN container such as gluetun on a server). In settings, add a network route with the proxy's address, the domains <code>pixiv.net</code>, <code>pximg.net</code> and <code>fanbox.cc</code>, and expected country <code>JP</code>. Only those sites then use it, and Hyrust checks the exit before every download.".to_string(),
            ],
        ),
        (
            "2. Set up FlareSolverr",
            vec![
                "<muted>These sites sit behind a browser check. FlareSolverr is a small free program that passes it for Hyrust. It must reach the internet the same way Hyrust does (the same VPN or proxy), or the site will not accept what it brings back.</muted>".to_string(),
                "\u{2022} <b>On this computer, with Docker Desktop:</b> <code>docker run -d --name flaresolverr -p 8191:8191 --restart unless-stopped ghcr.io/flaresolverr/flaresolverr:latest</code> then in settings set the FlareSolverr address to <code>http://127.0.0.1:8191</code>.".to_string(),
                format!("\u{2022} <b>On this computer, without Docker:</b> download the Windows build from FlareSolverr's releases page on GitHub (github.com/FlareSolverr/FlareSolverr/releases), unzip it and run <code>flaresolverr.exe</code>; the address is the same, <code>http://127.0.0.1:8191</code>. It has to be running whenever Hyrust downloads from {site}."),
                "\u{2022} <b>On a server or NAS:</b> run the same <code>docker run</code> line there and set the address to <code>http://&lt;the server's address&gt;:8191</code>. If Hyrust uses a proxy route for these sites, give the route its \"solver proxy\" in settings so FlareSolverr goes out through the same exit.".to_string(),
            ],
        ),
        (
            "3. Give Hyrust your login",
            vec![format!("<muted>{site} only answers a logged-in browser. Log in there in your browser, then send the login cookie to Hyrust with the Hyrust companion extension (Firefox, Brave, Opera GX and other Chromium browsers; its zips are on the releases page), or paste it under \"site cookies\" in settings.</muted>")],
        ),
        (
            "4. Start it again",
            vec![format!("<muted>Use \"test\" beside the FlareSolverr address in settings, then resume the subscription (or start the download again). Hyrust checks both again before it contacts {site}.</muted>")],
        ),
    ]
}

/// One line of the panel (`.notice`): the title in the kind's colour, the body,
/// when and the action, and a cross. Unread ones are tinted. Gives whether
/// the cross and the action were pressed.
fn notice_row(ui: &mut Ui, n: &Notice, t: &Tokens, width: f32) -> (bool, bool) {
    let (mut dismiss, mut run) = (false, false);
    let ground = ui.painter().add(egui::Shape::Noop);
    let out = Frame::NONE.inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(width - 20.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let colour = match n.kind {
                NoticeKind::Info => tokens::STATE_CHECKING,
                NoticeKind::Success => tokens::STATE_GOOD,
                NoticeKind::Warn => tokens::STATE_PAUSED,
                NoticeKind::Danger => t.danger,
            };
            let title = kit::paint::lerp(t.text, colour, 0.7);
            let main = (ui.available_width() - 40.0).max(60.0);
            ui.vertical(|ui| {
                ui.set_width(main);
                ui.spacing_mut().item_spacing.y = 2.0;
                for (text, size, weight, colour) in [(Some(n.title.as_str()), 13.0, BOLD, title), (n.body.as_deref(), 12.5, REGULAR, t.text_soft)] {
                    if let Some(text) = text {
                        let g = rich(ui.ctx(), text, size, weight, colour, t, Some(main));
                        let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                        ui.painter().galley(r.min, g, colour);
                    }
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    kit::say(ui, &ago(n.at_ms), 11.0, REGULAR, t.muted);
                    if let Some(act) = &n.action {
                        kit::say(ui, " \u{b7} ", 11.0, REGULAR, t.muted);
                        let g = text::line(ui.ctx(), act.label(), 11.0, SEMIBOLD, t.accent, text::NORMAL);
                        let (r, press) = ui.allocate_exact_size(g.size(), Sense::click());
                        ui.painter().galley(r.min, g, t.accent);
                        if press.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            run = true;
                        }
                    }
                });
            });
            let cross = ui.add(Button::new("\u{d7}").small());
            kit::tooltip(ui, &cross, "dismiss");
            dismiss = cross.clicked();
        });
    });
    let rect = out.response.rect;
    let fill = if !n.read {
        t.accent_soft
    } else if ui.rect_contains_pointer(rect) {
        t.card_soft
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().set(ground, egui::epaint::RectShape::filled(rect, corner(10.0), fill));
    (dismiss, run)
}

// ---- the notice markup (`RichText.tsx`) ----

const TAGS: [&str; 15] = ["b", "i", "u", "s", "code", "small", "muted", "good", "warn", "bad", "info", "accent", "tag", "c", "br"];

#[derive(Debug, PartialEq)]
enum Node {
    Text(String),
    Tag { tag: String, arg: Option<String>, kids: Vec<Node> },
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// `parseMarkup`: the known tags nest; anything else is text, and so is a
/// closing tag with nothing open to close.
fn parse(text: &str) -> Vec<Node> {
    // the stack of open tags: (tag, arg, children)
    let mut stack: Vec<(String, Option<String>, Vec<Node>)> = vec![(String::new(), None, Vec::new())];
    let (mut last, mut at) = (0, 0);
    let bytes = text.as_bytes();
    while let Some(open) = text[at..].find('<').map(|i| at + i) {
        at = open + 1;
        let Some(close) = text[open + 1..].find(['<', '>']).map(|i| open + 1 + i).filter(|&i| bytes[i] == b'>') else { continue };
        let inner = &text[open + 1..close];
        let (closing, inner) = inner.strip_prefix('/').map_or((false, inner), |rest| (true, rest));
        let (name, arg) = match inner.split_once('=') {
            Some((name, arg)) => (name, Some(arg.to_string())),
            None => (inner, None),
        };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase()) || !TAGS.contains(&name) || closing && arg.is_some() {
            continue;
        }
        if open > last {
            stack.last_mut().expect("root").2.push(Node::Text(unescape(&text[last..open])));
        }
        last = close + 1;
        at = last;
        if name == "br" {
            stack.last_mut().expect("root").2.push(Node::Tag { tag: "br".into(), arg: None, kids: Vec::new() });
        } else if closing {
            match stack.iter().rposition(|(tag, ..)| tag == name).filter(|&i| i > 0) {
                Some(i) => {
                    while stack.len() > i {
                        let (tag, arg, kids) = stack.pop().expect("open");
                        stack.last_mut().expect("root").2.push(Node::Tag { tag, arg, kids });
                    }
                }
                None => stack.last_mut().expect("root").2.push(Node::Text(text[open..=close].to_string())),
            }
        } else {
            stack.push((name.to_string(), arg, Vec::new()));
        }
    }
    if last < text.len() {
        stack.last_mut().expect("root").2.push(Node::Text(unescape(&text[last..])));
    }
    // anything left open ends with the text
    while stack.len() > 1 {
        let (tag, arg, kids) = stack.pop().expect("open");
        stack.last_mut().expect("root").2.push(Node::Tag { tag, arg, kids });
    }
    stack.pop().map(|(.., kids)| kids).unwrap_or_default()
}

/// The text alone (`plainText`), for titles.
pub fn plain(text: &str) -> String {
    fn walk(nodes: &[Node], out: &mut String) {
        for n in nodes {
            match n {
                Node::Text(s) => out.push_str(s),
                Node::Tag { tag, .. } if tag == "br" => out.push(' '),
                Node::Tag { kids, .. } => walk(kids, out),
            }
        }
    }
    let mut out = String::new();
    walk(&parse(text), &mut out);
    out
}

fn hex(s: &str) -> Option<Color32> {
    let h = s.strip_prefix('#')?;
    if !h.is_ascii() {
        return None;
    }
    let n = |i: usize, w: usize| u8::from_str_radix(&h[i..i + w], 16).ok().map(|v| if w == 1 { v * 17 } else { v });
    match h.len() {
        3 | 4 => Some(Color32::from_rgba_unmultiplied(n(0, 1)?, n(1, 1)?, n(2, 1)?, if h.len() == 4 { n(3, 1)? } else { 255 })),
        6 | 8 => Some(Color32::from_rgba_unmultiplied(n(0, 2)?, n(2, 2)?, n(4, 2)?, if h.len() == 8 { n(6, 2)? } else { 255 })),
        _ => None,
    }
}

fn tone(name: &str, t: &Tokens) -> Option<Color32> {
    Some(match name {
        "good" => tokens::STATE_GOOD,
        "warn" => tokens::STATE_PAUSED,
        "bad" => tokens::STATE_DEAD,
        "info" => tokens::STATE_CHECKING,
        "accent" => t.accent,
        "muted" => t.muted,
        _ => return None,
    })
}

#[derive(Clone)]
struct Style {
    size: f32,
    weight: f32,
    colour: Color32,
    italics: bool,
    underline: bool,
    strike: bool,
    mono: bool,
    ground: Color32,
}

/// Text in the notice markup, laid out (wrapped at `width` if given).
pub fn rich(ctx: &Context, text: &str, size: f32, weight: f32, colour: Color32, t: &Tokens, width: Option<f32>) -> Arc<Galley> {
    fn walk(nodes: &[Node], style: &Style, t: &Tokens, job: &mut LayoutJob) {
        for n in nodes {
            match n {
                Node::Text(s) => {
                    let font = if style.mono { text::mono_font(style.size, style.weight >= 600.0) } else { FontId::new(style.size, FontFamily::Proportional) };
                    let stroke = |on: bool| if on { Stroke::new(1.0, style.colour) } else { Stroke::NONE };
                    let format = TextFormat {
                        font_id: font,
                        line_height: Some(style.size * 1.4),
                        color: style.colour,
                        italics: style.italics,
                        underline: stroke(style.underline),
                        strikethrough: stroke(style.strike),
                        background: style.ground,
                        coords: egui::epaint::text::VariationCoords::new([(b"wght", style.weight), (b"opsz", 14.0)]),
                        ..TextFormat::default()
                    };
                    job.append(s, 0.0, format);
                }
                Node::Tag { tag, arg, kids } => {
                    let mut s = style.clone();
                    match tag.as_str() {
                        "br" => {
                            job.append("\n", 0.0, TextFormat { font_id: FontId::new(style.size, FontFamily::Proportional), ..TextFormat::default() });
                            continue;
                        }
                        "b" => s.weight = BOLD,
                        "i" => s.italics = true,
                        "u" => s.underline = true,
                        "s" => s.strike = true,
                        "small" => s.size *= 0.88,
                        "code" => (s.mono, s.size) = (true, s.size * 0.92),
                        "tag" => s.ground = tokens::mix(t.accent, 0.16, t.card),
                        "c" => s.colour = arg.as_deref().map(str::trim).and_then(|a| hex(a).or_else(|| tone(a, t))).unwrap_or(s.colour),
                        "muted" => s.colour = t.muted,
                        tone_name => {
                            if let Some(c) = tone(tone_name, t) {
                                (s.colour, s.weight) = (c, s.weight.max(SEMIBOLD));
                            }
                        }
                    }
                    walk(kids, &s, t, job);
                }
            }
        }
    }
    let mut job = LayoutJob::default();
    if let Some(width) = width {
        job.wrap.max_width = width;
    }
    let style = Style { size, weight, colour, italics: false, underline: false, strike: false, mono: false, ground: Color32::TRANSPARENT };
    walk(&parse(text), &style, t, &mut job);
    ctx.fonts_mut(|f| f.layout_job(job))
}

/// `.bell`: a round button with the bell and the unread count; a press
/// opens the panel under it (and marks everything read).
pub fn bell(ui: &mut Ui, unread: usize, open: bool, height: f32) -> egui::Response {
    use crate::kit::chrome::{BoxFill, NotchCount, notched_box};
    let t = kit::tokens(ui.ctx());
    // Match the file and inbox cards. The top-right corner curves around
    // the unread count using the same measurements as the web bell.
    let count = (unread > 0).then(|| NotchCount::new(ui.ctx(), &if unread > 99 { "99+".to_string() } else { unread.to_string() }));
    let (rect, response) = ui.allocate_exact_size(vec2((height + 8.0).max(60.0), height), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(response.id, response.hovered() || open, 0.12);
    let fill = tokens::mix(t.card_hover, hover, t.card);
    let line = Stroke::new(1.0, if open { t.line_strong } else { t.line });
    let painter = ui.painter();
    // A rectangular shadow would show in the gap around the badge.
    if count.is_none() {
        paint::shadow(painter, rect, 12.0, t.shadow[1]);
        paint::shadow(painter, rect, 12.0, t.shadow[0]);
    }
    notched_box(painter, rect, 12.0, BoxFill::Solid(fill), line, count.as_ref());
    icon::paint(painter, &icon::BELL, rect.center(), t.text);
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !open {
        kit::tooltip(ui, &response, &if unread > 0 { format!("notifications ({unread} unread)") } else { "notifications".to_string() });
    }
    response
}

/// The outline of the strip `high` tall along the bottom of `inner` (a
/// box with corners of `radius`), from its left edge to `x1`, inside the
/// rounded corners: where the strip runs into a corner it follows the
/// curve instead of poking out past it.
fn timer_strip(inner: Rect, radius: f32, high: f32, x1: f32) -> Vec<egui::Pos2> {
    const STEPS: usize = 8;
    let bottom = inner.bottom();
    // how far in the box's edge is at height y, near a bottom corner
    let inset = |y: f32| {
        let dy = y - (bottom - radius);
        if dy <= 0.0 { 0.0 } else { radius - (radius * radius - dy * dy).max(0.0).sqrt() }
    };
    let (mut right, mut left) = (Vec::new(), Vec::new());
    for i in 0..=STEPS {
        let y = bottom - high + high * i as f32 / STEPS as f32;
        let d = inset(y);
        let (a, b) = (inner.left() + d, x1.min(inner.right() - d));
        if b > a {
            right.push(pos2(b, y));
            left.push(pos2(a, y));
        }
    }
    left.reverse();
    right.extend(left);
    right
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_markup_is_read_as_the_web_reads_it() {
        assert_eq!(plain("<b>3</b> files <good>in</good>"), "3 files in");
        // unknown tags and stray closers are text; entities are unescaped
        assert_eq!(plain("a <x>b</x> </b> &lt;c&gt;"), "a <x>b</x> </b> <c>");
        // a colour takes an argument; nesting closes inner tags too
        let nodes = parse("<c=#2fa36b>x<b>y</c>z");
        assert_eq!(nodes.len(), 2);
        assert!(matches!(&nodes[0], Node::Tag { tag, arg: Some(a), kids } if tag == "c" && a == "#2fa36b" && kids.len() == 2));
        assert_eq!(nodes[1], Node::Text("z".into()));
        assert_eq!(hex("#fff"), Some(Color32::WHITE));
        assert_eq!(hex("#🔥"), None);
        assert_eq!(plain("a<br>b"), "a b");
    }

    #[test]
    fn ago_reads_as_the_web_does() {
        assert_eq!(ago(now_ms()), "just now");
        assert_eq!(ago(now_ms() - 5 * 60_000), "5 min ago");
        assert_eq!(ago(now_ms() - 3 * 3_600_000), "3 h ago");
    }

    #[test]
    fn the_timer_stays_inside_the_rounded_corners() {
        let inner = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(300.0, 80.0));
        let r = 11.0;
        for x1 in [0.5, 5.0, 150.0, 298.0, 300.0] {
            for p in super::timer_strip(inner, r, 3.0, x1) {
                assert!(p.x <= x1 + 1e-3 && p.y >= 77.0 - 1e-3 && p.y <= 80.0 + 1e-3, "{p:?}");
                // inside the corner circles
                for cx in [r, 300.0 - r] {
                    let (dx, dy) = (p.x - cx, p.y - (80.0 - r));
                    let in_corner = (cx < 150.0 && p.x < cx) || (cx > 150.0 && p.x > cx);
                    if in_corner && dy > 0.0 {
                        assert!(dx * dx + dy * dy <= r * r + 1e-2, "{p:?} pokes out of the corner");
                    }
                }
            }
        }
        assert!(super::timer_strip(inner, r, 3.0, 0.5).is_empty(), "nothing left: nothing drawn");
    }

    /// The bell at 1, 10, 45 and 99+ unread, side by side, to
    /// `HYRUST_BELL_FRAMES/bell.png`, for looking at its glow.
    #[test]
    #[ignore]
    fn bell_glow_frames() {
        let Some(dir) = std::env::var_os("HYRUST_BELL_FRAMES") else { return };
        let (w, h) = (110u32, 90u32);
        let counts = [1usize, 10, 45, 150];
        let mut img = image::RgbaImage::new(w * counts.len() as u32, h);
        for (k, unread) in counts.into_iter().enumerate() {
            let ctx = egui::Context::default();
            kit::Tokens::new(kit::Mode::Dark, kit::Accent::Rose).apply(&ctx);
            let bg = kit::tokens(&ctx).canvas;
            let mut part = image::RgbaImage::from_pixel(w, h, image::Rgba(bg.to_array()));
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(w as f32, h as f32))), ..Default::default() };
            let mut full = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().frame(egui::Frame::NONE.fill(bg).inner_margin(24.0)).show(ui, |ui| {
                    bell(ui, unread, false, 44.0);
                });
            });
            full.textures_delta.clear();
            kit::page::raster(&mut part, 0, h, ctx.tessellate(full.shapes, 1.0));
            image::imageops::replace(&mut img, &part, (k as u32 * w) as i64, 0);
        }
        img.save(std::path::Path::new(&dir).join("bell.png")).unwrap();
    }
}
