//! How the connection is, for the title's box: how long the server takes
//! to answer (asked every two seconds on a thread of its own) and, where
//! the server keeps it, when it was running (`GET /uptime`).
//!
//! Drawn in the room beside the title: the day behind in bars, green
//! where the server was up and red where it was not, and over them the
//! last few minutes of answer times as a line.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Context, Id, Rect, Sense, Shape, Stroke, Ui, pos2};
use hyrust_api_types::UptimeReport;

use crate::kit::text::{self, SEMIBOLD};
use crate::kit::tokens;
use crate::kit::{self};

/// Between two askings, and how many answers are kept (three minutes).
const EVERY: Duration = Duration::from_secs(2);
const KEPT: usize = 90;
/// How often the server's uptime is asked for again.
const UPTIME_EVERY: Duration = Duration::from_secs(300);
/// The time the bars cover.
const SPAN_MS: u64 = 86_400_000;

#[derive(Default)]
struct Heard {
    /// Milliseconds each answer took, oldest first; none where none came.
    pings: VecDeque<Option<f32>>,
    uptime: Option<UptimeReport>,
}

pub struct Pulse {
    heard: Arc<Mutex<Heard>>,
}

impl Pulse {
    /// Begin asking. `ping` asks the server something small and says
    /// whether it answered; `uptime` asks when it was running (none
    /// where the server does not say). The thread ends soon after this
    /// is dropped.
    pub fn start(ctx: &Context, ping: impl Fn() -> bool + Send + 'static, uptime: impl Fn() -> Option<UptimeReport> + Send + 'static) -> Self {
        let heard = Arc::new(Mutex::new(Heard::default()));
        let (theirs, ctx) = (Arc::downgrade(&heard), ctx.clone());
        std::thread::spawn(move || {
            let mut asked: Option<Instant> = None;
            loop {
                let began = Instant::now();
                let took = ping().then(|| began.elapsed().as_secs_f32() * 1000.0);
                // also right after the server comes back: it has a new run to tell of
                let report = (took.is_some() && asked.is_none_or(|at| at.elapsed() >= UPTIME_EVERY)).then(|| {
                    asked = Some(Instant::now());
                    uptime()
                });
                let Some(heard) = theirs.upgrade() else { return };
                {
                    let mut heard = heard.lock().unwrap_or_else(|p| p.into_inner());
                    heard.pings.push_back(took);
                    while heard.pings.len() > KEPT {
                        heard.pings.pop_front();
                    }
                    if let Some(Some(report)) = report {
                        heard.uptime = Some(report);
                    }
                    if took.is_none() {
                        asked = None;
                    }
                }
                drop(heard);
                ctx.request_repaint();
                std::thread::sleep(EVERY.saturating_sub(began.elapsed()));
            }
        });
        Self { heard }
    }

    /// Whether the server answers: not when the last two askings failed.
    pub fn up(&self) -> bool {
        let heard = self.heard.lock().unwrap_or_else(|p| p.into_inner());
        heard.pings.len() < 2 || heard.pings.iter().rev().take(2).any(Option::is_some)
    }

    /// What there is to draw, as it is now.
    pub fn view(&self) -> View {
        let heard = self.heard.lock().unwrap_or_else(|p| p.into_inner());
        View { pings: heard.pings.iter().copied().collect(), uptime: heard.uptime.clone() }
    }
}

pub struct View {
    pings: Vec<Option<f32>>,
    uptime: Option<UptimeReport>,
}

/// How much of each of `n` equal parts of the day before `now` the
/// server was up, oldest first; none for a part before its first record.
pub fn shares(report: &UptimeReport, n: usize) -> Vec<Option<f32>> {
    let (now, part) = (report.now_ms, SPAN_MS as f64 / n.max(1) as f64);
    let first = report.runs.iter().map(|r| r.started_ms).min().unwrap_or(now);
    (0..n)
        .map(|i| {
            let from = now as f64 - SPAN_MS as f64 + part * i as f64;
            let to = from + part;
            // known from the first record on; a part it begins in counts from there
            let known_from = from.max(first as f64);
            if known_from >= to {
                return None;
            }
            let up: f64 = report.runs.iter().map(|r| ((r.last_ms as f64).min(to) - (r.started_ms as f64).max(known_from)).max(0.0)).sum();
            Some((up / (to - known_from)).clamp(0.0, 1.0) as f32)
        })
        .collect()
}

fn lasting(ms: u64) -> String {
    let minutes = ms / 60_000;
    match minutes {
        0 => "<1 min".to_string(),
        1..60 => format!("{minutes} min"),
        60..2880 => format!("{} h {} min", minutes / 60, minutes % 60),
        _ => format!("{} d {} h", minutes / 1440, minutes % 1440 / 60),
    }
}

/// Draw `view` in `rect`: the bars, the line over them, and the last
/// answer's time at the right.
pub fn draw(ui: &mut Ui, rect: Rect, view: &View) {
    if rect.width() < 90.0 || rect.height() < 12.0 {
        return;
    }
    let t = kit::tokens(ui.ctx());
    // only watched for the pointer: taking the room would move the layout's
    // cursor back inside the title's box, and the tabs would touch it
    let response = ui.interact(rect, Id::unique("pulse"), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    let last = view.pings.last().copied().flatten();
    // the last answer's time, in the room kept for it at the right
    let label = match (view.pings.is_empty(), last) {
        (true, _) => String::new(),
        (_, Some(ms)) => format!("{} ms", ms.round().max(1.0) as u32),
        (_, None) => "no answer".to_string(),
    };
    let ink = if last.is_some() || view.pings.is_empty() { t.muted } else { t.danger };
    let g = text::line(ui.ctx(), &label, 12.0, SEMIBOLD, ink, text::NORMAL);
    let label_w = 62.0;
    painter.galley(pos2(rect.right() - g.size().x, rect.center().y - g.size().y / 2.0), g, ink);
    let graph = Rect::from_min_max(rect.min, pos2(rect.right() - label_w, rect.bottom()));

    // behind: the day in bars, as the server tells it
    let n = (graph.width() / 5.0).floor() as usize;
    let parts = view.uptime.as_ref().map(|report| shares(report, n));
    if let Some(parts) = &parts {
        for (i, share) in parts.iter().enumerate() {
            let x = graph.right() - 5.0 * (n - i) as f32;
            let bar = Rect::from_min_max(pos2(x, graph.top()), pos2(x + 3.5, graph.bottom()));
            let colour = match share {
                // strong enough to read on the dark card (it was 0.26, nearly
                // lost), soft enough for the answer times' line over it
                Some(share) => kit::paint::lerp(t.danger, kit::paint::lerp(tokens::STATE_GOOD, egui::Color32::WHITE, 0.12), share * share).gamma_multiply(if *share < 1.0 { 0.85 } else { 0.7 }),
                None => t.line,
            };
            painter.rect_filled(bar, 1.5, colour);
        }
    }

    // in front: the answer times, newest at the right
    let top = view.pings.iter().flatten().fold(0.0f32, |a, b| a.max(*b)).max(8.0) * 1.25;
    let step = graph.width() / (KEPT - 1) as f32;
    let at = |i: usize, ms: f32| pos2(graph.right() - step * (view.pings.len() - 1 - i) as f32, graph.bottom() - 2.0 - (ms / top) * (graph.height() - 5.0));
    let mut run: Vec<egui::Pos2> = Vec::new();
    let mut shapes = Vec::new();
    for (i, ping) in view.pings.iter().enumerate() {
        match ping {
            Some(ms) => run.push(at(i, *ms)),
            None => {
                if run.len() > 1 {
                    shapes.push(Shape::line(std::mem::take(&mut run), Stroke::new(1.6, t.text)));
                }
                run.clear();
                // no answer: a red mark on the ground
                let x = at(i, 0.0).x;
                shapes.push(Shape::line_segment([pos2(x, graph.bottom() - 6.0), pos2(x, graph.bottom())], Stroke::new(2.0, t.danger)));
            }
        }
    }
    if run.len() > 1 {
        shapes.push(Shape::line(run.clone(), Stroke::new(1.6, t.text)));
    }
    if let (Some(end), true) = (run.last(), last.is_some()) {
        shapes.push(Shape::circle_filled(*end, 2.6, t.accent));
    }
    painter.extend(shapes);

    if response.hovered() {
        let answered: Vec<f32> = view.pings.iter().flatten().copied().collect();
        let mut lines = Vec::new();
        if !answered.is_empty() {
            let mean = answered.iter().sum::<f32>() / answered.len() as f32;
            let lost = view.pings.len() - answered.len();
            lines.push(format!("ping {} ms avg{}", mean.round().max(1.0) as u32, if lost > 0 { format!(", {lost} lost") } else { String::new() }));
        }
        match (&view.uptime, &parts) {
            (Some(report), Some(_)) => {
                // of the day, or of as much of it as there is a record of
                let from = report.now_ms.saturating_sub(SPAN_MS);
                let known_from = report.runs.iter().map(|r| r.started_ms).min().unwrap_or(report.now_ms).max(from);
                let known = report.now_ms.saturating_sub(known_from);
                if known > 0 {
                    let up: u64 = report.runs.iter().map(|r| r.last_ms.min(report.now_ms).saturating_sub(r.started_ms.max(known_from))).sum();
                    let share = (up as f64 / known as f64 * 100.0).min(100.0);
                    lines.push(format!("{share:.1}% up over {}", if known_from == from { "24 h".to_string() } else { lasting(known) }));
                }
                if let Some(run) = report.runs.last() {
                    lines.push(format!("running {}", lasting(report.now_ms.saturating_sub(run.started_ms))));
                }
            }
            _ => lines.push("no uptime record (older server)".to_string()),
        }
        kit::tooltip(ui, &response, &lines.join("\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyrust_api_types::UptimeRun;

    #[test]
    fn the_day_is_shared_out_in_parts() {
        let now = 10 * SPAN_MS;
        let hour = SPAN_MS / 24;
        // up from 12 hours ago for 3 hours, down for 3, up since
        let report = UptimeReport { now_ms: now, runs: vec![UptimeRun { started_ms: now - 12 * hour, last_ms: now - 9 * hour }, UptimeRun { started_ms: now - 6 * hour, last_ms: now }] };
        let parts = shares(&report, 8);
        // parts of three hours: four before the first record, then up, down, up, up
        assert_eq!(parts, vec![None, None, None, None, Some(1.0), Some(0.0), Some(1.0), Some(1.0)]);
    }

    #[test]
    fn a_part_the_record_begins_in_counts_from_there() {
        let now = 10 * SPAN_MS;
        let report = UptimeReport { now_ms: now, runs: vec![UptimeRun { started_ms: now - SPAN_MS / 4, last_ms: now }] };
        assert_eq!(shares(&report, 2), vec![None, Some(1.0)]);
    }
}
