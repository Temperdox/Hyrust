//! The status bar's downloads pill and the panel it opens
//! (`JobToasts.tsx`). The pill is always there; a job has a card in the
//! panel while it runs and after it ends, until it is dismissed, so what
//! came in and has not been looked at is one click away, also after the
//! app was closed.

use eframe::egui::{self, Align, Color32, Context, Frame, Id, Layout, Margin, Order, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use hyrust_api_types::{JobInfo, JobKind, JobState};
use serde::{Deserialize, Serialize};

use crate::kit::paint::{self, corner};
use crate::kit::text::{self, BOLD, REGULAR, SMALL};
use crate::kit::tokens::{self, RADIUS, RADIUS_SM, Tokens};
use crate::kit::{self, Button};
use crate::search::commas;

/// What has been acknowledged of the finished downloads: all that ended
/// up to `since`, and the ones dismissed one by one after it. Kept with
/// the app's settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Acknowledged {
    pub since: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<u64>,
}

impl Acknowledged {
    pub fn is_empty(&self) -> bool {
        self.since == 0 && self.ids.is_empty()
    }
}

/// What was pressed in the pill or its panel.
pub enum Press {
    /// The pill: show or hide the panel.
    Toggle,
    /// Open a card's `target` (a job's files, or a game) under its name.
    Open(u64, String),
    Dismiss(u64),
    ClearFinished,
}

/// How a word on a card is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Warn,
    Bad,
    Muted,
}

/// One thing under way or done that the pill counts and the panel shows a
/// card for: a download into the files, or the game library's work (a
/// server download, an update check, an install or an upload).
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// Unique among the cards shown together.
    pub id: u64,
    /// What "open" opens: the job, or the game.
    pub target: u64,
    pub name: String,
    /// What it is, said short: "download", "install", ...
    pub kind: String,
    pub state: JobState,
    pub updated_ms: u64,
    /// How far it is: items, or bytes when `bytes`.
    pub done: u64,
    pub total: u64,
    pub bytes: bool,
    /// Files it brought in (the pill's "new" and its picture).
    pub files: u32,
    /// Something in it went wrong.
    pub failures: bool,
    /// How it went, said in coloured words.
    pub outcome: Vec<(String, Tone)>,
    pub error: Option<String>,
    /// Worth a card once finished.
    pub news: bool,
    /// What the "open" button's tip says.
    pub open_tip: &'static str,
}

impl Card {
    /// A download into the files.
    pub fn of_job(j: &JobInfo) -> Self {
        let mut outcome = Vec::new();
        if j.kind == JobKind::RecoverFiles {
            outcome.push(if j.done > 0 { (format!("{} recovered", j.done), Tone::Good) } else { ("none recovered".to_string(), Tone::Muted) });
        } else {
            outcome.push(if j.files > 0 { (format!("{} new", j.files), Tone::Good) } else { ("nothing new".to_string(), Tone::Muted) });
        }
        if j.skipped > 0 {
            outcome.push((format!("{} skipped", j.skipped), Tone::Warn));
        }
        if j.failed > 0 {
            outcome.push((format!("{} failed", j.failed), Tone::Bad));
        }
        // "new" is files, not items: a gallery page is an item too
        let pages = j.done.saturating_sub(j.files);
        if pages > 0 && matches!(j.kind, JobKind::Gallery | JobKind::Subscription) {
            outcome.push((format!("{pages} {}", if pages == 1 { "page" } else { "pages" }), Tone::Muted));
        }
        Card {
            id: j.id,
            target: j.id,
            name: j.name.clone(),
            kind: kind_label(j).to_string(),
            state: j.state,
            updated_ms: j.updated_ms,
            done: u64::from(j.done + j.skipped + j.failed),
            total: u64::from(j.total),
            bytes: false,
            files: j.files,
            failures: j.state == JobState::Failed || j.failed > 0,
            outcome,
            error: j.error.clone(),
            // not a subscription check that found nothing and failed nothing
            news: !(j.kind == JobKind::Subscription && j.state == JobState::Done && j.files == 0 && j.failed == 0),
            open_tip: "open this job's files as a page",
        }
    }

    pub fn of_jobs(jobs: &[JobInfo]) -> Vec<Self> {
        jobs.iter().map(Self::of_job).collect()
    }
}

/// The cards shown: the running ones first, then the newest.
pub fn cards<'a>(all: &'a [Card], ack: &Acknowledged) -> Vec<&'a Card> {
    let mut cards: Vec<&Card> = all.iter().filter(|j| !j.state.is_final() || (j.news && j.updated_ms > ack.since && !ack.ids.contains(&j.id))).collect();
    cards.sort_by_key(|j| (j.state.is_final(), std::cmp::Reverse(j.updated_ms)));
    cards
}

/// What "clear finished" leaves acknowledged: everything up to the
/// newest finished card; one dismissed singly that ended later stays
/// dismissed.
pub fn cleared(all: &[Card], ack: &Acknowledged) -> Acknowledged {
    let since = cards(all, ack).iter().filter(|j| j.state.is_final()).map(|j| j.updated_ms).max().unwrap_or(0).max(ack.since);
    Acknowledged { since, ids: ack.ids.iter().copied().filter(|id| all.iter().any(|j| j.id == *id && j.updated_ms > since)).collect() }
}

/// What dismissing one card leaves acknowledged (ids no longer there are
/// dropped).
pub fn dismissed(all: &[Card], ack: &Acknowledged, id: u64) -> Acknowledged {
    let mut ids: Vec<u64> = ack.ids.iter().copied().filter(|n| all.iter().any(|j| j.id == *n)).collect();
    ids.push(id);
    Acknowledged { since: ack.since, ids }
}

fn kind_label(j: &JobInfo) -> &'static str {
    match j.kind {
        JobKind::Subscription => "subscription",
        JobKind::Gallery => "gallery download",
        JobKind::ImportUrls => "download",
        JobKind::ImportPaths => "import",
        JobKind::RecoverFiles => "file recovery",
    }
}

fn ink(tone: Tone, t: &Tokens) -> Color32 {
    match tone {
        Tone::Good => tokens::STATE_GOOD,
        Tone::Warn => tokens::STATE_PAUSED,
        Tone::Bad => t.danger,
        Tone::Muted => t.muted,
    }
}

/// The counts, each in its colour, a comma after all but the last.
fn outcome(j: &Card, t: &Tokens) -> Vec<(String, Color32)> {
    let last = j.outcome.len().saturating_sub(1);
    j.outcome.iter().enumerate().map(|(i, (words, tone))| (if i < last { format!("{words},") } else { words.clone() }, ink(*tone, t))).collect()
}

/// How far, said: "3 of 8", or in bytes.
fn so_far(j: &Card) -> String {
    let n = |v: u64| if j.bytes { crate::nexus::size(v) } else { commas(v) };
    format!("{} of {}", n(j.done), if j.total > 0 { n(j.total) } else { "?".to_string() })
}

/// `.downloads-picture`: the last picture a shown download brought in,
/// which fills the pill. Looked up again when that job has more files.
pub struct Picture {
    tx: std::sync::mpsc::Sender<(Key, Option<egui::ColorImage>)>,
    rx: std::sync::mpsc::Receiver<(Key, Option<egui::ColorImage>)>,
    /// The server, the job and how many files it had when asked.
    key: Option<Key>,
    /// The picture, whose key it was, and when it came.
    shown: Option<(Key, egui::TextureHandle, std::time::Instant)>,
    /// A thumbnail asked for the moment its file arrived may not be
    /// ready: asked again a few times.
    tries: u8,
    again: Option<std::time::Instant>,
}

type Key = (String, u64, u32);

impl Default for Picture {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self { tx, rx, key: None, shown: None, tries: 0, again: None }
    }
}

impl Picture {
    fn ask(&self, client: &hyrust_client::Client, key: Key, ctx: &Context) {
        let (client, tx, wake) = (client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let request = hyrust_api_types::SearchRequest { scope: hyrust_api_types::InboxScope::All, terms: vec![format!("system:job={}", key.1)], file_domain: None, tag_domain: None, sort: hyrust_api_types::SortField::ImportTime, descending: true, offset: 0, limit: 1, seed: None, ids_only: true };
            let image = client.search(&request).ok().and_then(|found| found.result.ids.first().copied()).and_then(|id| client.thumbnail(id).ok()).and_then(|bytes| crate::search::decode(&bytes));
            let _ = tx.send((key, image));
            wake.request_repaint();
        });
    }

    /// The picture to paint in the pill now and how far it has faded in.
    /// Never in stream mode, whose lists may not have caught up with a
    /// new file.
    pub fn frame(&mut self, client: &hyrust_client::Client, server: &str, jobs: &[Card], ack: &Acknowledged, ctx: &Context) -> Option<(egui::TextureId, egui::Vec2, f32)> {
        let now = std::time::Instant::now();
        while let Ok((key, image)) = self.rx.try_recv() {
            if self.key.as_ref() != Some(&key) {
                continue;
            }
            match image {
                Some(image) => self.shown = Some((key, ctx.load_texture("downloads-picture", image, egui::TextureOptions::LINEAR), now)),
                None if self.tries < 5 => (self.tries, self.again) = (self.tries + 1, Some(now + std::time::Duration::from_millis(1500))),
                None => {}
            }
        }
        let mode = crate::stream::Scope::Files.mode();
        let source = cards(jobs, ack).into_iter().find(|j| j.files > 0).filter(|_| !mode.enabled && !mode.hide_enabled);
        let Some(source) = source else {
            (self.key, self.shown, self.again) = (None, None, None);
            return None;
        };
        let key: Key = (server.to_string(), source.id, source.files);
        if self.key.as_ref() != Some(&key) {
            (self.key, self.tries, self.again) = (Some(key.clone()), 0, None);
            self.ask(client, key, ctx);
        } else if self.again.is_some_and(|at| now >= at) {
            self.again = None;
            self.ask(client, key, ctx);
        } else if let Some(at) = self.again {
            ctx.request_repaint_after(at.saturating_duration_since(now));
        }
        // the last picture stays while the next is looked up, if it is this server's
        let (kept, texture, since) = self.shown.as_ref()?;
        if kept.0 != server {
            return None;
        }
        let shown = (since.elapsed().as_secs_f32() / 0.5).min(1.0);
        if shown < 1.0 {
            ctx.request_repaint();
        }
        Some((texture.id(), texture.resolution_vec2(), shown))
    }
}

/// `.downloads-pill`: how many downloads run and how far they are, or
/// how many finished and have not been looked at. True when pressed.
pub fn pill(ui: &mut Ui, rect: Rect, jobs: &[Card], ack: &Acknowledged, open: bool, picture: Option<(egui::TextureId, egui::Vec2, f32)>) -> bool {
    let mut t = (*kit::tokens(ui.ctx())).clone();
    let cards = cards(jobs, ack);
    let idle = cards.is_empty();
    let response = ui.allocate_rect(rect, if idle { Sense::hover() } else { Sense::click() });
    let lit = !idle && (open || response.hovered());
    let f = paint::fade(ui.ctx(), response.id.with("lit"), lit, 0.12);
    let painter = ui.painter().clone();
    let round = rect.height() / 2.0;
    if f > 0.0 {
        painter.add(paint::ring_shape(rect, round, 3.0 * f, tokens::mix(t.accent, 0.22, Color32::TRANSPARENT)));
    }
    painter.rect(rect, corner(round), t.card, Stroke::new(1.0, paint::lerp(if idle { t.line } else { t.line_strong }, t.accent, f)), StrokeKind::Inside);
    let pictured = picture.filter(|p| !idle && p.1.x > 0.0 && p.1.y > 0.0);
    if let Some((texture, size, shown)) = pictured {
        // `object-fit: cover`, under a dark veil so the words read
        let scale = (rect.width() / size.x).max(rect.height() / size.y);
        let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(rect.width() / (size.x * scale), rect.height() / (size.y * scale)));
        painter.add(egui::epaint::RectShape::filled(rect, corner(round), Color32::from_white_alpha((shown * 255.0) as u8)).with_texture(texture, uv));
        painter.rect(rect, corner(round), Color32::from_black_alpha((0.62 * shown * 255.0) as u8), Stroke::new(1.0, paint::lerp(Color32::from_white_alpha(71), t.accent, f)), StrokeKind::Inside);
        // `.downloads-pill.pictured`: white words
        (t.text, t.muted) = (Color32::WHITE, Color32::from_white_alpha(200));
    }
    let good = if pictured.is_some() { Color32::from_rgb(0x7d, 0xff, 0xb0) } else { tokens::STATE_GOOD };
    if response.hovered() && !idle {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    kit::tooltip(ui, &response, if idle { "downloads show here while they run and until you have looked at them" } else if open { "hide the downloads" } else { "show the downloads" });
    let running: Vec<&&Card> = cards.iter().filter(|j| !j.state.is_final()).collect();
    let finished = cards.len() - running.len();
    let added: u32 = cards.iter().map(|j| j.files).sum();
    let inner = painter.with_clip_rect(rect.shrink2(vec2(12.0, 0.0)));
    let say = |x: &mut f32, words: &str, weight: f32, ink: Color32| {
        let g = text::line(ui.ctx(), words, SMALL, weight, ink, text::NORMAL);
        let w = g.size().x;
        inner.galley(pos2(*x, rect.center().y - g.size().y / 2.0), g, ink);
        *x += w + 8.0;
    };
    let mut x = rect.left() + 14.0;
    if idle {
        let g = text::line(ui.ctx(), "No new downloads yet", SMALL, REGULAR, t.muted, text::NORMAL);
        inner.galley(rect.center() - g.size() / 2.0, g, t.muted);
    } else if !running.is_empty() {
        // shares, so bytes and items can be added up
        let share = |j: &&&Card| if j.total > 0 { (j.done as f32 / j.total as f32).clamp(0.0, 1.0) } else { 0.0 };
        let known = running.iter().all(|j| j.total > 0);
        say(&mut x, &format!("{} {}", running.len(), if running.len() == 1 { "download" } else { "downloads" }), BOLD, t.text);
        if let [one] = running.as_slice() {
            say(&mut x, &so_far(one), REGULAR, t.muted);
        } else if known {
            say(&mut x, &format!("{:.0}%", running.iter().map(share).sum::<f32>() / running.len() as f32 * 100.0), REGULAR, t.muted);
        }
        if added > 0 {
            say(&mut x, &format!("{} new", commas(u64::from(added))), REGULAR, good);
        }
        // `.downloads-bar`: along the pill's foot
        let track = Rect::from_min_max(pos2(rect.left() + round, rect.bottom() - 4.0), pos2(rect.right() - round, rect.bottom() - 2.0));
        painter.rect_filled(track, 1.0, t.card_hover);
        let share = if known {
            running.iter().map(share).sum::<f32>() / running.len() as f32
        } else {
            // not known yet: a third of the track going across
            let phase = (ui.input(|i| i.time) / 1.2).fract() as f32;
            let w = track.width() * 0.3;
            let left = track.left() + (track.width() - w) * phase;
            paint::gradient(&painter, Rect::from_min_max(pos2(left, track.top()), pos2(left + w, track.bottom())), 1.0, 90.0, t.grad.0, t.grad.1);
            0.0
        };
        if share > 0.0 {
            paint::gradient(&painter, Rect::from_min_max(track.min, pos2(track.left() + track.width() * share, track.bottom())), 1.0, 90.0, t.grad.0, t.grad.1);
        }
    } else {
        let failed = cards.iter().filter(|j| j.failures).count();
        say(&mut x, "downloads", BOLD, t.text);
        say(&mut x, &format!("{finished} finished"), REGULAR, t.muted);
        if added > 0 {
            say(&mut x, &format!("{} new", commas(u64::from(added))), REGULAR, good);
        }
        if failed > 0 {
            say(&mut x, &format!("{failed} with failures"), REGULAR, t.danger);
        }
    }
    response.clicked()
}

/// `.downloads-panel`: one card a job, above the pill. A press outside
/// it, or Escape, closes it.
pub fn panel(ctx: &Context, pill: Rect, jobs: &[Card], ack: &Acknowledged) -> Vec<Press> {
    let t = kit::tokens(ctx);
    let cards = cards(jobs, ack);
    let mut pressed = Vec::new();
    if cards.is_empty() {
        return vec![Press::Toggle];
    }
    let running = cards.iter().filter(|j| !j.state.is_final()).count();
    let finished = cards.len() - running;
    let width = pill.width().max(420.0).min(ctx.content_rect().width() - 40.0);
    let left = (pill.center().x - width / 2.0).max(ctx.content_rect().left() + 20.0);
    let area = egui::Area::new(Id::unique("downloads-panel")).order(Order::Foreground).pivot(egui::Align2::LEFT_BOTTOM).fixed_pos(pos2(left, pill.top() - 8.0)).show(ctx, |ui| {
        let shadow = ui.painter().add(egui::Shape::Noop);
        let out = Frame::NONE.fill(t.card).stroke(Stroke::new(1.0, t.line_strong)).corner_radius(corner(RADIUS)).inner_margin(Margin::same(12)).show(ui, |ui| {
            ui.set_width(width - 24.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                kit::say(ui, "downloads", 13.0, BOLD, t.text);
                kit::say(ui, &format!("{running} running \u{b7} {finished} finished"), SMALL, REGULAR, t.muted);
                if finished > 0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let clear = ui.add(Button::new("clear finished").small());
                        kit::tooltip(ui, &clear, "take the finished ones off this list");
                        if clear.clicked() {
                            pressed.push(Press::ClearFinished);
                        }
                    });
                }
            });
            ScrollArea::vertical().id_salt("downloads-list").max_height((ctx.content_rect().height() * 0.6).max(160.0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                for job in &cards {
                    card(ui, job, &t, &mut pressed);
                }
            });
        });
        ui.painter().set(shadow, paint::shadow_shape(out.response.rect, RADIUS, t.shadow_pop));
    });
    let outside = ctx.input(|i| i.pointer.primary_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !pill.contains(p)));
    if outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        pressed.push(Press::Toggle);
    }
    pressed
}

/// `.toast`: one job: its name and bar while it runs, how it went once
/// it has ended, "open" for its files, and a cross to dismiss it then.
fn card(ui: &mut Ui, j: &Card, t: &Tokens, pressed: &mut Vec<Press>) {
    let done = j.state.is_final();
    Frame::NONE.fill(t.card_soft).stroke(Stroke::new(1.0, t.line)).corner_radius(corner(RADIUS_SM)).inner_margin(Margin::symmetric(12, 9)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if !done {
                kit::say(ui, &clip(&j.name, 40), 13.0, BOLD, t.text);
                kit::say(ui, &j.kind, SMALL, REGULAR, t.muted);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if done {
                    let cross = ui.add(Button::new("\u{d7}").small());
                    kit::tooltip(ui, &cross, "dismiss");
                    if cross.clicked() {
                        pressed.push(Press::Dismiss(j.id));
                    }
                }
                let open = ui.add(Button::new("open").small());
                kit::tooltip(ui, &open, j.open_tip);
                if open.clicked() {
                    pressed.push(Press::Open(j.target, j.name.clone()));
                }
            });
        });
        if !done {
            let unknown = j.total == 0 || j.state == JobState::Queued;
            kit::progress(ui, if unknown { None } else { Some(j.done as f32 / j.total as f32) }, None);
        }
        let name = (clip(&j.name, 48), kit::namespace_color(t, "creator:"));
        let kind = (j.kind.clone(), t.text);
        let mut line: Vec<(String, Color32)> = match j.state {
            JobState::Failed => vec![name, kind, ("failed:".to_string(), t.danger), (clip(j.error.as_deref().unwrap_or("unknown error"), 200), t.text)],
            JobState::Cancelled => vec![name, kind, ("cancelled".to_string(), tokens::STATE_PAUSED), ("after".to_string(), t.text)],
            JobState::Done => vec![name, kind, ("completed:".to_string(), tokens::STATE_GOOD)],
            JobState::Queued => vec![("queued".to_string(), t.muted)],
            JobState::Paused => vec![("paused".to_string(), tokens::STATE_PAUSED), (format!("at {}", so_far(j)), t.text)],
            JobState::Running => vec![(format!("{} \u{b7}", so_far(j)), t.text)],
        };
        if matches!(j.state, JobState::Cancelled | JobState::Done | JobState::Running) {
            line.extend(outcome(j, t));
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 2.0);
            for (words, ink) in &line {
                kit::say(ui, words, 12.5, REGULAR, *ink);
            }
        });
    });
}

fn clip(words: &str, most: usize) -> String {
    if words.chars().count() <= most {
        return words.to_string();
    }
    let mut cut: String = words.chars().take(most.saturating_sub(1)).collect();
    cut.push('\u{2026}');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: u64, state: &str, updated_ms: u64, files: u32) -> JobInfo {
        let state = if state == "running" { JobState::Running } else { JobState::Done };
        JobInfo { id, kind: JobKind::ImportUrls, name: format!("job {id}"), state, created_ms: 0, updated_ms, total: 4, done: files, skipped: 0, failed: 0, files, error: None, params: hyrust_api_types::ImportJobParams::default() }
    }

    #[test]
    fn running_jobs_come_first_then_the_newest_unacknowledged() {
        let jobs = [job(1, "done", 100, 1), job(2, "running", 50, 0), job(3, "done", 300, 2), job(4, "done", 10, 1)];
        let ack = Acknowledged { since: 20, ids: Vec::new() };
        let jobs = Card::of_jobs(&jobs);
        assert_eq!(cards(&jobs, &ack).iter().map(|j| j.id).collect::<Vec<_>>(), vec![2, 3, 1]);
    }

    #[test]
    fn dismissing_and_clearing_take_cards_away() {
        let jobs = Card::of_jobs(&[job(1, "done", 100, 1), job(2, "running", 50, 0), job(3, "done", 300, 2)]);
        let ack = dismissed(&jobs, &Acknowledged { since: 20, ids: vec![99] }, 1);
        // an id the server no longer has is dropped
        assert_eq!(ack.ids, vec![1]);
        assert_eq!(cards(&jobs, &ack).iter().map(|j| j.id).collect::<Vec<_>>(), vec![2, 3]);
        let ack = cleared(&jobs, &ack);
        assert_eq!((ack.since, ack.ids.len()), (300, 0));
        assert_eq!(cards(&jobs, &ack).iter().map(|j| j.id).collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn a_subscription_check_that_found_nothing_is_not_news() {
        let mut quiet = job(1, "done", 100, 0);
        quiet.kind = JobKind::Subscription;
        assert!(cards(&[Card::of_job(&quiet)], &Acknowledged::default()).is_empty());
    }
}
