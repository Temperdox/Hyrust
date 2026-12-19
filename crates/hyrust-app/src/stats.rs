//! The management view's statistics page (`StatsPage.tsx`,
//! `StatusPanel.tsx`, `LineChart.tsx`): what the daemon is doing right
//! now at the side, and the library as a dashboard beside it: big
//! numbers, line charts of what happened over time, and the breakdowns
//! by type, domain and storage. It counts all the library holds: the
//! files, Nexus's games and Vellum's stories (`LibraryActivity::content`).
//! Everything is painted here; the numbers come from `/stats`,
//! `/stats/activity` and `/status`.

use std::collections::HashSet;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Context, Layout, Mesh, Rect, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{ContentGrowth, DaemonStatus, LibraryActivity, LibraryStats, NameCount};
use hyrust_client::Client;

use crate::kit::paint::{self, corner};
use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::{RADIUS, Tokens};
use crate::kit::{self};
use crate::search::commas;

const DAY_MS: u64 = 86_400_000;
const GAP: f32 = 16.0;
const RANGES: [(u32, &str); 3] = [(30, "30 days"), (90, "90 days"), (365, "year")];

enum Msg {
    Stats(Result<LibraryStats, String>),
    /// Boxed: it is far larger than the others.
    Activity(Box<Result<LibraryActivity, String>>),
    Status(Result<DaemonStatus, String>),
}

pub struct StatsPage {
    client: Client,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    stats: Option<Result<LibraryStats, String>>,
    activity: Option<Result<LibraryActivity, String>>,
    status: Option<Result<DaemonStatus, String>>,
    asked: [Option<Instant>; 3],
    /// Which of [`RANGES`] the activity chart shows.
    range: usize,
    /// The series switched off, by their key.
    hidden: HashSet<&'static str>,
    /// The file-type slice under the pointer, shared by the donut and its legend.
    hot: Option<usize>,
    /// When the page was opened: the numbers count up from then.
    opened: Instant,
}

impl StatsPage {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        ctx.request_repaint();
        Self { client, tx, rx, stats: None, activity: None, status: None, asked: [None; 3], range: 1, hidden: HashSet::from(["tags", "month"]), hot: None, opened: Instant::now() }
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&client));
            ctx.request_repaint();
        });
    }

    pub fn status(&self) -> String {
        match &self.stats {
            Some(Ok(s)) => format!("statistics: {} files", commas(s.files)),
            _ => "statistics".to_string(),
        }
    }

    /// The library changed: ask for the numbers again now.
    pub fn nudge(&mut self) {
        self.asked[0] = None;
        self.asked[1] = None;
    }

    fn refresh(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Stats(s) => self.stats = Some(s),
                Msg::Activity(a) => self.activity = Some(*a),
                Msg::Status(s) => self.status = Some(s),
            }
        }
        let every = [Duration::from_secs(120), Duration::from_secs(60), Duration::from_secs(5)];
        for (i, wait) in every.into_iter().enumerate() {
            if self.asked[i].is_none_or(|at| at.elapsed() >= wait) {
                self.asked[i] = Some(Instant::now());
                match i {
                    0 => self.run(ctx, |c| Msg::Stats(c.stats().map_err(|e| e.to_string()))),
                    1 => self.run(ctx, |c| Msg::Activity(Box::new(c.activity(365).map_err(|e| e.to_string())))),
                    _ => self.run(ctx, |c| Msg::Status(c.status().map_err(|e| e.to_string()))),
                }
            }
        }
        ctx.request_repaint_after(Duration::from_secs(5));
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        self.refresh(ui.ctx());
        let t = kit::tokens(ui.ctx());
        // `.stats-page`: padding 6px 24px 8px; the daemon at the side, 420 wide
        let inner = Rect::from_min_max(space.min + vec2(24.0, 6.0), space.max - vec2(24.0, 8.0));
        let wide = inner.width() >= 1100.0;
        let main = if wide {
            let side = Rect::from_min_max(inner.min, pos2(inner.left() + 420.0, inner.bottom()));
            ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
                kit::scroll::page(ui, "stats-side", |ui| {
                    ui.add_space(12.0);
                    ui.spacing_mut().item_spacing.y = 12.0;
                    self.daemon(ui, &t);
                });
            });
            Rect::from_min_max(pos2(side.right() + GAP, inner.top()), inner.max)
        } else {
            inner
        };
        ui.scope_builder(UiBuilder::new().max_rect(main), |ui| {
            kit::scroll::page(ui, "stats-main", |ui| {
                ui.add_space(12.0);
                ui.spacing_mut().item_spacing.y = GAP;
                if !wide {
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 12.0;
                        self.daemon(ui, &t);
                    });
                }
                match self.stats.clone() {
                    None => drop(kit::say(ui, "loading statistics\u{2026}", 13.0, REGULAR, t.muted)),
                    Some(Err(e)) => drop(kit::say(ui, &format!("could not load statistics: {e}"), 13.0, REGULAR, t.danger)),
                    Some(Ok(s)) => self.library(ui, &s, &t),
                }
                ui.add_space(48.0);
            });
        });
    }

    // ------------------------------------------------------------ the daemon

    /// `StatusPanel`: what the daemon is doing right now.
    fn daemon(&self, ui: &mut Ui, t: &Tokens) {
        let s = self.status.as_ref().and_then(|s| s.as_ref().ok());
        kit::card(ui, 14.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                kit::say(ui, "daemon", 14.0, BOLD, t.text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| light(ui, s.is_some(), ["up", "down"]));
            });
            match s {
                None => drop(kit::say(ui, if matches!(self.status, Some(Err(_))) { "status needs a newer daemon" } else { "reading\u{2026}" }, 12.5, REGULAR, t.muted)),
                Some(s) => {
                    pair(ui, "version", &s.version, false, t);
                    pair(ui, "up for", &uptime(s.uptime_secs), false, t);
                    pair(ui, "jobs", &format!("{} running \u{b7} {} queued \u{b7} {} workers", s.jobs_running, s.jobs_queued, s.job_workers), false, t);
                    pair(ui, "store", &format!("{} \u{b7} schema {}", bytes(s.store_bytes), s.schema_version), false, t);
                }
            }
        });
        let Some(s) = s else { return };
        kit::card(ui, 14.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            kit::say(ui, "apis", 14.0, BOLD, t.text);
            for api in &s.apis {
                egui::Frame::NONE.fill(t.card_soft).corner_radius(corner(10.0)).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        kit::say(ui, &api.name, 13.0, BOLD, t.text);
                        let bind = api.bind.clone().unwrap_or_default();
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            light(ui, api.active, ["on", "off"]);
                            kit::say(ui, &bind, 12.0, REGULAR, t.muted);
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (n, what, warn) in [(api.requests_last_minute, "last minute", false), (api.requests, "total", false), (api.errors, "errors", api.errors > 0)] {
                            let ink = if warn { t.danger } else { t.text };
                            kit::say(ui, &commas(n), 12.0, BOLD, ink);
                            kit::say(ui, what, 12.0, REGULAR, if warn { t.danger } else { t.muted });
                            ui.add_space(10.0);
                        }
                    });
                });
            }
        });
        kit::card(ui, 14.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            kit::say(ui, "clients", 14.0, BOLD, t.text);
            pair(ui, "live streams", &s.event_streams.to_string(), false, t);
            pair(ui, "keys active (5 min)", &format!("{} of {}", s.keys_active, s.keys_total), false, t);
            pair(ui, "hydrus sessions", &s.compat_sessions.to_string(), false, t);
        });
        kit::card(ui, 14.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            kit::say(ui, "network", 14.0, BOLD, t.text);
            pair(ui, "downloaded", &bytes(s.net_bytes_in), false, t);
            let flying = if s.net_in_flight > 0 { format!(" \u{b7} {} in flight", s.net_in_flight) } else { String::new() };
            pair(ui, "requests", &format!("{}{flying}", commas(s.net_requests)), false, t);
            pair(ui, "failed", &commas(s.net_errors), s.net_errors > 0, t);
            pair(ui, "routes", &if s.routes.is_empty() { "direct only".to_string() } else { s.routes.join(", ") }, false, t);
            pair(ui, "solver", if s.solver_configured { "configured" } else { "none" }, false, t);
        });
    }

    // ----------------------------------------------------------- the library

    fn library(&mut self, ui: &mut Ui, s: &LibraryStats, t: &Tokens) {
        let a = self.activity.clone().and_then(Result::ok);
        let a = a.as_ref();
        let trash = s.domains.iter().find(|d| d.service.kind == "Trash").map_or(0, |d| d.files);
        let my_files = s.domains.iter().find(|d| d.service.name == "my files").map_or(s.files, |d| d.files);
        let forgotten = s.known_files.saturating_sub(s.files);
        // counting up from nothing over the first second
        let k = (self.opened.elapsed().as_secs_f32() / 1.1).min(1.0);
        let eased = 1.0 - (1.0 - k).powi(3);
        if k < 1.0 {
            ui.ctx().request_repaint();
        }
        let count = |n: u64| commas((n as f64 * f64::from(eased)).round() as u64);

        // `.stats-row`: as many across as fit at 180 or more
        let mut total = format!("{} kept \u{b7} {} in trash", commas(s.files), commas(trash));
        if forgotten > 0 {
            total.push_str(&format!(" \u{b7} {} deleted", commas(forgotten)));
        }
        let content = a.and_then(|a| a.content.as_ref());
        // what is waited for, and what a daemon from before games and stories were counted cannot say
        let without = |waiting: &str| if a.is_some() { "needs a newer daemon".to_string() } else { waiting.to_string() };
        let game_bytes = content.map_or(0, |c| c.games.archive_bytes + c.games.folder_bytes);
        let numbers: [(&str, String, String); 8] = [
            ("total imported", count(s.known_files), total),
            ("in inbox", count(s.inbox), format!("{} of kept files", pct(s.inbox, s.files))),
            ("archived", count(s.archive), format!("{} of kept files", pct(s.archive, s.files))),
            ("tags", count(s.tags), format!("{} mapping events", commas(s.mapping_events))),
            ("urls", count(s.urls), format!("{} perceptual hashes", commas(s.phashes))),
            ("games", content.map_or("\u{2026}".to_string(), |c| count(c.games.games)), content.map_or_else(|| without("counting"), |c| format!("{} installed \u{b7} {} kept on the server", commas(c.games.installed), commas(c.games.kept)))),
            ("stories", content.map_or("\u{2026}".to_string(), |c| count(c.stories.stories)), content.map_or_else(|| without("counting"), |c| format!("{} chapters \u{b7} {} words", commas(c.stories.chapters), compact_count(c.stories.words)))),
            (
                "storage",
                a.map_or("\u{2026}".to_string(), |a| bytes(a.bytes_total + game_bytes)),
                a.map_or("measuring".to_string(), |a| if game_bytes > 0 { format!("files {} \u{b7} games {}", bytes(a.bytes_total), bytes(game_bytes)) } else { format!("largest file {}", bytes(a.largest_file_bytes)) }),
            ),
        ];
        let width = ui.available_width();
        // as many across as fit, in rows of the same length (eight: 8, 4 and 4, 3 3 and 2, ...)
        let fit = (((width + GAP) / (180.0 + GAP)).floor() as usize).clamp(1, numbers.len());
        let across = numbers.len().div_ceil(numbers.len().div_ceil(fit));
        let cell = (width - GAP * (across - 1) as f32) / across as f32;
        for row in numbers.chunks(across) {
            let (rect, _) = ui.allocate_exact_size(vec2(width, 100.0), Sense::hover());
            for (i, (label, number, sub)) in row.iter().enumerate() {
                let r = Rect::from_min_size(pos2(rect.left() + (cell + GAP) * i as f32, rect.top()), vec2(cell, 100.0));
                card_ground(ui, r, t);
                let p = ui.painter().with_clip_rect(r.shrink2(vec2(18.0, 0.0)));
                let g = text::spaced(ui.ctx(), &label.to_uppercase(), 12.0, SEMIBOLD, t.muted, 1.3, 0.72);
                p.galley(r.min + vec2(18.0, 16.0), g, t.muted);
                let g = text::spaced(ui.ctx(), number, 30.0, 800.0, t.text, 1.2, -0.6);
                p.galley(r.min + vec2(18.0, 33.0), g, t.text);
                let g = text::line(ui.ctx(), sub, 12.0, REGULAR, t.muted, 1.3);
                p.galley(r.min + vec2(18.0, 71.0), g, t.muted);
            }
        }

        // `.stats-grid`: twelve columns; a third is a half and two thirds
        // are the whole in a window 1400 or narrower
        let narrow = ui.ctx().content_rect().width() <= 1400.0;
        let (third, two) = if narrow { (6, 12) } else { (4, 8) };
        let cards: [(usize, f32, Card); 14] = [
            (two, 340.0, Card::Activity),
            (third, 340.0, Card::Imports),
            (6, 300.0, Card::Growth),
            (6, 300.0, Card::Storage),
            (third, 250.0, Card::Types),
            (third, 250.0, Card::Inbox),
            (third, 250.0, Card::Domains),
            (6, 350.0, Card::Formats),
            (6, 350.0, Card::Collection),
            (6, 270.0, Card::Games),
            (6, 270.0, Card::Stories),
            (third, 250.0, Card::Engines),
            (third, 250.0, Card::Sites),
            (third, 250.0, Card::Ratings),
        ];
        let column = (width - GAP * 11.0) / 12.0;
        let mut at = 0;
        while at < cards.len() {
            // the cards that fit across, as tall as the tallest of them
            let (mut used, mut end) = (0, at);
            while end < cards.len() && used + cards[end].0 <= 12 {
                used += cards[end].0;
                end += 1;
            }
            let end = end.max(at + 1);
            let tall = cards[at..end].iter().map(|c| c.1).fold(0.0, f32::max);
            let (row, _) = ui.allocate_exact_size(vec2(width, tall), Sense::hover());
            let mut x = row.left();
            for (span, _, which) in &cards[at..end] {
                let w = column * *span as f32 + GAP * (*span - 1) as f32;
                let rect = Rect::from_min_size(pos2(x, row.top()), vec2(w, tall));
                x += w + GAP;
                card_ground(ui, rect, t);
                let inside = Rect::from_min_max(rect.min + vec2(18.0, 16.0), rect.max - vec2(18.0, 18.0));
                // a child that is not allocated in the page: one that is would
                // pull the page's place back up to where the card's words end
                let mut card = ui.new_child(UiBuilder::new().max_rect(inside).layout(Layout::top_down(Align::Min)));
                card.set_clip_rect(rect.intersect(ui.clip_rect()));
                card.spacing_mut().item_spacing.y = 0.0;
                self.card(&mut card, *which, s, a, my_files, t);
            }
            at = end;
        }
    }

    fn card(&mut self, ui: &mut Ui, which: Card, s: &LibraryStats, a: Option<&LibraryActivity>, my_files: u64, t: &Tokens) {
        let loading = |ui: &mut Ui, this: &Self| drop(kit::say(ui, if matches!(this.activity, Some(Err(_))) { "activity needs a newer daemon" } else { "loading\u{2026}" }, 13.0, REGULAR, t.muted));
        let head = |ui: &mut Ui, title: &str| {
            kit::say(ui, title, 14.0, BOLD, t.text);
            ui.add_space(12.0);
        };
        let content = a.and_then(|a| a.content.as_ref());
        // a card of games or stories with nothing to show yet: still loading, or a daemon from before they were counted
        let no_content = |ui: &mut Ui, this: &Self| if a.is_some() { drop(kit::say(ui, "games and stories need a newer daemon", 13.0, REGULAR, t.muted)) } else { loading(ui, this) };
        let game_bytes = content.map_or(0, |c| c.games.archive_bytes + c.games.folder_bytes);
        match which {
            Card::Activity => {
                ui.horizontal(|ui| {
                    kit::say(ui, "activity", 14.0, BOLD, t.text);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for (i, (_, name)) in RANGES.iter().enumerate().rev() {
                            if chip(ui, name, self.range == i, t.accent, t) {
                                self.range = i;
                            }
                        }
                    });
                });
                ui.add_space(8.0);
                let Some(a) = a else { return loading(ui, self) };
                let n = (RANGES[self.range].0 as usize).min(a.days as usize);
                let start = (a.days as usize).saturating_sub(n);
                let pick = |name: &str| a.daily.iter().find(|d| d.name == name).map(|d| d.values.iter().skip(start).copied().collect::<Vec<u64>>()).unwrap_or_default();
                let mut series = vec![
                    Series { key: "imported", label: "imported", color: palette(0, t), values: pick("imported") },
                    Series { key: "trashed", label: "trashed", color: palette(1, t), values: pick("trashed") },
                    Series { key: "purged", label: "purged", color: palette(4, t), values: pick("purged") },
                    Series { key: "tags", label: "tag changes", color: palette(2, t), values: pick("tag_events") },
                    Series { key: "games", label: "games added", color: palette(3, t), values: pick("games_added") },
                    Series { key: "stories", label: "stories added", color: palette(5, t), values: pick("stories_added") },
                ];
                // a daemon from before games and stories were counted has no such days
                series.retain(|s| !s.values.is_empty());
                line_chart(ui, &series, &mut self.hidden, a.from_ms + start as u64 * a.bucket_ms, a.bucket_ms as f64, false, t);
            }
            Card::Imports => {
                head(ui, "imports");
                let imported = a.and_then(|a| a.daily.iter().find(|d| d.name == "imported")).map(|d| &d.values);
                let items: Vec<(String, Option<u64>)> = [("today", 1usize), ("7 days", 7), ("30 days", 30), ("90 days", 90), ("1 year", 365)]
                    .iter()
                    .map(|(label, days)| ((*label).to_string(), imported.map(|v| v.iter().skip(v.len().saturating_sub(*days)).sum())))
                    .collect();
                bars(ui, &items, palette(1, t), None, t);
            }
            Card::Growth => {
                head(ui, "library growth");
                match a {
                    Some(a) if !a.growth.is_empty() || content.is_some_and(|c| !c.growth.is_empty()) => {
                        // the months the files' line has; without files, those of the games and stories
                        let grown: &[ContentGrowth] = content.map_or(&[], |c| &c.growth);
                        let months: Vec<u64> = if a.growth.is_empty() { grown.iter().map(|g| g.month_ms).collect() } else { a.growth.iter().map(|g| g.month_ms).collect() };
                        let step = if months.len() < 2 { 30.0 * DAY_MS as f64 } else { (months[months.len() - 1] - months[0]) as f64 / (months.len() - 1) as f64 };
                        // how many games or stories there were by each of those months
                        let by = |pick: fn(&ContentGrowth) -> u64| -> Vec<u64> { months.iter().map(|m| grown.iter().rev().find(|g| g.month_ms <= *m).map_or(0, pick)).collect() };
                        let mut series = vec![
                            Series { key: "size", label: "files in library", color: palette(0, t), values: a.growth.iter().map(|g| g.cumulative).collect() },
                            Series { key: "month", label: "imported per month", color: palette(2, t), values: a.growth.iter().map(|g| g.imported).collect() },
                        ];
                        series.retain(|s| !s.values.is_empty());
                        if content.is_some_and(|c| c.games.games > 0) {
                            series.push(Series { key: "games-there", label: "games", color: palette(3, t), values: by(|g| g.games) });
                        }
                        if content.is_some_and(|c| c.stories.stories > 0) {
                            series.push(Series { key: "stories-there", label: "stories", color: palette(5, t), values: by(|g| g.stories) });
                        }
                        line_chart(ui, &series, &mut self.hidden, months[0], step, true, t);
                    }
                    Some(_) => drop(kit::say(ui, "no imports yet", 13.0, REGULAR, t.muted)),
                    None => loading(ui, self),
                }
            }
            Card::Storage => {
                head(ui, "storage");
                let Some(a) = a else { return loading(ui, self) };
                // the files by kind, and the games kept on the server (archives and unpacked folders); a story is words in the library's own store
                let total = a.bytes_total + game_bytes;
                let mut kinds: Vec<(String, u64)> = a.bytes_by_kind.iter().map(|k| (k.name.clone(), k.bytes)).collect();
                if game_bytes > 0 {
                    kinds.push(("games".to_string(), game_bytes));
                    kinds.sort_by_key(|k| std::cmp::Reverse(k.1));
                }
                let rows: Vec<(String, f32, String, String)> = kinds.iter().map(|(name, n)| (name.clone(), *n as f32 / total.max(1) as f32, bytes(*n), pct(*n, total))).collect();
                let room = ui.available_height() - 26.0;
                share_rows(ui, &rows, room, t);
                let files: u64 = a.bytes_by_kind.iter().map(|k| k.files).sum();
                ui.add_space(10.0);
                let mut said = format!("{} files, average {}", commas(files), bytes(a.bytes_total / s.files.max(1)));
                if let Some(c) = content.filter(|_| game_bytes > 0) {
                    said.push_str(&format!(" \u{b7} {} {} kept, average {}", commas(c.games.kept), if c.games.kept == 1 { "game" } else { "games" }, bytes(game_bytes / c.games.kept.max(1))));
                }
                kit::say(ui, &said, 12.0, REGULAR, t.muted);
            }
            Card::Types => {
                head(ui, "content types");
                // all the library holds: the files by kind, the games and the stories
                let mut groups = mime_groups(s);
                if let Some(c) = content {
                    groups.extend([("game", c.games.games), ("story", c.stories.stories)].into_iter().filter(|g| g.1 > 0));
                    groups.sort_by_key(|g| std::cmp::Reverse(g.1));
                }
                let all: u64 = groups.iter().map(|g| g.1).sum();
                let area = ui.available_rect_before_wrap();
                let centre = pos2(area.left() + 80.0, area.center().y);
                let slices: Vec<(f32, Color32)> = groups.iter().enumerate().map(|(i, g)| (g.1 as f32 / all.max(1) as f32, palette(i, t))).collect();
                let over = donut(ui, centre, &slices, self.hot, t);
                // `.legend`: a swatch, the name, the count and its share
                let left = area.left() + 180.0;
                let mut over_row = None;
                for (i, (name, files)) in groups.iter().enumerate() {
                    // the rows meet: the pointer going from one to the next is never over neither
                    let row = Rect::from_min_size(pos2(left, area.center().y - groups.len() as f32 * 13.0 + i as f32 * 26.0), vec2((area.right() - left).max(60.0), 26.0));
                    if ui.rect_contains_pointer(row) {
                        over_row = Some(i);
                    }
                    let dim = paint::fade(ui.ctx(), egui::Id::unique(("stats-kind-dim", i)), self.hot.is_some_and(|h| h != i), 0.15);
                    let fade = |c: Color32| paint::lerp(c, c.gamma_multiply(0.35), dim);
                    let p = ui.painter().with_clip_rect(row);
                    p.rect_filled(Rect::from_center_size(pos2(row.left() + 6.0, row.center().y), vec2(10.0, 10.0)), 3.0, fade(palette(i, t)));
                    let g = text::line(ui.ctx(), name, 13.0, SEMIBOLD, t.text, 1.3);
                    p.galley(pos2(row.left() + 20.0, row.center().y - g.size().y / 2.0), g, fade(t.text));
                    let share = text::line(ui.ctx(), &pct(*files, all), 12.0, REGULAR, t.muted, 1.3);
                    let value = text::line(ui.ctx(), &commas(*files), 13.0, BOLD, t.text, 1.3);
                    let x = row.right() - share.size().x;
                    p.galley(pos2(x - 8.0 - value.size().x, row.center().y - value.size().y / 2.0), value, fade(t.text));
                    p.galley(pos2(x, row.center().y - share.size().y / 2.0), share, fade(t.muted));
                }
                self.hot = over.or(over_row);
            }
            Card::Inbox => {
                head(ui, "inbox progress");
                let area = ui.available_rect_before_wrap();
                gauge(ui, pos2(area.left() + 80.0, area.center().y), s.archive, s.files, "archived", t);
                let left = area.left() + 180.0;
                let lines = [(commas(s.archive), "files processed"), (commas(s.inbox), "still waiting in the inbox")];
                let p = ui.painter().with_clip_rect(area);
                let mut y = area.center().y - 34.0;
                for (n, what) in lines {
                    let g = text::line(ui.ctx(), &n, 13.0, BOLD, t.text, 1.3);
                    let w = g.size().x;
                    p.galley(pos2(left, y), g, t.text);
                    let g = text::line(ui.ctx(), what, 13.0, REGULAR, t.text, 1.3);
                    p.galley(pos2(left + w + 5.0, y), g, t.text);
                    y += 24.0;
                }
                let g = text::wrapped(ui.ctx(), "F7 archives the selection on any search page", 12.5, REGULAR, t.muted, 1.4, (area.right() - left).max(60.0));
                p.galley(pos2(left, y), g, t.muted);
            }
            Card::Domains => {
                head(ui, "file domains");
                let items: Vec<(String, Option<u64>)> = s.domains.iter().map(|d| (d.service.name.clone(), Some(d.files))).collect();
                bars(ui, &items, palette(2, t), Some(my_files), t);
            }
            Card::Formats => {
                head(ui, "formats");
                // `.format-list.columns`: two columns of six
                let list: Vec<(String, f32, String, String)> = s.mimes.iter().take(12).map(|m| (m.name.clone(), m.files as f32 / s.files.max(1) as f32, compact_count(m.files), pct(m.files, s.files))).collect();
                let area = ui.available_rect_before_wrap();
                let half = (area.width() - 24.0) / 2.0;
                let per = list.len().div_ceil(2).max(1);
                for (c, part) in list.chunks(per).enumerate() {
                    let rect = Rect::from_min_size(pos2(area.left() + (half + 24.0) * c as f32, area.top()), vec2(half, area.height()));
                    share_rows(&mut ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min))), part, rect.height(), t);
                }
            }
            Card::Collection => {
                head(ui, "collection");
                let n = |f: fn(&LibraryActivity) -> u64| a.map_or("\u{2026}".to_string(), |a| commas(f(a)));
                let rows: [(&str, String); 14] = [
                    ("files with urls", n(|a| a.files_with_urls)),
                    ("files with notes", n(|a| a.files_with_notes)),
                    ("ratings", n(|a| a.ratings)),
                    ("duplicate groups", n(|a| a.duplicate_groups)),
                    ("deletion records", n(|a| a.deletions)),
                    ("subscriptions", n(|a| a.subscriptions)),
                    ("jobs", n(|a| a.jobs)),
                    ("pages", n(|a| a.pages)),
                    ("first import", a.and_then(|a| a.oldest_import_ms).map_or("\u{2026}".to_string(), |ms| date(ms, Date::Long))),
                    ("latest import", a.and_then(|a| a.newest_import_ms).map_or("\u{2026}".to_string(), |ms| date(ms, Date::Long))),
                    ("largest file", a.map_or("\u{2026}".to_string(), |a| bytes(a.largest_file_bytes))),
                    ("mapping log", format!("{} events", commas(s.mapping_events))),
                    ("perceptual hashes", format!("{} ({})", commas(s.phashes), pct(s.phashes, s.files))),
                    ("thumbnail codecs", s.thumbnail_codecs.join(", ")),
                ];
                kv_list(ui, &rows, t);
            }
            Card::Games => {
                head(ui, "games");
                let Some(g) = content.map(|c| &c.games) else { return no_content(ui, self) };
                let on = |ms: Option<u64>| ms.map_or("none yet".to_string(), |ms| date(ms, Date::Long));
                let rows = [
                    ("games", commas(g.games)),
                    ("installed on a PC", format!("{} ({})", commas(g.installed), pct(g.installed, g.games))),
                    ("kept on the server", format!("{} ({})", commas(g.kept), pct(g.kept, g.games))),
                    ("archives", format!("{} \u{b7} {}", commas(g.archives), bytes(g.archive_bytes))),
                    ("unpacked folders", format!("{} \u{b7} {}", commas(g.folders), bytes(g.folder_bytes))),
                    ("played", format!("{} ({})", commas(g.played), pct(g.played, g.games))),
                    ("time played", hours(g.play_seconds)),
                    ("favourites", commas(g.favourites)),
                    ("rated", commas(g.rated)),
                    ("updates waiting", commas(g.updates)),
                    ("first added", on(g.oldest_ms)),
                    ("latest added", on(g.newest_ms)),
                ];
                kv_list(ui, &rows, t);
            }
            Card::Stories => {
                head(ui, "stories");
                let Some(v) = content.map(|c| &c.stories) else { return no_content(ui, self) };
                let on = |ms: Option<u64>| ms.map_or("none yet".to_string(), |ms| date(ms, Date::Long));
                let rows = [
                    ("stories", commas(v.stories)),
                    ("chapters", commas(v.chapters)),
                    ("words", commas(v.words)),
                    ("authors", commas(v.authors)),
                    ("average length", format!("{} words", commas(v.words / v.stories.max(1)))),
                    ("favourites", commas(v.favourites)),
                    ("read", format!("{} ({})", commas(v.read), pct(v.read, v.stories))),
                    ("started", format!("{} ({})", commas(v.started), pct(v.started, v.stories))),
                    ("not begun", commas(v.stories.saturating_sub(v.read + v.started))),
                    ("first saved", on(v.oldest_ms)),
                    ("latest saved", on(v.newest_ms)),
                ];
                kv_list(ui, &rows, t);
            }
            Card::Engines | Card::Sites | Card::Ratings => {
                let (title, none, color) = match which {
                    Card::Engines => ("games by engine", "no games yet", palette(3, t)),
                    Card::Sites => ("stories by site", "no stories yet", palette(5, t)),
                    _ => ("stories by rating", "no stories yet", palette(4, t)),
                };
                head(ui, title);
                let Some(c) = content else { return no_content(ui, self) };
                let counts: &[NameCount] = match which {
                    Card::Engines => &c.games.engines,
                    Card::Sites => &c.stories.sites,
                    _ => &c.stories.ratings,
                };
                if counts.is_empty() {
                    return drop(kit::say(ui, none, 13.0, REGULAR, t.muted));
                }
                // the six with most; the rest together
                let mut items: Vec<(String, Option<u64>)> = counts.iter().take(6).map(|n| (n.name.clone(), Some(n.count))).collect();
                let rest: u64 = counts.iter().skip(6).map(|n| n.count).sum();
                if rest > 0 {
                    items.push(("others".to_string(), Some(rest)));
                }
                if matches!(which, Card::Ratings) {
                    // a rating's name is as the site wrote it, and can be long: rows, not bars
                    let all: u64 = counts.iter().map(|n| n.count).sum();
                    let rows: Vec<(String, f32, String, String)> = items.iter().map(|(name, n)| (name.clone(), n.unwrap_or(0) as f32 / all.max(1) as f32, commas(n.unwrap_or(0)), pct(n.unwrap_or(0), all))).collect();
                    let room = ui.available_height();
                    return share_rows(ui, &rows, room, t);
                }
                bars(ui, &items, color, None, t);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Card {
    Activity,
    Imports,
    Growth,
    Storage,
    Types,
    Inbox,
    Domains,
    Formats,
    Collection,
    /// Nexus's games and Vellum's stories, counted, and what they are of.
    Games,
    Stories,
    Engines,
    Sites,
    Ratings,
}

// ------------------------------------------------------------------ pieces

/// `.card`: the ground of a card whose place is worked out by the page.
fn card_ground(ui: &Ui, rect: Rect, t: &Tokens) {
    let p = ui.painter();
    p.add(paint::shadow_shape(rect, RADIUS, t.shadow[1]));
    p.add(paint::shadow_shape(rect, RADIUS, t.shadow[0]));
    p.rect(rect, corner(RADIUS), t.card, Stroke::new(1.0, t.line), StrokeKind::Inside);
}

/// Whether something is there, in words in a pill: green while it is,
/// grey while not (the web's is a light; here nothing is a dot).
fn light(ui: &mut Ui, on: bool, words: [&str; 2]) {
    kit::state_pill(ui, words[usize::from(!on)], if on { kit::page::State::Good } else { kit::page::State::Waiting });
}

/// `.status-list`: a name at the left and what it is at the right.
fn pair(ui: &mut Ui, name: &str, value: &str, warn: bool, t: &Tokens) {
    ui.horizontal(|ui| {
        kit::say(ui, name, 12.5, REGULAR, t.muted);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let ink = if warn { t.danger } else { t.text };
            let g = text::line(ui.ctx(), value, 12.5, SEMIBOLD, ink, 1.3);
            let width = g.size().x.min(ui.available_width());
            let (rect, _) = ui.allocate_exact_size(vec2(width, g.size().y), Sense::hover());
            ui.painter().with_clip_rect(rect).galley(pos2(rect.right() - g.size().x, rect.top()), g, ink);
        });
    });
}

/// `.chip`: a small pill that is filled with `color` while it is on.
fn chip(ui: &mut Ui, label: &str, on: bool, color: Color32, t: &Tokens) -> bool {
    let g = text::line(ui.ctx(), label, 12.0, SEMIBOLD, t.text, 1.3);
    let (rect, response) = ui.allocate_exact_size(vec2(g.size().x + 20.0, 24.0), Sense::click());
    let h = paint::fade(ui.ctx(), response.id.with("h"), response.hovered(), 0.12);
    let p = ui.painter();
    if on {
        p.rect_filled(rect, 12.0, color);
    } else {
        p.rect(rect, 12.0, paint::lerp(t.card_soft, t.card_hover, h), Stroke::new(1.0, t.line), StrokeKind::Inside);
    }
    let ink = if on { Color32::WHITE } else { t.muted };
    p.galley(pos2(rect.center().x - g.size().x / 2.0, rect.center().y - g.size().y / 2.0), g, ink);
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

struct Series {
    key: &'static str,
    label: &'static str,
    color: Color32,
    values: Vec<u64>,
}

/// `LineChart`: lines over a faint area, a readout under the pointer, and
/// chips that switch a series off and on. Buckets are evenly spaced in
/// time, `step_ms` apart from `from_ms`; `monthly` ones are named by month.
fn line_chart(ui: &mut Ui, series: &[Series], hidden: &mut HashSet<&'static str>, from_ms: u64, step_ms: f64, monthly: bool, t: &Tokens) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for s in series {
            if chip(ui, s.label, !hidden.contains(s.key), s.color, t) && !hidden.remove(s.key) {
                hidden.insert(s.key);
            }
        }
    });
    ui.add_space(8.0);
    let rect = ui.available_rect_before_wrap();
    let response = ui.allocate_rect(rect, Sense::hover());
    let n = series.first().map_or(0, |s| s.values.len());
    // pad: 46 left, 14 right, 14 top, 26 bottom
    let plot = Rect::from_min_max(rect.min + vec2(46.0, 14.0), rect.max - vec2(14.0, 26.0));
    if plot.width() < 20.0 || plot.height() < 20.0 {
        return;
    }
    let visible: Vec<&Series> = series.iter().filter(|s| !hidden.contains(s.key)).collect();
    let top = nice(visible.iter().flat_map(|s| &s.values).copied().max().unwrap_or(0) as f64);
    let x = |i: usize| if n > 1 { plot.left() + i as f32 * plot.width() / (n - 1) as f32 } else { plot.center().x };
    let y = |v: f64| plot.bottom() - (v / top) as f32 * plot.height();
    let p = ui.painter().with_clip_rect(rect);
    for f in [0.0, 0.25, 0.5, 0.75, 1.0] {
        let at = y(top * f);
        p.hline(plot.x_range(), at, Stroke::new(1.0, t.line));
        let g = text::line(ui.ctx(), &compact(top * f), 11.0, REGULAR, t.muted, 1.2);
        p.galley(pos2(plot.left() - 8.0 - g.size().x, at - g.size().y / 2.0), g, t.muted);
    }
    let every = n.div_ceil(((plot.width() / 90.0).floor() as usize).max(2)).max(1);
    for i in (0..n).step_by(every) {
        let g = text::line(ui.ctx(), &date(from_ms + (i as f64 * step_ms) as u64, if monthly { Date::Month } else { Date::Short }), 11.0, REGULAR, t.muted, 1.2);
        p.galley(pos2(x(i) - g.size().x / 2.0, rect.bottom() - 8.0 - g.size().y), g, t.muted);
    }
    for s in &visible {
        if s.values.len() < 2 {
            continue;
        }
        let points: Vec<egui::Pos2> = s.values.iter().enumerate().map(|(i, v)| pos2(x(i), y(*v as f64))).collect();
        // the area under the line: a strip of quads down to the ground
        let mut mesh = Mesh::default();
        let fill = s.color.gamma_multiply(0.12);
        for (i, point) in points.iter().enumerate() {
            mesh.colored_vertex(*point, fill);
            mesh.colored_vertex(pos2(point.x, plot.bottom()), fill);
            if i > 0 {
                let b = (i * 2) as u32;
                mesh.add_triangle(b - 2, b - 1, b);
                mesh.add_triangle(b - 1, b, b + 1);
            }
        }
        p.add(Shape::mesh(mesh));
        p.add(Shape::line(points, Stroke::new(2.0, s.color)));
    }
    // the bucket under the pointer: a line down it, a dot a series, and what each was
    let Some(pointer) = response.hover_pos().filter(|_| n > 0) else { return };
    let at = (((pointer.x - plot.left()) / plot.width() * (n.max(2) - 1) as f32).round().max(0.0) as usize).min(n - 1);
    p.vline(x(at), plot.y_range(), Stroke::new(1.0, t.line_strong));
    for s in &visible {
        p.circle_filled(pos2(x(at), y(s.values.get(at).copied().unwrap_or(0) as f64)), 3.5, s.color);
    }
    let when = text::line(ui.ctx(), &date(from_ms + (at as f64 * step_ms) as u64, if monthly { Date::Month } else { Date::Long }), 12.0, BOLD, t.text, 1.3);
    let rows: Vec<_> = visible.iter().map(|s| (s.color, text::line(ui.ctx(), s.label, 12.0, REGULAR, t.muted, 1.3), text::line(ui.ctx(), &commas(s.values.get(at).copied().unwrap_or(0)), 12.0, BOLD, t.text, 1.3))).collect();
    // what the bucket holds, in one line over the plot beside the series'
    // switches: it covers none of the chart (the owner, 2026-12-08)
    let mid = rect.top() - 8.0 - 12.0;
    let over = ui.painter().clone();
    let mut right = rect.right();
    for (color, label, value) in rows.into_iter().rev() {
        right -= value.size().x;
        over.galley(pos2(right, mid - value.size().y / 2.0), value, t.text);
        right -= 5.0 + label.size().x;
        over.galley(pos2(right, mid - label.size().y / 2.0), label, t.muted);
        right -= 14.0;
        over.rect_filled(Rect::from_min_size(pos2(right, mid - 4.5), vec2(9.0, 9.0)), 3.0, color);
        right -= 14.0;
    }
    over.galley(pos2(right - when.size().x, mid - when.size().y / 2.0), when, t.text);
}

/// `.bars`: columns that stand as tall as their share of the largest (or
/// of `most`), the count over each and its name under it. A count not
/// known yet is an ellipsis.
fn bars(ui: &mut Ui, items: &[(String, Option<u64>)], color: Color32, most: Option<u64>, t: &Tokens) {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    let top = most.unwrap_or_else(|| items.iter().filter_map(|i| i.1).max().unwrap_or(0)).max(1) as f32;
    let n = items.len().max(1) as f32;
    let col = ((rect.width() - 10.0 * (n - 1.0)) / n).max(8.0);
    let p = ui.painter().with_clip_rect(rect);
    let grow = paint::fade(ui.ctx(), ui.scope_id().with("bars-grow"), true, 0.6);
    for (i, (label, value)) in items.iter().enumerate() {
        let x = rect.left() + (col + 10.0) * i as f32;
        let said = value.map_or("\u{2026}".to_string(), commas);
        let g = text::line(ui.ctx(), &said, 12.0, BOLD, t.text, 1.3);
        p.galley(pos2(x + col / 2.0 - g.size().x / 2.0, rect.top()), g, t.text);
        let g = text::line(ui.ctx(), label, 11.5, REGULAR, t.muted, 1.3);
        let name_h = g.size().y;
        p.with_clip_rect(Rect::from_min_max(pos2(x, rect.top()), pos2(x + col, rect.bottom()))).galley(pos2(x + col / 2.0 - g.size().x / 2.0, rect.bottom() - name_h), g, t.muted);
        let track = Rect::from_min_max(pos2(x, rect.top() + 22.0), pos2(x + col, rect.bottom() - name_h - 6.0));
        p.rect_filled(track, 8.0, t.card_soft);
        let share = (value.unwrap_or(0) as f32 / top).clamp(0.0, 1.0);
        let tall = (track.height() * share * grow).max(2.0);
        p.rect_filled(Rect::from_min_max(pos2(track.left(), track.bottom() - tall), track.max), 8.0, color);
    }
}

/// `.format-list`: rows of a name, a track filled to its share, a value
/// and the share as a percentage, spread over `room`.
fn share_rows(ui: &mut Ui, rows: &[(String, f32, String, String)], room: f32, t: &Tokens) {
    let width = ui.available_width();
    let step = (room / rows.len().max(1) as f32).clamp(18.0, 36.0);
    let grow = paint::fade(ui.ctx(), ui.scope_id().with("rows-grow"), true, 0.6);
    let longest = rows.iter().map(|r| text::line(ui.ctx(), &r.0, 13.0, REGULAR, t.text, 1.3).size().x).fold(0.0, f32::max);
    for (i, (name, share, value, percent)) in rows.iter().enumerate() {
        let (row, _) = ui.allocate_exact_size(vec2(width, step), Sense::hover());
        let p = ui.painter().with_clip_rect(row);
        let mid = row.center().y;
        let g = text::line(ui.ctx(), name, 13.0, REGULAR, t.text, 1.3);
        // room for the longest name, up to two fifths of the row
        let (name_w, value_w, pct_w) = ((width * 0.26).clamp(92.0, 150.0).max((longest + 12.0).min(width * 0.4)), 62.0, 44.0);
        p.with_clip_rect(Rect::from_min_max(row.min, pos2(row.left() + name_w - 6.0, row.bottom()))).galley(pos2(row.left(), mid - g.size().y / 2.0), g, t.text);
        let track = Rect::from_min_max(pos2(row.left() + name_w, mid - 4.0), pos2(row.right() - value_w - pct_w - 8.0, mid + 4.0));
        if track.width() > 4.0 {
            p.rect_filled(track, 4.0, t.card_soft);
            let w = (track.width() * share.clamp(0.0, 1.0) * grow).max(2.0);
            p.rect_filled(Rect::from_min_max(track.min, pos2(track.left() + w, track.bottom())), 4.0, palette(i % 6, t));
        }
        let g = text::line(ui.ctx(), value, 13.0, BOLD, t.text, 1.3);
        p.galley(pos2(row.right() - pct_w - g.size().x, mid - g.size().y / 2.0), g, t.text);
        let g = text::line(ui.ctx(), percent, 12.0, REGULAR, t.muted, 1.3);
        p.galley(pos2(row.right() - g.size().x, mid - g.size().y / 2.0), g, t.muted);
    }
}

/// Points along a circle about `centre`, from `from` to `to` (turns,
/// starting at the top and going clockwise).
fn arc(centre: egui::Pos2, radius: f32, from: f32, to: f32) -> Vec<egui::Pos2> {
    let steps = (((to - from).abs() * 120.0).ceil() as usize).max(2);
    (0..=steps)
        .map(|i| {
            let turn = from + (to - from) * i as f32 / steps as f32;
            let angle = turn * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            centre + vec2(angle.cos(), angle.sin()) * radius
        })
        .collect()
}

/// `Donut`: a ring of slices, each its share of the whole, with how many
/// kinds there are in the middle. Gives the slice under the pointer.
fn donut(ui: &mut Ui, centre: egui::Pos2, slices: &[(f32, Color32)], hot: Option<usize>, t: &Tokens) -> Option<usize> {
    // the web's is r 54 and 18 wide in a box of 140 shown at 160
    let (radius, thick) = (61.7, 20.6);
    let p = ui.painter();
    p.add(Shape::closed_line(arc(centre, radius, 0.0, 1.0), Stroke::new(thick, t.card_soft)));
    let grow = paint::fade(ui.ctx(), ui.scope_id().with("donut-grow"), true, 0.8);
    let pointer = ui.ctx().pointer_hover_pos().filter(|at| ((*at - centre).length() - radius).abs() <= thick / 2.0 + 2.0 && ui.clip_rect().contains(*at));
    let turn_of = |at: egui::Pos2| ((at - centre).angle() + std::f32::consts::FRAC_PI_2).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
    let mut from = 0.0;
    let mut over = None;
    for (i, (share, color)) in slices.iter().enumerate() {
        let to = from + share * grow;
        if *share > 0.0 {
            // (the same ids as the legend's rows: one fade for both)
            let dim = paint::fade(ui.ctx(), egui::Id::unique(("stats-kind-dim", i)), hot.is_some_and(|h| h != i), 0.15);
            let lift = paint::fade(ui.ctx(), egui::Id::unique(("stats-kind-lift", i)), hot == Some(i), 0.15);
            p.add(Shape::line(arc(centre, radius, from, to), Stroke::new(thick + 4.0 * lift, paint::lerp(*color, color.gamma_multiply(0.35), dim))));
            if pointer.is_some_and(|at| (from..to).contains(&turn_of(at))) {
                over = Some(i);
            }
        }
        from = to;
    }
    let g = text::line(ui.ctx(), &slices.len().to_string(), 24.0, 800.0, t.text, 1.2);
    p.galley(pos2(centre.x - g.size().x / 2.0, centre.y - g.size().y + 4.0), g, t.text);
    let g = text::line(ui.ctx(), "kinds", 12.0, REGULAR, t.muted, 1.2);
    p.galley(pos2(centre.x - g.size().x / 2.0, centre.y + 6.0), g, t.muted);
    over
}

/// `Gauge`: three quarters of a ring, opening at the bottom, filled to
/// `value` of `total` in the app's gradient, the share in the middle.
fn gauge(ui: &mut Ui, centre: egui::Pos2, value: u64, total: u64, label: &str, t: &Tokens) {
    let (radius, thick, sweep) = (61.7, 16.0, 0.75);
    let share = if total > 0 { (value as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
    // from the lower left round over the top to the lower right
    let begin = -0.375;
    let p = ui.painter();
    let track = arc(centre, radius, begin, begin + sweep);
    for end in [track[0], track[track.len() - 1]] {
        p.circle_filled(end, thick / 2.0, t.card_soft);
    }
    p.add(Shape::line(track, Stroke::new(thick, t.card_soft)));
    let grow = paint::fade(ui.ctx(), ui.scope_id().with("gauge-grow"), true, 0.9);
    let filled = sweep * share * grow;
    if filled > 0.0 {
        let points = arc(centre, radius, begin, begin + filled);
        let last = points.len() - 1;
        p.circle_filled(points[0], thick / 2.0, t.grad.1);
        for (i, pair) in points.windows(2).enumerate() {
            let k = i as f32 / last.max(1) as f32 * (filled / sweep);
            p.line_segment([pair[0], pair[1]], Stroke::new(thick, paint::lerp(t.grad.1, t.grad.0, k)));
        }
        p.circle_filled(points[last], thick / 2.0, paint::lerp(t.grad.1, t.grad.0, filled / sweep));
    }
    let g = text::line(ui.ctx(), &pct(value, total), 24.0, 800.0, t.text, 1.2);
    p.galley(pos2(centre.x - g.size().x / 2.0, centre.y - g.size().y + 6.0), g, t.text);
    let g = text::line(ui.ctx(), label, 12.0, REGULAR, t.muted, 1.2);
    p.galley(pos2(centre.x - g.size().x / 2.0, centre.y + 8.0), g, t.muted);
}

// ------------------------------------------------------------------- words

/// The charts' colours: the accent, its second, and four set ones.
fn palette(i: usize, t: &Tokens) -> Color32 {
    [t.accent, t.accent_2, Color32::from_rgb(0x4c, 0xc9, 0xf0), Color32::from_rgb(0xb5, 0xe4, 0x8c), Color32::from_rgb(0xf9, 0xc7, 0x4f), Color32::from_rgb(0xc7, 0x7d, 0xff)][i % 6]
}

/// `.kv-list`: names and their values in two columns, spread over the
/// card's height.
fn kv_list(ui: &mut Ui, rows: &[(&str, String)], t: &Tokens) {
    let area = ui.available_rect_before_wrap();
    let half = (area.width() - 24.0) / 2.0;
    let per = rows.len().div_ceil(2).max(1);
    let step = (area.height() / per as f32).min(34.0);
    let p = ui.painter().with_clip_rect(area);
    for (i, (k, v)) in rows.iter().enumerate() {
        let (col, row) = (i / per, i % per);
        let r = Rect::from_min_size(pos2(area.left() + (half + 24.0) * col as f32, area.top() + step * row as f32), vec2(half, step));
        let g = text::line(ui.ctx(), k, 13.0, REGULAR, t.muted, 1.3);
        p.galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, t.muted);
        let g = text::line(ui.ctx(), v, 13.0, BOLD, t.text, 1.3);
        p.with_clip_rect(r).galley(pos2(r.right() - g.size().x, r.center().y - g.size().y / 2.0), g, t.text);
        p.hline(r.x_range(), r.bottom(), Stroke::new(1.0, t.line));
    }
}

/// Time spent, in hours: 0 m, 45 m, 12 h, 1,204 h.
fn hours(secs: u64) -> String {
    if secs < 3600 { format!("{} m", secs / 60) } else { format!("{} h", commas(secs / 3600)) }
}

fn uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m {}s", secs % 60)
    }
}

fn pct(n: u64, total: u64) -> String {
    if total == 0 {
        return "0%".to_string();
    }
    let p = 100.0 * n as f64 / total as f64;
    if p >= 10.0 { format!("{p:.0}%") } else { format!("{p:.1}%") }
}

fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if v >= 100.0 || i == 0 { format!("{v:.0} {}", UNITS[i]) } else { format!("{v:.1} {}", UNITS[i]) }
}

/// A count in at most four characters: 359, 1.1K, 39K, 359K, 1.2M, 12M.
fn compact_count(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..10_000 => format!("{:.1}K", n as f64 / 1000.0),
        10_000..1_000_000 => format!("{}K", (n as f64 / 1000.0).round()),
        1_000_000..10_000_000 => format!("{:.1}M", n as f64 / 1e6),
        _ => format!("{}M", (n as f64 / 1e6).round()),
    }
}

/// An axis number: 1.2k, 15k, 3.4m.
fn compact(v: f64) -> String {
    if v >= 1e6 {
        if v >= 1e7 { format!("{:.0}m", v / 1e6) } else { format!("{:.1}m", v / 1e6) }
    } else if v >= 1000.0 {
        if v >= 10_000.0 { format!("{:.0}k", v / 1000.0) } else { format!("{:.1}k", v / 1000.0) }
    } else {
        format!("{}", v.round())
    }
}

/// Round up to 1, 2 or 5 times a power of ten, so the axis reads well.
fn nice(v: f64) -> f64 {
    if v <= 0.0 {
        return 1.0;
    }
    let p = 10f64.powf(v.log10().floor());
    let f = v / p;
    p * if f <= 1.0 {
        1.0
    } else if f <= 2.0 {
        2.0
    } else if f <= 5.0 {
        5.0
    } else {
        10.0
    }
}

/// The kinds the file types are gathered into, most files first.
fn mime_groups(s: &LibraryStats) -> Vec<(&'static str, u64)> {
    let mut groups: Vec<(&'static str, u64)> = Vec::new();
    for m in &s.mimes {
        let name = if m.mime.starts_with("video/") {
            "video"
        } else if m.name.starts_with("animated") || m.mime == "image/apng" {
            "animation"
        } else if m.mime.starts_with("image/") {
            "image"
        } else if m.mime.starts_with("audio/") {
            "audio"
        } else {
            "other"
        };
        match groups.iter_mut().find(|g| g.0 == name) {
            Some(g) => g.1 += m.files,
            None => groups.push((name, m.files)),
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.1));
    groups
}

#[derive(Clone, Copy)]
pub enum Date {
    /// Mar 5
    Short,
    /// Mar 5, 2026
    Long,
    /// Mar 26
    Month,
}

/// The year, month (1 to 12) and day of a moment, in UTC.
fn civil(ms: u64) -> (i64, u32, u32) {
    // days since 1970-01-01 to a date: Howard Hinnant's `civil_from_days`
    let z = (ms / DAY_MS) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

pub fn date(ms: u64, how: Date) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (year, month, day) = civil(ms);
    let name = MONTHS[(month - 1) as usize];
    match how {
        Date::Short => format!("{name} {day}"),
        Date::Long => format!("{name} {day}, {year}"),
        Date::Month => format!("{name} {:02}", year.rem_euclid(100)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_utc_calendar_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        // 2024-02-29T12:00:00Z and 2026-12-08T00:00:00Z
        assert_eq!(civil(1_709_208_000_000), (2024, 2, 29));
        assert_eq!(civil(1_796_688_000_000), (2026, 12, 8));
        assert_eq!(date(1_796_688_000_000, Date::Long), "Dec 8, 2026");
        assert_eq!(date(1_796_688_000_000, Date::Short), "Dec 8");
        assert_eq!(date(1_796_688_000_000, Date::Month), "Dec 26");
    }

    #[test]
    fn numbers_read_as_the_web_apps() {
        assert_eq!((pct(1, 3).as_str(), pct(1, 300).as_str(), pct(5, 0).as_str()), ("33%", "0.3%", "0%"));
        assert_eq!((bytes(512).as_str(), bytes(1536).as_str(), bytes(200 * 1024 * 1024).as_str()), ("512 B", "1.5 KB", "200 MB"));
        assert_eq!((compact_count(359).as_str(), compact_count(1100).as_str(), compact_count(39_400).as_str(), compact_count(1_200_000).as_str()), ("359", "1.1K", "39K", "1.2M"));
        assert_eq!((nice(0.0), nice(7.0), nice(130.0), nice(1000.0)), (1.0, 10.0, 200.0, 1000.0));
        assert_eq!((compact(0.0).as_str(), compact(1500.0).as_str(), compact(25_000.0).as_str()), ("0", "1.5k", "25k"));
        assert_eq!(uptime(90_061).as_str(), "1d 1h");
    }
}
