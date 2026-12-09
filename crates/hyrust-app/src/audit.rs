//! The management view's audit log (`AuditCard.tsx`, shown whole as the
//! web's audit page): what was done to reports, accounts and requests,
//! by whom, newest first. A line that can be put back has an undo.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Context, Layout, Margin, Rect, Sense, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::AuditEntry;
use hyrust_client::Client;

use crate::kit::paint::corner;
use crate::kit::text::{self, BOLD, REGULAR};
use crate::kit::{self, Button};
use crate::stats::{Date, date};

enum Msg {
    Log(Result<Vec<AuditEntry>, String>),
    Undone(Result<(), String>),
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
}

/// "Dec 8, 2026, 14:05": the moment of a line, in UTC.
fn moment(ms: u64) -> String {
    let secs = ms / 1000 % 86_400;
    format!("{}, {:02}:{:02} UTC", date(ms, Date::Long), secs / 3600, secs % 3600 / 60)
}

impl AuditPage {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let page = Self { client, tx, rx, log: None, asked: Instant::now(), busy: false, error: None, said: None };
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
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_reads_as_a_date_and_a_time() {
        // 2026-12-08T14:05:09Z
        assert_eq!(moment(1_796_688_000_000 + (14 * 3600 + 5 * 60 + 9) * 1000), "Dec 8, 2026, 14:05 UTC");
    }
}
