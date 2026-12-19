//! The Server page: the Hyrust server this app hosts on this computer. It
//! starts and stops it, says what it is doing and how other devices (a
//! phone on the same network, or anywhere through Tailscale or a forwarded
//! port) reach it, holds its settings (who can connect, HTTPS, ports, what
//! happens when the app opens and closes) and shows its log. The web app
//! has no such page: it is built from the kit, not copied.

use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Layout, Rect, Sense, Ui, UiBuilder, pos2, vec2};

use crate::config::Host;
use crate::daemon::Up;
use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD, SMALL};
use crate::kit::{self, Button, Field, State, Tokens, tokens};

/// What was pressed on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Start,
    Stop,
    /// Stop it and start it again with the settings as they are now.
    Restart,
    /// Back to the connect page (only where the page was opened from there).
    Back,
}

/// What the shell knows of the server, for the page to show.
pub struct Facts<'a> {
    pub running: bool,
    pub starting: bool,
    pub stopping: bool,
    pub up: Option<Up>,
    pub since: Option<Instant>,
    pub error: Option<&'a str>,
    /// The app's data folder: the log and the admin key are there.
    pub data: &'a Path,
    /// The settings the running server was started with.
    pub applied: Option<&'a Host>,
    pub fingerprint: Option<String>,
    /// Drawn on the connect page (no rail): with a way back.
    pub door: bool,
}

/// One of this computer's addresses, and what it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub ip: std::net::Ipv4Addr,
    pub on: String,
    pub tailscale: bool,
}

#[derive(Default)]
pub struct ServerPage {
    log: Vec<String>,
    log_read: Option<Instant>,
    addresses: Vec<Address>,
    addresses_read: Option<Instant>,
    /// The ports as typed, kept apart from the numbers until they are ones.
    ports: Option<[String; 4]>,
    copied: Option<(String, Instant)>,
}

impl ServerPage {
    /// Draw the page in `space`. Gives what was pressed, and whether a
    /// setting changed (for the shell to save).
    pub fn ui(&mut self, ui: &mut Ui, space: Rect, host: &mut Host, library: &mut String, f: &Facts) -> (Option<Press>, bool) {
        let ctx = ui.ctx().clone();
        let t = tokens(&ctx);
        self.refresh(f);
        // a running server's page changes by itself (uptime, the log)
        ctx.request_repaint_after(Duration::from_secs(2));
        let mut press = None;
        let mut changed = false;
        let inner = Rect::from_min_max(space.min + vec2(24.0, 6.0), space.max - vec2(24.0, 8.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            kit::scroll::page(ui, "server-page", |ui| {
                // room at the right for the scroll bar, clear of the cards
                ui.set_max_width(ui.available_width() - 14.0);
                ui.add_space(12.0);
                ui.spacing_mut().item_spacing.y = 16.0;
                let wide = ui.available_width() >= 1000.0;
                // where the page begins, scrolled or not: the log fills what
                // is left of the window under the cards above it
                let page_top = ui.max_rect().top();
                if wide {
                    let w = (ui.available_width() - 16.0) / 2.0;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 16.0;
                        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 16.0;
                            self.left(ui, &t, host, library, f, &mut press, &mut changed);
                        });
                        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 16.0;
                            self.settings(ui, &t, host, f, &mut changed);
                        });
                    });
                } else {
                    self.left(ui, &t, host, library, f, &mut press, &mut changed);
                    self.settings(ui, &t, host, f, &mut changed);
                }
                // the page's whole width: its lines are long
                self.log(ui, &t, f, page_top, inner.height());
                ui.add_space(48.0);
            });
        });
        (press, changed)
    }

    /// What the status bar says while the page is open.
    pub fn status(f: &Facts) -> String {
        match (f.running, f.starting, f.stopping) {
            (_, true, _) => "the server is starting".into(),
            (_, _, true) => "the server is stopping safely".into(),
            (true, ..) => f.since.map_or("the server is running".into(), |s| format!("the server has run for {}", long(s.elapsed()))),
            _ => "the server is stopped".into(),
        }
    }

    fn refresh(&mut self, f: &Facts) {
        if self.log_read.is_none_or(|at| at.elapsed() > Duration::from_secs(2)) {
            self.log = tail(&f.data.join("hyrustd.log"), 64 * 1024, 300);
            self.log_read = Some(Instant::now());
        }
        if self.addresses_read.is_none_or(|at| at.elapsed() > Duration::from_secs(20)) {
            self.addresses = local_addresses();
            self.addresses_read = Some(Instant::now());
        }
    }

    // --------------------------------------------------------------- cards

    /// The server itself, who reaches it, and at which addresses.
    #[allow(clippy::too_many_arguments)]
    fn left(&mut self, ui: &mut Ui, t: &Tokens, host: &mut Host, library: &mut String, f: &Facts, press: &mut Option<Press>, changed: &mut bool) {
        self.state_card(ui, t, host, library, f, press);
        self.reach(ui, t, host, f, changed);
        self.addresses(ui, t, host, f);
    }

    fn state_card(&mut self, ui: &mut Ui, t: &Tokens, host: &Host, library: &mut String, f: &Facts, press: &mut Option<Press>) {
        kit::card(ui, 18.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            if head(ui, t, "This computer's server", f.door.then_some("Back")) {
                *press = Some(Press::Back);
            }
            ui.horizontal_wrapped(|ui| {
                let (label, state) = match (f.running, f.starting, f.stopping) {
                    (_, true, _) => ("starting", State::Busy),
                    (_, _, true) => ("stopping", State::Busy),
                    (true, ..) => ("running", State::Good),
                    _ => ("stopped", State::Waiting),
                };
                kit::state_pill(ui, label, state);
                kit::status_text(ui, &Self::status(f));
            });
            let busy = f.starting || f.stopping;
            if f.running {
                pair(ui, t, "library", &host.library.display().to_string(), true);
                let up = f.up.unwrap_or_default();
                let on = |b: bool| if b { "" } else { " (not answering)" };
                pair(ui, t, "management", &format!("{}://127.0.0.1:{}{}", host.scheme(), host.api_port, on(up.hyrust)), true);
                pair(ui, t, "booru", &format!("{}://127.0.0.1:{}{}", host.scheme(), host.booru_port, on(up.booru)), true);
                pair(ui, t, "Hydrus API", &format!("port {}", host.hydrus_port), false);
            } else {
                kit::labelled_field(ui, "Library folder", Field::new(library).hint("a folder for the library; made if it is not there").enabled(!busy));
                note(ui, t, "The server keeps the library here: the files, their thumbnails and the database. A Hydrus library is brought in from the management page once the server runs.");
            }
            if let Some(e) = f.error {
                kit::connect::error(ui, e);
            }
            let pending = f.running && f.applied.is_some_and(|a| a != host);
            if pending {
                note(ui, t, "Settings changed since it started: restart it to use them.");
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if f.running {
                    if pending && ui.add(Button::new("Restart to apply").primary().enabled(!busy)).clicked() {
                        *press = Some(Press::Restart);
                    }
                    let stop = ui.add(Button::new(if f.stopping { "Stopping\u{2026}" } else { "Stop the server" }).danger().enabled(!busy));
                    kit::tooltip(ui, &stop, "requests under way finish, running jobs stop at a safe point and carry on at the next start");
                    if stop.clicked() {
                        *press = Some(Press::Stop);
                    }
                } else if ui.add(Button::new(if f.starting { "Starting\u{2026}" } else { "Start the server" }).primary().enabled(!busy && !library.trim().is_empty())).clicked() {
                    *press = Some(Press::Start);
                }
            });
        });
    }

    fn reach(&mut self, ui: &mut Ui, t: &Tokens, host: &mut Host, f: &Facts, changed: &mut bool) {
        kit::card(ui, 18.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            head(ui, t, "Who can connect", None);
            let mut at = usize::from(host.others);
            if kit::segmented(ui, "server-reach", &mut at, &["This computer only", "Other devices too"]) {
                host.others = at == 1;
                *changed = true;
            }
            if host.others {
                note(ui, t, "Phones, tablets and other computers connect with an access key or an account. The first admin key is made when the server starts this way, and kept in:");
                pair(ui, t, "admin key", &f.data.join("admin-key.txt").display().to_string(), true);
                *changed |= kit::checkbox(ui, &mut host.discovery, "Let apps find this server by its name alone").changed();
                note(
                    ui,
                    t,
                    &if host.discovery {
                        format!("Someone types only this computer's name or address: their app asks port {} which ports the server is on. Off, they type the port too, and the booru does not tell where the management page is.", host.discovery_port)
                    } else {
                        "Undiscoverable: only those who know the ports find the server.".to_string()
                    },
                );
                warn(ui, t, "From outside your home: Tailscale reaches this computer privately, with no ports opened. Forwarding a port on your router instead puts the server on the open internet, where anyone can try to sign in: then use HTTPS, accounts with strong passwords, and forward the booru's port only, never the management one.");
            } else {
                note(ui, t, "Only this computer: no key or sign-in is asked for, and nothing else on the network can reach it.");
            }
        });
    }

    fn addresses(&mut self, ui: &mut Ui, t: &Tokens, host: &Host, f: &Facts) {
        if !host.others {
            return;
        }
        kit::card(ui, 18.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            head(ui, t, "Addresses for other devices", None);
            if !f.running {
                note(ui, t, "Once the server runs, other devices reach it at these addresses.");
            }
            if self.addresses.is_empty() {
                note(ui, t, "This computer has no network address right now.");
            }
            let addresses = self.addresses.clone();
            for a in &addresses {
                let on = match (a.tailscale, a.on.to_ascii_lowercase().contains("tailscale")) {
                    (true, true) => "Tailscale: from anywhere, on your tailnet".to_string(),
                    (true, false) => format!("{} (Tailscale: from anywhere, on your tailnet)", a.on),
                    _ => a.on.clone(),
                };
                kit::say(ui, &on, SMALL, SEMIBOLD, t.muted);
                for (what, port) in [("booru", host.booru_port), ("management", host.api_port)] {
                    let url = format!("{}://{}:{}", host.scheme(), a.ip, port);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let g = text::line(ui.ctx(), what, 12.5, REGULAR, t.muted, 1.3);
                        let (rect, _) = ui.allocate_exact_size(vec2(90.0, g.size().y), Sense::hover());
                        ui.painter().galley(rect.min, g, t.muted);
                        let g = text::mono(ui.ctx(), &url, 12.5, REGULAR, t.text, 1.3, 0.0);
                        let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                        ui.painter().galley(rect.min, g, t.text);
                        let copied = self.copied.as_ref().is_some_and(|(u, at)| *u == url && at.elapsed() < Duration::from_secs(2));
                        if ui.add(Button::new(if copied { "copied" } else { "copy" }).small()).clicked() {
                            crate::clip::text(ui.ctx(), url.clone(), "address copied");
                            self.copied = Some((url, Instant::now()));
                        }
                    });
                }
            }
            if host.https && host.tls_cert.trim().is_empty() {
                note(ui, t, "With the certificate made here, a phone's browser warns once. To be sure it is this server, compare the fingerprint the browser shows with:");
                pair(ui, t, "SHA-256", &f.fingerprint.as_deref().map_or("known once the server runs".into(), pairs), true);
            }
        });
    }

    fn settings(&mut self, ui: &mut Ui, t: &Tokens, host: &mut Host, f: &Facts, changed: &mut bool) {
        kit::card(ui, 18.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            head(ui, t, "HTTPS", None);
            *changed |= kit::checkbox(ui, &mut host.https, "Serve HTTPS").changed();
            if host.https {
                note(ui, t, "Leave both empty for a certificate made here: this app trusts it, browsers warn about it once. Your own (from Tailscale or Let's Encrypt, say) needs both files, in PEM.");
                *changed |= kit::labelled_field(ui, "Certificate file", Field::new(&mut host.tls_cert).hint("optional: the path to fullchain.pem")).changed();
                *changed |= kit::labelled_field(ui, "Private key file", Field::new(&mut host.tls_key).hint("optional: the path to privkey.pem")).changed();
                if host.tls_cert.trim().is_empty() != host.tls_key.trim().is_empty() {
                    kit::connect::error(ui, "the certificate and its key go together: give both, or neither");
                }
            } else {
                note(ui, t, "Plain HTTP is fine on this computer and at home. Over the internet, through a forwarded port, use HTTPS.");
            }
        });
        kit::card(ui, 18.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            head(ui, t, "Ports", None);
            let ports = self.ports.get_or_insert_with(|| [host.api_port, host.booru_port, host.hydrus_port, host.discovery_port].map(|p| p.to_string()));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let w = ((ui.available_width() - 36.0) / 4.0).max(80.0);
                let targets = [&mut host.api_port, &mut host.booru_port, &mut host.hydrus_port, &mut host.discovery_port];
                for ((label, typed), port) in ["management", "booru", "Hydrus API", "discovery"].into_iter().zip(ports.iter_mut()).zip(targets) {
                    let r = kit::labelled_field(ui, label, Field::new(typed).width(w).enabled(!f.starting && !f.stopping));
                    if r.changed()
                        && let Ok(n) = typed.trim().parse::<u16>()
                        && n >= 1024
                    {
                        *port = n;
                        *changed = true;
                    }
                }
            });
            let mut seen = [host.api_port, host.booru_port, host.hydrus_port, host.discovery_port];
            seen.sort_unstable();
            if seen.windows(2).any(|w| w[0] == w[1]) {
                kit::connect::error(ui, "each listener needs a port of its own");
            }
            note(ui, t, "From 1024 to 65535. The Hydrus API is for Hydrus's own tools (Hydrus Companion, the web browser add-ons). Discovery is where apps ask which ports the others are on.");
        });
        kit::card(ui, 18.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            head(ui, t, "When the app opens and closes", None);
            *changed |= kit::checkbox(ui, &mut host.on_start, "Start the server when the app opens").changed();
            *changed |= crate::startup::controls(ui, &mut host.on_start, f.data);
            if crate::tray::HAS_TRAY {
                *changed |= kit::checkbox(ui, &mut host.stop_on_close, "Stop the server when the window closes").changed();
                note(
                    ui,
                    t,
                    if host.stop_on_close {
                        "Closing the window stops the server safely first, then the app."
                    } else {
                        "Closing the window leaves the server running, with an icon in the tray to open the app again or stop it."
                    },
                );
            } else {
                note(ui, t, "Closing the window stops the server safely first.");
            }
        });
    }

    fn log(&mut self, ui: &mut Ui, t: &Tokens, f: &Facts, page_top: f32, window: f32) {
        kit::card(ui, 18.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            head(ui, t, "Log", None);
            pair(ui, t, "file", &f.data.join("hyrustd.log").display().to_string(), true);
            if self.log.is_empty() {
                note(ui, t, "Nothing logged yet.");
                return;
            }
            let row = text::mono_line(LOG_SIZE);
            let lines = &self.log;
            // a terminal: its own darker ground, the lines in colour by part
            egui::Frame::NONE.fill(t.canvas).stroke(egui::Stroke::new(1.0, t.line)).corner_radius(kit::paint::corner(12.0)).inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let tall = (window - (ui.cursor().top() - page_top) - 32.0).max(LOG_HEIGHT);
                // `min_scrolled_height`: in a column that has no height of its
                // own yet, egui would make it 64 points, two lines (the owner,
                // 2026-12-17)
                egui::ScrollArea::vertical().id_salt("server-log").max_height(tall).min_scrolled_height(tall).stick_to_bottom(true).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for l in lines {
                        let g = ui.ctx().fonts_mut(|f| f.layout_job(log_line(l, t, ui.available_width() - 14.0)));
                        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y.max(row)), Sense::hover());
                        ui.painter().galley(pos2(rect.left(), rect.top()), g, t.text);
                    }
                });
            });
        });
    }
}

// ------------------------------------------------------------ the parts

/// The log's text size, and the least height it may grow to before it
/// scrolls (more when the window has the room).
const LOG_SIZE: f32 = 14.5;
const LOG_HEIGHT: f32 = 520.0;

/// One log line laid out in a terminal's colours: the time dim, the level
/// in its own colour, where it came from muted, a field's name tinted, and
/// the message bright. An error's report (`Error:`, `Caused by:` and the
/// lines under them) reads in red and amber.
fn log_line(line: &str, t: &Tokens, width: f32) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let format = |c: egui::Color32| TextFormat { font_id: text::mono_font(LOG_SIZE, false), line_height: Some(text::mono_line(LOG_SIZE)), color: c, ..TextFormat::default() };
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    job.wrap.break_anywhere = true;
    let (red, amber, green, blue) = (State::Failed.color(t), State::Paused.color(t), State::Good.color(t), State::Busy.color(t));
    let trimmed = line.trim_start();
    // an error's report, as anyhow prints one
    if trimmed.starts_with("Error:") || trimmed.starts_with("error:") || trimmed.starts_with("thread '") {
        job.append(line, 0.0, format(red));
        return job;
    }
    if trimmed.starts_with("Caused by:") {
        job.append(line, 0.0, format(amber));
        return job;
    }
    let mut rest = line;
    // the time: 2026-12-15T10:00:00.123456Z
    if let Some((stamp, after)) = rest.find(' ').map(|at| rest.split_at(at))
        && stamp.len() >= 19
        && stamp.as_bytes()[0].is_ascii_digit()
        && stamp.contains('T')
    {
        job.append(stamp, 0.0, format(t.muted.gamma_multiply(0.75)));
        rest = after;
    } else if line.starts_with(char::is_whitespace) {
        // a report's lines under its head
        job.append(line, 0.0, format(t.text_soft));
        return job;
    }
    // the level
    let spaces = rest.len() - rest.trim_start().len();
    let (level, after) = rest[spaces..].split_at(rest[spaces..].find(' ').unwrap_or(rest.len() - spaces));
    let level_colour = match level {
        "ERROR" => Some(red),
        "WARN" => Some(amber),
        "INFO" => Some(green),
        "DEBUG" => Some(blue),
        "TRACE" => Some(t.accent),
        _ => None,
    };
    let Some(level_colour) = level_colour else {
        job.append(rest, 0.0, format(t.text));
        return job;
    };
    job.append(&rest[..spaces], 0.0, format(t.text));
    job.append(level, 0.0, format(level_colour));
    rest = after;
    // where it came from: `hyrust_api::thing:` (and any span before it)
    let lead = rest.len() - rest.trim_start().len();
    if let Some(end) = rest[lead..].find(": ").map(|at| lead + at).filter(|&at| !rest[lead..at].contains(' ') || rest[lead..at].contains("::")) {
        job.append(&rest[..lead], 0.0, format(t.text));
        job.append(&rest[lead..=end], 0.0, format(t.muted));
        rest = &rest[end + 1..];
    }
    // the message, a field's name (`name=`) tinted
    let message = if level == "ERROR" { red } else if level == "WARN" { amber } else { t.text };
    let mut word_start = true;
    let mut from = 0;
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if word_start && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
            let mut j = i;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'.') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                job.append(&rest[from..i], 0.0, format(message));
                job.append(&rest[i..=j], 0.0, format(t.accent_2));
                from = j + 1;
                i = j + 1;
                word_start = false;
                continue;
            }
            i = j;
            word_start = false;
            continue;
        }
        word_start = bytes[i] == b' ';
        i += 1;
    }
    job.append(&rest[from..], 0.0, format(message));
    job
}

/// A card's head: the title, a link at the right if any (pressed?), a line.
fn head(ui: &mut Ui, t: &Tokens, title: &str, link: Option<&str>) -> bool {
    let pressed = ui
        .horizontal(|ui| {
            ui.set_min_height(26.0);
            kit::say(ui, title, 14.0, BOLD, t.text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| link.is_some_and(|l| ui.add(Button::new(l).small()).clicked())).inner
        })
        .inner;
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(line.expand2(vec2(18.0, 0.0)), 0.0, t.line);
    pressed
}

fn note(ui: &mut Ui, t: &Tokens, words: &str) {
    let g = text::wrapped(ui.ctx(), words, 12.5, REGULAR, t.muted, 1.45, ui.available_width());
    let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(rect.min, g, t.muted);
}

fn warn(ui: &mut Ui, t: &Tokens, words: &str) {
    egui::Frame::NONE.fill(kit::faded(State::Paused.color(t), 0.12, t.card)).corner_radius(10.0).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let g = text::wrapped(ui.ctx(), words, 12.5, REGULAR, t.text, 1.45, ui.available_width());
        let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
        ui.painter().galley(rect.min, g, t.text);
    });
}

/// A name at the left and what it is beside it, in code when it is one.
fn pair(ui: &mut Ui, t: &Tokens, name: &str, value: &str, code: bool) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let g = text::line(ui.ctx(), name, 12.5, REGULAR, t.muted, 1.3);
        let (rect, _) = ui.allocate_exact_size(vec2(90.0, g.size().y), Sense::hover());
        ui.painter().galley(rect.min, g, t.muted);
        let width = ui.available_width();
        let g = if code { text::wrapped_mono(ui.ctx(), value, 12.5, t.text, width) } else { text::wrapped(ui.ctx(), value, 12.5, REGULAR, t.text, 1.3, width) };
        let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
        ui.painter().galley(rect.min, g, t.text);
    });
}

/// A fingerprint as browsers show it: pairs of capitals between colons.
fn pairs(fp: &str) -> String {
    fp.as_bytes().chunks(2).map(|c| String::from_utf8_lossy(c).to_ascii_uppercase()).collect::<Vec<_>>().join(":")
}

/// How long, in words: "3 h 12 min", "4 min", "20 s".
fn long(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        3600..86_400 => format!("{} h {} min", s / 3600, s % 3600 / 60),
        _ => format!("{} d {} h", s / 86_400, s % 86_400 / 3600),
    }
}

/// The last `lines` lines in the last `bytes` of a log, colour codes taken out.
fn tail(path: &Path, bytes: u64, lines: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else { return Vec::new() };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let from = len.saturating_sub(bytes);
    if file.seek(SeekFrom::Start(from)).is_err() {
        return Vec::new();
    }
    let mut raw = Vec::new();
    if file.take(bytes).read_to_end(&mut raw).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&raw);
    let mut out: Vec<String> = text.lines().skip(usize::from(from > 0)).map(plain).filter(|l| !l.trim().is_empty()).collect();
    let skip = out.len().saturating_sub(lines);
    out.drain(..skip);
    out
}

/// A log line without its terminal colour codes (`ESC [ ... m`).
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Tailscale gives each device an address in 100.64.0.0/10.
fn is_tailscale(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..128).contains(&b)
}

/// A network only this computer's virtual machines are on (WSL, Hyper-V,
/// VirtualBox, VMware): no phone reaches it.
fn virtual_only(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["vethernet", "hyper-v", "virtualbox", "vmware", "wsl"].iter().any(|v| n.contains(v))
}

/// This computer's IPv4 addresses that other devices can reach: up, not
/// loopback, not link-local (169.254, which means no network), not a
/// virtual machines' network. Tailscale's last, the network the phone is
/// most likely on first.
fn local_addresses() -> Vec<Address> {
    let mut out: Vec<Address> = adapters().into_iter().filter(|a| !a.ip.is_loopback() && !a.ip.is_link_local() && !a.ip.is_unspecified() && !virtual_only(&a.on)).collect();
    for a in &mut out {
        a.tailscale = is_tailscale(a.ip) || a.on.to_ascii_lowercase().contains("tailscale");
    }
    out.sort_by_key(|a| (a.tailscale, !a.ip.is_private()));
    out.dedup_by_key(|a| a.ip);
    out
}

#[cfg(windows)]
fn adapters() -> Vec<Address> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH};
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    // the list's size is asked for by trying: 16 KiB is usually enough
    let mut size: u32 = 16 * 1024;
    let mut buf: Vec<u64> = Vec::new();
    for _ in 0..3 {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: the buffer is `size` bytes, 8-aligned, and lives past the call.
        let got = unsafe { GetAdaptersAddresses(u32::from(AF_INET), flags, std::ptr::null(), buf.as_mut_ptr().cast(), &mut size) };
        match got {
            NO_ERROR => break,
            ERROR_BUFFER_OVERFLOW => continue,
            _ => return Vec::new(),
        }
    }
    let mut out = Vec::new();
    let mut at = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    // SAFETY: a list GetAdaptersAddresses wrote into `buf`, which is still
    // alive; every pointer in it points into `buf` or is null.
    unsafe {
        while !at.is_null() {
            let a = &*at;
            if a.OperStatus == IfOperStatusUp {
                let name = wide(a.FriendlyName);
                let mut u = a.FirstUnicastAddress;
                while !u.is_null() {
                    let sa = (*u).Address.lpSockaddr;
                    if !sa.is_null() && (*sa).sa_family == AF_INET {
                        let v4 = &*sa.cast::<SOCKADDR_IN>();
                        let ip = std::net::Ipv4Addr::from(u32::from_be(v4.sin_addr.S_un.S_addr));
                        out.push(Address { ip, on: name.clone(), tailscale: false });
                    }
                    u = (*u).Next;
                }
            }
            at = a.Next;
        }
    }
    out
}

/// A nul-terminated UTF-16 string.
///
/// # Safety
/// `p` is null or points at a nul-terminated UTF-16 string.
#[cfg(windows)]
unsafe fn wide(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    // SAFETY: the caller's promise: there is a nul before the end.
    unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

/// Elsewhere: the address the computer would leave by (no packet is sent:
/// a UDP socket only picks its route when it is connected).
#[cfg(not(windows))]
fn adapters() -> Vec<Address> {
    let pick = || -> Option<std::net::Ipv4Addr> {
        let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        s.connect("10.255.255.255:9").ok()?;
        match s.local_addr().ok()?.ip() {
            std::net::IpAddr::V4(v4) => Some(v4),
            std::net::IpAddr::V6(_) => None,
        }
    };
    pick().map(|ip| Address { ip, on: "this computer's network".into(), tailscale: false }).into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_coloured_log_line_keeps_every_letter() {
        let t = Tokens::new(crate::kit::tokens::Mode::default(), crate::kit::tokens::Accent::default());
        for line in [
            "2026-12-15T10:00:00.123456Z  INFO hyrust_api::serve: listening addr=0.0.0.0:8787 took=3ms",
            "2026-12-15T10:00:00.123456Z ERROR hyrustd: opening the library: Database already open. Cannot acquire lock.",
            "2026-12-15T10:00:00Z  WARN request{method=GET uri=/x}: hyrust_api: slow é=1 naïve=é",
            "Error: opening library at C:\\x",
            "Caused by:",
            "    Database already open.",
            "plain words, no level",
            "",
        ] {
            assert_eq!(log_line(line, &t, 400.0).text, line);
        }
    }

    #[test]
    fn log_lines_lose_their_colours() {
        assert_eq!(plain("\u{1b}[2m2026\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m hyrustd: up"), "2026  INFO hyrustd: up");
    }

    #[test]
    fn tailscale_addresses_are_100_64_to_100_127() {
        assert!(is_tailscale("100.101.5.9".parse().unwrap()));
        assert!(!is_tailscale("100.63.0.1".parse().unwrap()));
        assert!(!is_tailscale("192.168.1.5".parse().unwrap()));
    }

    #[test]
    fn virtual_machines_networks_are_left_out() {
        assert!(virtual_only("vEthernet (WSL (Hyper-V firewall))"));
        assert!(virtual_only("VirtualBox Host-Only Network"));
        assert!(!virtual_only("Ethernet 5"));
        assert!(!virtual_only("Wi-Fi"));
        assert!(!virtual_only("Tailscale"));
    }

    #[test]
    fn durations_in_words() {
        assert_eq!(long(Duration::from_secs(20)), "20 s");
        assert_eq!(long(Duration::from_secs(3 * 3600 + 12 * 60)), "3 h 12 min");
    }

    #[test]
    fn fingerprints_in_pairs() {
        assert_eq!(pairs("ab01"), "AB:01");
    }

    #[test]
    fn the_last_lines_of_a_log() {
        let dir = std::env::temp_dir().join(format!("hyrust-server-tail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hyrustd.log");
        let text: String = (0..1000).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&file, text).unwrap();
        let got = tail(&file, 200, 5);
        assert_eq!(got, ["line 995", "line 996", "line 997", "line 998", "line 999"]);
        // a cut first line is left out
        assert!(tail(&file, 20, 100).iter().all(|l| l.starts_with("line ")));
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
