//! The bar over the low quality page (`QualityPage.tsx`). The quality
//! scan looks at every picture once and estimates how much it was blown
//! up; the page lists the ones whose detail is worth less than a chosen
//! size (small pictures and enlarged ones together), or the enlarged
//! ones alone. Under the bar it is an ordinary files page: tags narrow
//! it, and what is picked can be trashed, tagged or opened as anywhere.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{Align, Context, Layout, Rect, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::QualityStats;
use hyrust_client::Client;

use crate::kit::text::REGULAR;
use crate::kit::{self, Button};
use crate::search::{SearchPage, commas};

/// What a new low quality page lists.
pub const TERM: &str = "system:detail<600";
const SIZES: [f64; 7] = [300.0, 400.0, 600.0, 800.0, 1000.0, 1500.0, 2000.0];
const FACTORS: [f64; 5] = [1.5, 2.0, 3.0, 4.0, 6.0];

/// Whether a search term is one the bar chooses.
pub fn is_quality(term: &str) -> bool {
    term.starts_with("system:detail") || term.starts_with("system:enlarged")
}

/// The number a quality term compares with: 600 of `system:detail<600`.
fn number_of(term: &str) -> Option<f64> {
    let compare = |c: char| matches!(c, '<' | '>' | '=');
    term.trim_start_matches(|c| !compare(c)).trim_start_matches(compare).trim().parse().ok().filter(|n: &f64| *n > 0.0)
}

/// The choices of a select with the page's own number among them, in
/// order, and where that number is.
fn choices(usual: &[f64], number: f64) -> (Vec<f64>, usize) {
    let mut all = usual.to_vec();
    if !all.iter().any(|n| (*n - number).abs() < 1e-9) {
        all.push(number);
    }
    all.sort_by(f64::total_cmp);
    let at = all.iter().position(|n| (*n - number).abs() < 1e-9).unwrap_or(0);
    (all, at)
}

/// A number without a needless fraction: 2, 1.5.
fn plain(n: f64) -> String {
    if n.fract() == 0.0 { format!("{n:.0}") } else { n.to_string() }
}

pub struct QualityBar {
    client: Client,
    tx: mpsc::Sender<(Result<QualityStats, String>, Option<&'static str>)>,
    rx: mpsc::Receiver<(Result<QualityStats, String>, Option<&'static str>)>,
    stats: Option<QualityStats>,
    asked: Instant,
    busy: bool,
    /// How far the scan was, and whether it ran, when the list was last read.
    seen: Option<(u64, bool)>,
}

impl QualityBar {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let bar = Self { client, tx, rx, stats: None, asked: Instant::now(), busy: false, seen: None };
        bar.run(ctx, None, |c| c.quality_stats());
        bar
    }

    fn run(&self, ctx: &Context, say: Option<&'static str>, work: impl FnOnce(&Client) -> hyrust_client::Result<QualityStats> + Send + 'static) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send((work(&client).map_err(|e| e.to_string()), say));
            ctx.request_repaint();
        });
    }

    /// The bar across the top of `space`; gives the room left under it
    /// for the files page.
    pub fn ui(&mut self, ui: &mut Ui, space: Rect, page: &mut SearchPage) -> Rect {
        let ctx = ui.ctx().clone();
        while let Ok((stats, say)) = self.rx.try_recv() {
            self.busy = false;
            match stats {
                Ok(s) => {
                    // what is listed follows the scan: read again every so
                    // often while it runs, and once more when it ends
                    match self.seen {
                        Some((scanned, running)) if (running && !s.running) || s.scanned.saturating_sub(scanned) >= 200 || say == Some("quality scan stopped") => {
                            self.seen = Some((s.scanned, s.running));
                            page.reload(&ctx);
                        }
                        Some((scanned, _)) => self.seen = Some((scanned, s.running)),
                        None => self.seen = Some((s.scanned, s.running)),
                    }
                    self.stats = Some(s);
                    if let Some(say) = say {
                        page.say(say.to_string());
                    }
                }
                Err(e) => page.say(e),
            }
        }
        let running = self.stats.as_ref().is_some_and(|s| s.running);
        if running {
            if self.asked.elapsed() >= Duration::from_secs(2) {
                self.asked = Instant::now();
                self.run(&ctx, None, |c| c.quality_stats());
            }
            ctx.request_repaint_after(Duration::from_millis(500));
        }

        // a page whose term was taken out by hand gets it back: without
        // it this is every file
        let term = match page.terms().iter().find(|t| is_quality(t)) {
            Some(term) => term.clone(),
            None => {
                page.replace_terms(is_quality, TERM, &ctx);
                TERM.to_string()
            }
        };
        let by_detail = term.starts_with("system:detail");
        let number = number_of(&term).unwrap_or(if by_detail { 600.0 } else { 2.0 });
        let mut next: Option<String> = None;
        let (mut scan, mut stop) = (None, false);

        let t = kit::tokens(&ctx);
        // `.quality-bar`: margin 14px 24px 0
        let place = Rect::from_min_max(space.min + vec2(24.0, 14.0), pos2(space.right() - 24.0, space.bottom()));
        let used = ui
            .scope_builder(UiBuilder::new().max_rect(place), |ui| {
                kit::card(ui, 14.0, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let mut kind = usize::from(!by_detail);
                        if kit::select(ui, "quality-kind", &mut kind, &["little detail: small, or blown up", "blown up only"], 270.0) {
                            next = Some(if kind == 0 { TERM.to_string() } else { "system:enlarged>=2".to_string() });
                        }
                        if by_detail {
                            kit::say(ui, "detail worth less than", 13.0, REGULAR, t.muted);
                            let (all, mut at) = choices(&SIZES, number);
                            let names: Vec<String> = all.iter().map(|n| format!("{} px on the long side", commas(*n as u64))).collect();
                            let names: Vec<&str> = names.iter().map(String::as_str).collect();
                            if kit::select(ui, "quality-size", &mut at, &names, 230.0) {
                                next = Some(format!("system:detail<{}", plain(all[at])));
                            }
                        } else {
                            kit::say(ui, "enlarged at least", 13.0, REGULAR, t.muted);
                            let (all, mut at) = choices(&FACTORS, number);
                            let names: Vec<String> = all.iter().map(|n| format!("{}\u{d7}", plain(*n))).collect();
                            let names: Vec<&str> = names.iter().map(String::as_str).collect();
                            if kit::select(ui, "quality-factor", &mut at, &names, 110.0) {
                                next = Some(format!("system:enlarged>={}", plain(all[at])));
                            }
                        }
                        // `.quality-scan`, at the right: what the scan has done, and its buttons
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let s = self.stats.as_ref();
                            let (files, scanned) = s.map_or((0, 0), |s| (s.files, s.scanned));
                            let left = files.saturating_sub(scanned);
                            if running {
                                if ui.add(Button::new("stop").small().enabled(!self.busy)).clicked() {
                                    stop = true;
                                }
                                // never thinner than a sliver, so a scan that has just begun still shows
                                kit::progress(ui, Some((scanned as f32 / files.max(1) as f32).max(0.02)), Some(220.0));
                            } else {
                                if scanned > 0 {
                                    let again = ui.add(Button::new("scan again").small().enabled(!self.busy));
                                    kit::tooltip(ui, &again, "forget what was found and look at every file again");
                                    if again.clicked() {
                                        scan = Some(true);
                                    }
                                }
                                let rest = ui.add(Button::new(if scanned == 0 { "scan the library" } else { "scan the rest" }).small().primary().enabled(s.is_some() && left > 0 && !self.busy));
                                kit::tooltip(ui, &rest, "look at the files not seen yet; each picture is read once, so a large library takes a while");
                                if rest.clicked() {
                                    scan = Some(false);
                                }
                            }
                            let said = match s {
                                None => "\u{2026}".to_string(),
                                Some(_) if running => format!("scanning: {} of {} files looked at ({:.1}%)", commas(scanned), commas(files), 100.0 * scanned as f64 / files.max(1) as f64),
                                Some(_) if left > 0 => format!("{} of {} files not looked at yet: only scanned files are listed", commas(left), commas(files)),
                                Some(s) => format!("all {} files looked at \u{b7} {} look blown up", commas(files), commas(s.enlarged)),
                            };
                            kit::say(ui, &said, 12.0, REGULAR, t.muted);
                        });
                    });
                    kit::say(ui, "An estimate: a picture enlarged four times holds a quarter of its size in detail. Pictures that are soft everywhere (fog, a blurred photo) read as enlarged too.", 12.0, REGULAR, t.muted);
                });
            })
            .response
            .rect;

        if let Some(term) = next {
            page.replace_terms(is_quality, &term, &ctx);
        }
        if let Some(again) = scan {
            self.busy = true;
            self.asked = Instant::now();
            self.run(&ctx, Some("quality scan started"), move |c| c.quality_scan(again));
        }
        if stop {
            self.busy = true;
            self.run(&ctx, Some("quality scan stopped"), |c| c.quality_stop());
        }
        Rect::from_min_max(pos2(space.left(), used.bottom()), space.max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_terms_are_read_and_written() {
        assert!(is_quality(TERM) && is_quality("system:enlarged>=2") && !is_quality("system:inbox") && !is_quality("detail"));
        assert_eq!(number_of(TERM), Some(600.0));
        assert_eq!(number_of("system:enlarged>=1.5"), Some(1.5));
        assert_eq!(number_of("system:detail"), None);
        // a number typed by hand is offered among the usual ones, in order
        let (all, at) = choices(&SIZES, 700.0);
        assert_eq!((all.len(), at, all[at]), (8, 3, 700.0));
        assert_eq!(choices(&FACTORS, 2.0), (FACTORS.to_vec(), 1));
        assert_eq!((plain(2.0).as_str(), plain(1.5).as_str(), plain(1000.0).as_str()), ("2", "1.5", "1000"));
    }
}
