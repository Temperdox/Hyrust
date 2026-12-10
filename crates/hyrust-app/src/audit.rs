//! The management view's audit log (`AuditCard.tsx`, shown whole as the
//! web's audit page): what was done to reports, accounts and requests,
//! by whom, newest first. A line that can be put back has an undo.
//!
//! Beside it, the server's own log, and at the top of the page the level
//! the server writes it at: errors, warnings, info for admins; verbose
//! and everything for the owner alone (the server keeps those lines from
//! anyone else too).

use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Context, Layout, Margin, Rect, Sense, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{AuditEntry, LOG_LEVELS, OWNER_LOG_LEVEL, ServerLog};
use hyrust_client::Client;

use crate::kit::paint::corner;
use crate::kit::text::{self, BOLD, REGULAR};
use crate::kit::{self, Button};
use crate::stats::{Date, date};

enum Msg {
    Log(Result<Vec<AuditEntry>, String>),
    Undone(Result<(), String>),
    Server(Result<ServerLog, String>),
}

/// How a server log line's level stands among `LOG_LEVELS`.
fn line_rank(line: &str) -> usize {
    match line.split_whitespace().nth(1) {
        Some("ERROR") => 0,
        Some("WARN") => 1,
        Some("DEBUG") => 3,
        Some("TRACE") => 4,
        _ => 2,
    }
}

pub struct AuditPage {
    client: Client,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    /// None while it is read; an error when this key may not read it.
    log: Option<Result<Vec<AuditEntry>, String>>,
    asked: Instant,
    busy: bool,
    error: Option<String>,
    said: Option<&'static str>,
    /// The server's log is shown, not the audit log.
    server: bool,
    server_log: Option<Result<ServerLog, String>>,
    server_asked: Option<Instant>,
}

/// "Dec 8, 2026, 14:05": the moment of a line, in UTC.
fn moment(ms: u64) -> String {
    let secs = ms / 1000 % 86_400;
    format!("{}, {:02}:{:02} UTC", date(ms, Date::Long), secs / 3600, secs % 3600 / 60)
}

impl AuditPage {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let page = Self { client, tx, rx, log: None, asked: Instant::now(), busy: false, error: None, said: None, server: false, server_log: None, server_asked: None };
        page.run(ctx, |c| Msg::Log(c.audit().map_err(|e| e.to_string())));
        page
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&client));
            ctx.request_repaint();
        });
    }

    pub fn status(&self) -> String {
        if self.server {
            return match &self.server_log {
                Some(Ok(l)) => format!("server log: written at {}, {} lines kept", l.level, l.lines.len()),
                _ => "server log".to_string(),
            };
        }
        match (&self.said, &self.log) {
            (Some(said), _) => (*said).to_string(),
            (None, Some(Ok(log))) => format!("audit log: {} lines", log.len()),
            _ => "audit log".to_string(),
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        let ctx = ui.ctx().clone();
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log(log) => {
                    // a failed re-read leaves the lines that are there
                    if log.is_ok() || !matches!(self.log, Some(Ok(_))) {
                        self.log = Some(log);
                    }
                }
                Msg::Undone(done) => {
                    self.busy = false;
                    match done {
                        Ok(()) => (self.error, self.said) = (None, Some("undone")),
                        Err(e) => self.error = Some(e),
                    }
                    self.asked = Instant::now();
                    self.run(&ctx, |c| Msg::Log(c.audit().map_err(|e| e.to_string())));
                }
                Msg::Server(got) => {
                    self.busy = false;
                    match got {
                        Ok(l) => (self.server_log, self.error) = (Some(Ok(l)), None),
                        // a refused level leaves the log there and says why
                        Err(e) if matches!(self.server_log, Some(Ok(_))) => self.error = Some(e),
                        Err(e) => self.server_log = Some(Err(e)),
                    }
                }
            }
        }
        // the server's log moves quickly: read again every few seconds while shown
        if self.server && self.server_asked.is_none_or(|at| at.elapsed() >= Duration::from_secs(3)) {
            self.server_asked = Some(Instant::now());
            self.run(&ctx, |c| Msg::Server(c.server_log(1000).map_err(|e| e.to_string())));
        }
        if self.server {
            ctx.request_repaint_after(Duration::from_secs(3));
        }
        // others act too: the log is read again every half minute
        if self.asked.elapsed() >= Duration::from_secs(30) {
            self.asked = Instant::now();
            self.run(&ctx, |c| Msg::Log(c.audit().map_err(|e| e.to_string())));
        }
        ctx.request_repaint_after(Duration::from_secs(30));

        let t = kit::tokens(&ctx);
        let mut undo = None;
        // `.audit-page`: padding 6px 24px 8px
        let inner = Rect::from_min_max(space.min + vec2(24.0, 6.0), space.max - vec2(24.0, 8.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            kit::scroll::page(ui, "audit", |ui| {
                ui.add_space(12.0);
                // the top of the page: which log, and the server's level
                let mut level_to = None;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let mut which = usize::from(self.server);
                    if kit::segmented(ui, "audit-which", &mut which, &["audit log", "server log"]) {
                        self.server = which == 1;
                        self.error = None;
                        self.server_asked = None;
                    }
                    if self.server
                        && let Some(Ok(l)) = &self.server_log
                    {
                        let n = if l.owner { LOG_LEVELS.len() } else { OWNER_LOG_LEVEL };
                        let mut at = LOG_LEVELS.iter().position(|x| *x == l.level).unwrap_or(2).min(n - 1);
                        kit::say(ui, "level", 12.5, REGULAR, t.muted);
                        if kit::select(ui, "server-log-level", &mut at, &LOG_LEVELS[..n], 150.0) && !self.busy {
                            level_to = Some(LOG_LEVELS[at]);
                        }
                        if !l.owner {
                            kit::say(ui, "verbose and everything are the owner's", 12.0, REGULAR, t.muted);
                        }
                    }
                });
                if let Some(level) = level_to {
                    self.busy = true;
                    self.run(&ctx, move |c| Msg::Server(c.set_log_level(level).map_err(|e| e.to_string())));
                }
                ui.add_space(10.0);
                if self.server {
                    self.server_card(ui, &t);
                    ui.add_space(48.0);
                    return;
                }
                kit::card(ui, 16.0, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        kit::say(ui, "audit log", 14.0, BOLD, t.text);
                        if let Some(Ok(log)) = &self.log {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| kit::say(ui, &log.len().to_string(), 13.0, REGULAR, t.muted));
                        }
                    });
                    ui.add_space(6.0);
                    let log = match &self.log {
                        None => return drop(kit::say(ui, "loading", 12.5, REGULAR, t.muted)),
                        Some(Err(_)) => return drop(kit::say(ui, "the audit log is for admins, the owner and those who review reported posts", 12.5, REGULAR, t.muted)),
                        Some(Ok(log)) => log,
                    };
                    if log.is_empty() {
                        kit::say(ui, "nothing has been logged yet", 12.5, REGULAR, t.muted);
                    }
                    for l in log {
                        // `.audit-rows li`: 78px, the words, when, 56px for the undo
                        egui::Frame::NONE.fill(t.card_soft).corner_radius(corner(10.0)).inner_margin(Margin::symmetric(10, 7)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                ui.set_min_height(30.0);
                                let tint = match l.kind.as_str() {
                                    "accounts" => Color32::from_rgb(0x7c, 0x8c, 0xff).gamma_multiply(0.22),
                                    "requests" => Color32::from_rgb(0xf0, 0xa9, 0x4a).gamma_multiply(0.24),
                                    _ => t.accent.gamma_multiply(0.18),
                                };
                                let g = text::line(ui.ctx(), &l.kind, 11.0, REGULAR, t.text, 1.3);
                                let (cell, _) = ui.allocate_exact_size(vec2(78.0, 20.0), Sense::hover());
                                let pill = Rect::from_min_size(cell.min, vec2((g.size().x + 16.0).min(78.0), 20.0));
                                ui.painter().rect_filled(pill, 10.0, tint);
                                ui.painter().with_clip_rect(pill).galley(pos2(pill.left() + 8.0, pill.center().y - g.size().y / 2.0), g, t.text);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 10.0;
                                    let (slot, _) = ui.allocate_exact_size(vec2(56.0, 28.0), Sense::hover());
                                    if l.can_undo && ui.put(slot, Button::new("undo").small().enabled(!self.busy)).clicked() {
                                        undo = Some(l.id);
                                    }
                                    kit::say(ui, &moment(l.at_ms), 12.0, REGULAR, t.muted);
                                    // what is left is the words': who, what, and whether it was undone
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        let faded = |c: Color32| if l.undone_ms.is_some() { c.gamma_multiply(0.6) } else { c };
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        kit::say(ui, &l.actor, 12.5, BOLD, faded(t.text));
                                        let mut words = l.summary.clone();
                                        if l.undone_ms.is_some() {
                                            words.push_str(&format!(" (undone by {})", l.undone_by.as_deref().unwrap_or("someone")));
                                        }
                                        let g = text::line(ui.ctx(), &words, 12.5, REGULAR, t.text, 1.3);
                                        let (rect, response) = ui.allocate_exact_size(vec2(g.size().x.min(ui.available_width()), g.size().y), Sense::hover());
                                        let cut = g.size().x > rect.width() + 0.5;
                                        ui.painter().with_clip_rect(rect).galley(rect.min, g, faded(t.text));
                                        if cut {
                                            kit::tooltip(ui, &response, &words);
                                        }
                                    });
                                });
                            });
                        });
                    }
                    if let Some(e) = &self.error {
                        ui.add_space(6.0);
                        kit::say(ui, e, 12.5, REGULAR, t.danger);
                    }
                });
                ui.add_space(48.0);
            });
        });
        if let Some(id) = undo {
            self.busy = true;
            self.said = None;
            self.run(&ctx, move |c| Msg::Undone(c.undo_audit(id).map_err(|e| e.to_string())));
        }
    }
}

impl AuditPage {
    /// The server's log, newest first, coloured by level.
    fn server_card(&self, ui: &mut Ui, t: &kit::Tokens) {
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let log = match &self.server_log {
                None => return drop(kit::say(ui, "loading", 12.5, REGULAR, t.muted)),
                Some(Err(e)) => return drop(kit::say(ui, &format!("the server's log is for admins and the owner ({e})"), 12.5, REGULAR, t.muted)),
                Some(Ok(l)) => l,
            };
            let shown = LOG_LEVELS.iter().position(|x| *x == log.level).unwrap_or(2);
            let lines: Vec<&String> = log.lines.iter().rev().filter(|l| line_rank(l) <= shown.max(2)).collect();
            ui.horizontal(|ui| {
                kit::say(ui, "server log, newest first", 14.0, BOLD, t.text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| kit::say(ui, &lines.len().to_string(), 13.0, REGULAR, t.muted));
            });
            ui.add_space(6.0);
            if let Some(e) = &self.error {
                kit::say(ui, e, 12.5, REGULAR, t.danger);
                ui.add_space(4.0);
            }
            if lines.is_empty() {
                kit::say(ui, "nothing logged yet", 12.5, REGULAR, t.muted);
            }
            for l in lines {
                let colour = match line_rank(l) {
                    0 => t.danger,
                    1 => kit::tokens::STATE_PAUSED,
                    2 => t.text,
                    _ => t.muted,
                };
                let g = text::wrapped_mono(ui.ctx(), l, 12.0, colour, ui.available_width());
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
                ui.painter().galley(rect.min, g, colour);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_reads_as_a_date_and_a_time() {
        // 2026-12-08T14:05:09Z
        assert_eq!(moment(1_796_688_000_000 + (14 * 3600 + 5 * 60 + 9) * 1000), "Dec 8, 2026, 14:05 UTC");
    }
}
