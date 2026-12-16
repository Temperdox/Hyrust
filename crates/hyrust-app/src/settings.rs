//! The management view's settings page (`SettingsPage.tsx`): network
//! routes (which proxy requests leave through), the FlareSolverr
//! address, rate limits, per-domain query parameters and headers, tag
//! siblings and parents, per-domain login cookies, source tags, and what
//! the daemon says of itself. Everything is stored in the library and
//! applied by the daemon at once.

use std::collections::HashMap;
use std::sync::mpsc;

use eframe::egui::{self, Align, Color32, Context, Id, Layout, Margin, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{CookiesBody, DomainCookie, DomainHeader, DomainLimit, DomainParam, NetworkInfo, NetworkRoute, NetworkSettings, RouteTest, ServiceInfo, SolverTest, SourceTagSite, TagRules, TagRulesBody};
use hyrust_client::Client;

use crate::keys::{list_of, note, tags_of, words_of, wrapped};
use crate::kit::paint::corner;
use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::{STATE_GOOD, Tokens};
use crate::kit::{self, Button, Field};
use crate::suggest::{Sep, Suggest};
use crate::search::commas;
use crate::stats::{Date, date};

const GIB: f64 = 1_073_741_824.0;

/// "8 GB", "512 MB" from a byte count (none: not set).
fn gb(bytes: Option<u64>) -> String {
    match bytes {
        None => "no cap".to_string(),
        Some(n) if n as f64 >= GIB => {
            if n % (GIB as u64) == 0 { format!("{} GB", n / GIB as u64) } else { format!("{:.1} GB", n as f64 / GIB) }
        }
        Some(n) => format!("{} MB", (n as f64 / 1_048_576.0).round()),
    }
}

/// A byte count as the files page words one: 1.5 KB, 200 MB.
fn size(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if v >= 100.0 || i == 0 { format!("{v:.0} {}", UNITS[i]) } else { format!("{v:.1} {}", UNITS[i]) }
}

/// Cookies typed as `name=value; name2=value2` or one a line, as copied
/// from a browser.
fn cookies_of(domain: &str, text: &str) -> Vec<DomainCookie> {
    text.split([';', '\n'])
        .filter_map(|part| {
            let (name, value) = part.split_once('=')?;
            let name = name.trim();
            (!name.is_empty()).then(|| DomainCookie { domain: domain.trim().to_string(), name: name.to_string(), value: value.trim().to_string(), path: "/".to_string(), expires_ms: None, secure: true, http_only: false, updated_ms: 0 })
        })
        .collect()
}

/// A row of sibling or parent rules: the tags at the left and those at
/// the right, each side as typed. It stands for a rule from each tag on
/// the left to each on the right.
type Row = (String, String);

/// Rules as rows: the ones with the same right-hand tag share a row.
fn to_rows(pairs: &[[String; 2]]) -> Vec<Row> {
    let mut rows: Vec<(Vec<String>, String)> = Vec::new();
    for [left, right] in pairs {
        match rows.iter_mut().find(|r| r.1 == *right) {
            Some(row) => row.0.push(left.clone()),
            None => rows.push((vec![left.clone()], right.clone())),
        }
    }
    rows.into_iter().map(|(left, right)| (words_of(&left), words_of(&[right]))).collect()
}

fn to_pairs(rows: &[Row]) -> Vec<[String; 2]> {
    rows.iter().flat_map(|(left, right)| tags_of(left).into_iter().flat_map(move |l| tags_of(right).into_iter().map(move |r| [l.clone(), r]))).collect()
}

/// How a route or FlareSolverr test stands.
enum Test {
    Running,
    /// What it found and how long it took.
    Ok(String, u64),
    Failed(String),
}

enum Msg {
    Info(Result<Box<NetworkInfo>, String>),
    Saved(Result<NetworkSettings, String>),
    Route(String, Result<RouteTest, String>),
    Solver(Result<SolverTest, String>),
    Cookies(Result<&'static str, String>),
    Source(Result<bool, String>),
    Missing(Result<Vec<SourceTagSite>, String>),
    Applied(Result<u32, String>),
    Services(Vec<ServiceInfo>),
    Rules(Result<TagRules, String>),
}

pub struct SettingsPage {
    client: Client,
    /// The tags offered under the sibling and parent fields.
    suggest: Suggest,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    info: Option<NetworkInfo>,
    failed: Option<String>,
    draft: Option<NetworkSettings>,
    /// Each route's domains, and each limit's gap, count and GB, as typed.
    domains: Vec<String>,
    limits: Vec<[String; 3]>,
    tests: HashMap<String, Test>,
    solver: Option<Test>,
    saving: bool,
    error: Option<String>,
    notice: Option<String>,
    cookie: (String, String),
    storing: bool,
    source: Option<bool>,
    missing: Option<Vec<SourceTagSite>>,
    picked: Vec<String>,
    tagged: Option<u32>,
    source_busy: Option<&'static str>,
    source_error: Option<String>,
    services: Vec<ServiceInfo>,
    service: usize,
    rules: Option<TagRules>,
    siblings: Vec<Row>,
    parents: Vec<Row>,
    rules_dirty: bool,
    rules_error: Option<String>,
    rules_saving: bool,
    /// The cards for what is about this screen: stream mode, and the
    /// background pictures' interval as typed.
    stream: crate::screen::StreamCard,
    every: String,
    /// The library card: where the library is and the ways to change it.
    library: crate::library::Library,
}

impl SettingsPage {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let page = Self {
            suggest: Suggest::tags(client.clone(), false),
            library: crate::library::Library::new(client.clone(), false),
            client,
            tx,
            rx,
            info: None,
            failed: None,
            draft: None,
            domains: Vec::new(),
            limits: Vec::new(),
            tests: HashMap::new(),
            solver: None,
            saving: false,
            error: None,
            notice: None,
            cookie: (String::new(), String::new()),
            storing: false,
            source: None,
            missing: None,
            picked: Vec::new(),
            tagged: None,
            source_busy: None,
            source_error: None,
            services: Vec::new(),
            service: 0,
            rules: None,
            siblings: Vec::new(),
            parents: Vec::new(),
            rules_dirty: false,
            rules_error: None,
            rules_saving: false,
            stream: crate::screen::StreamCard::new(),
            every: crate::backdrop::get().every.to_string(),
        };
        page.reload(ctx);
        page.run(ctx, |c| Msg::Source(c.source_tags().map(|s| s.enabled).map_err(|e| e.to_string())));
        page.run(ctx, |c| {
            let services: Vec<ServiceInfo> = c.services().unwrap_or_default().into_iter().filter(|s| s.kind == "LocalTags" || s.kind == "TagRepository").collect();
            Msg::Services(services)
        });
        page
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&client));
            ctx.request_repaint();
        });
    }

    fn reload(&self, ctx: &Context) {
        self.run(ctx, |c| Msg::Info(c.network().map(Box::new).map_err(|e| e.to_string())));
    }

    fn load_rules(&self, ctx: &Context) {
        if let Some(name) = self.services.get(self.service).map(|s| s.name.clone()) {
            self.run(ctx, move |c| Msg::Rules(c.tag_rules(Some(&name)).map_err(|e| e.to_string())));
        }
    }

    fn dirty(&self) -> bool {
        matches!((&self.draft, &self.info), (Some(d), Some(i)) if *d != i.settings)
    }

    /// Take `settings` as the draft, with its lists and numbers as text.
    fn set_draft(&mut self, settings: NetworkSettings) {
        self.domains = settings.routes.iter().map(|r| r.domains.join(", ")).collect();
        self.limits = settings.limits.iter().map(|l| [l.min_delay_ms.to_string(), l.concurrency.to_string(), l.bytes_per_day.map_or(String::new(), |b| (b as f64 / GIB).to_string())]).collect();
        self.draft = Some(settings);
    }

    pub fn status(&self) -> String {
        match &self.info {
            Some(i) => {
                let (n, c) = (i.settings.routes.len(), i.cookies.len());
                format!("settings \u{b7} {n} route{} \u{b7} {c} cookie{}{}", if n == 1 { "" } else { "s" }, if c == 1 { "" } else { "s" }, if self.dirty() { " \u{b7} unsaved changes" } else { "" })
            }
            None => "settings".to_string(),
        }
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Info(Ok(info)) => {
                    // the draft follows the server until it is edited
                    let follow = !self.dirty();
                    let settings = info.settings.clone();
                    (self.info, self.failed) = (Some(*info), None);
                    if follow {
                        self.set_draft(settings);
                    }
                }
                Msg::Info(Err(e)) => self.failed = Some(e),
                Msg::Saved(saved) => {
                    self.saving = false;
                    match saved {
                        Ok(s) => {
                            if let Some(info) = &mut self.info {
                                info.settings = s.clone();
                            }
                            self.set_draft(s);
                            (self.error, self.notice) = (None, Some("saved and applied".to_string()));
                            self.reload(ctx);
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Route(name, tested) => {
                    let test = match tested {
                        Ok(t) if t.ok => {
                            let place = [t.city, t.country].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
                            Test::Ok(format!("{} \u{b7} {}", t.ip.as_deref().unwrap_or("?"), if place.is_empty() { "unknown place" } else { &place }), t.elapsed_ms)
                        }
                        Ok(t) => Test::Failed(t.error.unwrap_or_default()),
                        Err(e) => Test::Failed(e),
                    };
                    self.tests.insert(name, test);
                }
                Msg::Solver(tested) => {
                    self.solver = Some(match tested {
                        Ok(t) if t.ok => Test::Ok(format!("FlareSolverr {}", t.version.unwrap_or_default()).trim().to_string(), t.elapsed_ms),
                        Ok(t) => Test::Failed(t.error.unwrap_or_default()),
                        Err(e) => Test::Failed(e),
                    });
                }
                Msg::Cookies(done) => {
                    self.storing = false;
                    match done {
                        Ok(said) => (self.error, self.notice) = (None, Some(said.to_string())),
                        Err(e) => self.error = Some(e),
                    }
                    self.reload(ctx);
                }
                Msg::Source(on) => {
                    self.source_busy = None;
                    match on {
                        Ok(on) => self.source = Some(on),
                        Err(e) => self.source_error = Some(e),
                    }
                }
                Msg::Missing(found) => {
                    self.source_busy = None;
                    match found {
                        Ok(sites) => (self.missing, self.source_error) = (Some(sites), None),
                        Err(e) => self.source_error = Some(e),
                    }
                }
                Msg::Applied(done) => match done {
                    Ok(files) => {
                        (self.tagged, self.source_error) = (Some(files), None);
                        self.picked.clear();
                        self.source_busy = Some("looking\u{2026}");
                        self.run(ctx, |c| Msg::Missing(c.source_tags_missing().map(|m| m.sites).map_err(|e| e.to_string())));
                    }
                    Err(e) => (self.source_busy, self.source_error) = (None, Some(e)),
                },
                Msg::Services(services) => {
                    self.services = services;
                    self.load_rules(ctx);
                }
                Msg::Rules(rules) => {
                    self.rules_saving = false;
                    match rules {
                        Ok(r) => {
                            (self.siblings, self.parents) = (to_rows(&r.siblings), to_rows(&r.parents));
                            (self.rules, self.rules_dirty, self.rules_error) = (Some(r), false, None);
                        }
                        Err(e) => self.rules_error = Some(e),
                    }
                }
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let t = kit::tokens(&ctx);
        // `.settings-page`: padding 6px 24px 8px; cookies and the rest at the side, 420 wide
        let inner = Rect::from_min_max(space.min + vec2(24.0, 6.0), space.max - vec2(24.0, 8.0));
        if self.draft.is_none() {
            ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
                ui.add_space(12.0);
                match &self.failed {
                    Some(e) => wrapped(ui, e, 13.0, t.danger),
                    None => drop(kit::say(ui, "loading\u{2026}", 13.0, REGULAR, t.muted)),
                }
            });
            return;
        }
        let wide = inner.width() >= 1100.0;
        let main = if wide {
            let side = Rect::from_min_max(inner.min, pos2(inner.left() + 420.0, inner.bottom()));
            ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
                kit::scroll::page(ui, "settings-side", |ui| {
                    ui.add_space(12.0);
                    ui.spacing_mut().item_spacing.y = 16.0;
                    self.side(ui, &t);
                    ui.add_space(48.0);
                });
            });
            Rect::from_min_max(pos2(side.right() + 16.0, inner.top()), inner.max)
        } else {
            inner
        };
        // `.settings-save`: under the cards, always in sight
        let foot = Rect::from_min_max(pos2(main.left(), main.bottom() - 44.0), main.max);
        let body = Rect::from_min_max(main.min, pos2(main.right(), foot.top() - 6.0));
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
            kit::scroll::page(ui, "settings-main", |ui| {
                ui.add_space(12.0);
                ui.spacing_mut().item_spacing.y = 16.0;
                self.library.card(ui, &t);
                self.routes(ui, &t);
                self.solver(ui, &t);
                self.rate_limits(ui, &t);
                self.params(ui, &t);
                self.tag_rules(ui, &t);
                self.headers(ui, &t);
                self.stream.ui(ui, &t, &mut self.suggest);
                crate::screen::backdrop_card(ui, &t, &mut self.every);
                if !wide {
                    self.side(ui, &t);
                }
                ui.add_space(24.0);
            });
        });
        ui.scope_builder(UiBuilder::new().max_rect(foot).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let dirty = self.dirty();
            if ui.add(Button::new(if self.saving { "saving\u{2026}" } else { "save and apply" }).primary().enabled(dirty && !self.saving)).clicked()
                && let Some(settings) = self.draft.clone()
            {
                self.saving = true;
                self.run(&ctx, move |c| Msg::Saved(c.set_network(&settings).map_err(|e| e.to_string())));
            }
            if ui.add(Button::new("discard changes").enabled(dirty)).clicked()
                && let Some(settings) = self.info.as_ref().map(|i| i.settings.clone())
            {
                self.set_draft(settings);
            }
            match (&self.error, &self.notice) {
                (Some(e), _) => drop(kit::say(ui, e, 13.0, REGULAR, t.danger)),
                (None, Some(n)) => drop(kit::say(ui, n, 13.0, REGULAR, t.muted)),
                _ => {}
            }
        });
    }

    // ------------------------------------------------------------- the main

    fn routes(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let dirty = self.dirty();
        let config_proxy = self.info.as_ref().and_then(|i| i.config_proxy.clone());
        let Some(d) = &mut self.draft else { return };
        let (mut remove, mut test) = (None, None);
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            if card_head(ui, "network routes", Some("add route"), t) {
                d.routes.push(NetworkRoute::default());
                self.domains.push(String::new());
            }
            note(
                ui,
                "A route is a proxy that requests leave through, and the domains it serves by default. Jobs and subscriptions can name a route outright. With Hyrust on the host, a gluetun container is reached at its published port (http://127.0.0.1:8889); with Hyrust in a container on the same Docker network, by name (http://vpn-proxy:8888). Schemes: http, https, socks5, socks5h. With a desktop VPN app that tunnels the whole machine (Bitdefender, Proton, Mullvad, \u{2026}) leave the proxy empty and set the expected exit country: the route then goes out through the VPN and refuses to run when the VPN is off.",
                t,
            );
            if d.routes.is_empty() {
                let through = config_proxy.as_ref().map_or(String::new(), |p| format!(" through the proxy in hyrust.toml ({p})"));
                kit::say(ui, &format!("no routes: every request goes direct{through}."), 13.0, REGULAR, t.muted);
            }
            for (i, r) in d.routes.iter_mut().enumerate() {
                boxed(ui, t, |ui| {
                    // `.route-row`: three across, twice
                    let w = (ui.available_width() - 24.0) / 3.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        kit::labelled_field(ui, "name", Field::new(&mut r.name).hint("jp").width(w).id(Id::unique(("route-name", i))));
                        kit::labelled_field(ui, "proxy url", Field::new(&mut r.proxy).hint("http://127.0.0.1:8889").width(w).id(Id::unique(("route-proxy", i))));
                        if kit::labelled_field(ui, "domains, comma separated", Field::new(&mut self.domains[i]).hint("pixiv.net, pximg.net").width(w).id(Id::unique(("route-domains", i)))).changed() {
                            r.domains = list_of(&self.domains[i]);
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        kit::labelled_field(ui, "note", Field::new(&mut r.note).hint("vpn-proxy, an exit in another country").width(w).id(Id::unique(("route-note", i))));
                        let country = kit::labelled_field(ui, "expected exit country (optional)", Field::new(&mut r.expect_country).hint("JP").width(w).id(Id::unique(("route-country", i))));
                        kit::tooltip(ui, &country, "two-letter code; jobs on this route refuse to start when the exit is elsewhere, so a VPN that is off cannot leak");
                        if country.changed() {
                            r.expect_country = r.expect_country.chars().take(2).collect();
                        }
                        kit::labelled_field(ui, "proxy url as FlareSolverr sees it (optional)", Field::new(&mut r.solver_proxy).hint("http://vpn-proxy:8888").width(w).id(Id::unique(("route-solver", i))));
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let response = ui.add(Button::new("test").small().enabled(!dirty && !r.name.is_empty()));
                        kit::tooltip(ui, &response, if dirty { "save first" } else { "fetch a geolocation page through this route" });
                        if response.clicked() {
                            test = Some(r.name.clone());
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(Button::new("remove").small().danger()).clicked() {
                                remove = Some(i);
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| test_result(ui, self.tests.get(&r.name), t));
                        });
                    });
                });
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let direct = format!("direct{}", config_proxy.as_ref().map_or(String::new(), |p| format!(" (hyrust.toml proxy {p})")));
                let mut names: Vec<String> = vec![direct];
                names.extend(d.routes.iter().map(|r| r.name.trim().to_string()).filter(|n| !n.is_empty()));
                let mut chosen = names.iter().skip(1).position(|n| *n == d.default_route).map_or(0, |at| at + 1);
                let shown: Vec<&str> = names.iter().map(String::as_str).collect();
                // the button and its result sit on the control's own line,
                // centred on it, not on the caption's column
                let changed = kit::labelled(ui, "default route for other domains", |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let changed = kit::select(ui, "settings-default-route", &mut chosen, &shown, 320.0);
                        let response = ui.add(Button::new("test direct").small());
                        kit::tooltip(ui, &response, "test the direct connection (or the hyrust.toml proxy)");
                        if response.clicked() {
                            test = Some("base".to_string());
                        }
                        test_result(ui, self.tests.get("base"), t);
                        changed
                    })
                    .inner
                });
                if changed {
                    d.default_route = if chosen == 0 { String::new() } else { names[chosen].clone() };
                }
            });
        });
        if let Some(i) = remove {
            d.routes.remove(i);
            self.domains.remove(i);
        }
        if let Some(name) = test {
            self.tests.insert(name.clone(), Test::Running);
            self.run(&ctx, move |c| {
                let tested = c.test_route(&name).map_err(|e| e.to_string());
                Msg::Route(name, tested)
            });
        }
    }

    fn solver(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let dirty = self.dirty();
        let solved = self.info.as_ref().map(|i| i.solved_hosts.iter().map(|h| format!("{} ({} ago)", h.host, if h.age_secs < 120 { format!("{}s", h.age_secs) } else { format!("{}m", (h.age_secs as f64 / 60.0).round()) })).collect::<Vec<_>>().join(", ")).unwrap_or_default();
        let Some(d) = &mut self.draft else { return };
        let mut test = false;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            card_head(ui, "FlareSolverr", None, t);
            note(ui, "Solves Cloudflare challenges. When a site answers with a challenge, the daemon asks FlareSolverr to pass it through the same route (the route's solver proxy, or its proxy url), keeps the clearance cookies and user agent for that domain and retries. Leave empty to turn it off.", t);
            if !solved.is_empty() {
                note(ui, &format!("challenges passed: {solved}"), t);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                kit::labelled(ui, "FlareSolverr url", |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        Field::new(&mut d.flaresolverr_url).hint("http://flaresolverr:8191").width(420.0).id(Id::unique("settings-solver-url")).in_label().show(ui);
                        let response = ui.add(Button::new("test").small().enabled(!dirty && !d.flaresolverr_url.trim().is_empty()));
                        kit::tooltip(ui, &response, if dirty { "save first" } else { "ask FlareSolverr for its version" });
                        test = response.clicked();
                        test_result(ui, self.solver.as_ref(), t);
                    });
                });
            });
        });
        if test {
            self.solver = Some(Test::Running);
            self.run(&ctx, |c| Msg::Solver(c.test_solver().map_err(|e| e.to_string())));
        }
    }

    fn rate_limits(&mut self, ui: &mut Ui, t: &Tokens) {
        let Some(d) = &mut self.draft else { return };
        let info = self.info.as_ref();
        let mut remove = None;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            if card_head(ui, "rate limits", Some("add limit"), t) {
                d.limits.push(DomainLimit { domain: String::new(), min_delay_ms: 3000, concurrency: 1, ..DomainLimit::default() });
                self.limits.push(["3000".to_string(), "1".to_string(), String::new()]);
            }
            let built_in = info.map(|i| i.builtin_limits.iter().map(|l| format!("{} {}s", l.domain, l.min_delay_ms as f64 / 1000.0)).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            let general = info.map_or(String::new(), |i| format!("{}s, {} at once, {} a day per domain, {} a day in all", i.default_limit.min_delay_ms as f64 / 1000.0, i.default_limit.concurrency, gb(i.default_limit.bytes_per_day), gb(Some(i.global_bytes_per_day))));
            let share = info.map_or("its share".to_string(), |i| format!("{} requests and {}", commas(i.subscription_requests_per_day), gb(Some(i.subscription_bytes_per_day))));
            note(
                ui,
                &format!("How hard a site may be hit: the gap between requests, how many run at once, and how much it may send in a rolling day. Built in, so they hold whatever else is set: {built_in}; everything else {general}. Each subscription gets {share} a day and leaves the rest for its next check. A limit here overrides the built-in one for its domain; an empty day cap means the general one."),
                t,
            );
            // `.limit-row`: 2fr 1fr 1fr 1fr and the button
            let unit = ((ui.available_width() - 90.0 - 4.0 * 8.0) / 5.0).max(60.0);
            if !d.limits.is_empty() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (label, w) in [("domain", unit * 2.0), ("gap (ms)", unit), ("at once", unit), ("GB a day", unit)] {
                        let (rect, _) = ui.allocate_exact_size(vec2(w, 16.0), Sense::hover());
                        let g = text::line(ui.ctx(), label, 12.0, SEMIBOLD, t.muted, 1.3);
                        ui.painter().galley(rect.min, g, t.muted);
                    }
                });
            }
            for (i, l) in d.limits.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    Field::new(&mut l.domain).hint("pixiv.net").width(unit * 2.0).id(Id::unique(("limit-domain", i))).show(ui);
                    let typed = &mut self.limits[i];
                    if Field::new(&mut typed[0]).hint("3000").width(unit).id(Id::unique(("limit-gap", i))).show(ui).changed() {
                        l.min_delay_ms = typed[0].trim().parse().unwrap_or(0);
                    }
                    if Field::new(&mut typed[1]).hint("1").width(unit).id(Id::unique(("limit-count", i))).show(ui).changed() {
                        l.concurrency = typed[1].trim().parse::<u32>().unwrap_or(1).clamp(1, 16);
                    }
                    if Field::new(&mut typed[2]).hint("default").width(unit).id(Id::unique(("limit-gb", i))).show(ui).changed() {
                        l.bytes_per_day = typed[2].trim().parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0).map(|n| (n * GIB).round() as u64);
                    }
                    if ui.add(Button::new("remove").small().danger()).clicked() {
                        remove = Some(i);
                    }
                });
            }
            // `.usage-table`: what each context used in the last day, against its cap
            if let Some(usage) = info.map(|i| &i.usage).filter(|u| !u.is_empty()) {
                let width = ui.available_width();
                let cols = [width * 0.5, width * 0.25, width * 0.25];
                let row = |ui: &mut Ui, cells: [(String, Option<String>); 3], share: f32, head: bool| {
                    let (rect, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
                    if !head {
                        ui.painter().rect_filled(rect, 8.0, t.card_soft);
                        if share > 0.0 {
                            // the row's own rounded shape, cut where the share ends: a
                            // small share keeps inside the row's rounded end
                            let cut = rect.left() + rect.width() * share.min(1.0);
                            ui.painter().with_clip_rect(Rect::from_min_max(rect.min, pos2(cut, rect.bottom())).intersect(ui.clip_rect())).rect_filled(rect, 8.0, t.accent.gamma_multiply(0.18));
                        }
                    }
                    let mut x = rect.left() + 8.0;
                    for (i, (said, of)) in cells.into_iter().enumerate() {
                        let ink = if head { t.muted } else { t.text };
                        let g = if i == 0 && !head { text::mono(ui.ctx(), &said, 12.0, REGULAR, ink, 0.0, 0.0) } else { text::line(ui.ctx(), &said, 12.5, if head { SEMIBOLD } else { REGULAR }, ink, 1.3) };
                        let end = x + g.size().x;
                        ui.painter().with_clip_rect(Rect::from_min_max(pos2(x, rect.top()), pos2(x + cols[i] - 12.0, rect.bottom()))).galley(pos2(x, rect.center().y - g.size().y / 2.0), g, ink);
                        if let Some(of) = of {
                            let g = text::line(ui.ctx(), &of, 12.5, REGULAR, t.muted, 1.3);
                            ui.painter().galley(pos2(end, rect.center().y - g.size().y / 2.0), g, t.muted);
                        }
                        x += cols[i];
                    }
                };
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    row(ui, [("last 24 hours".to_string(), None), ("requests".to_string(), None), ("data".to_string(), None)], 0.0, true);
                    for u in usage {
                        let share = u.max_bytes.filter(|m| *m > 0).map_or(0.0, |m| u.bytes as f32 / m as f32);
                        row(ui, [(u.context.clone(), None), (commas(u.requests), u.max_requests.map(|m| format!(" / {}", commas(m)))), (size(u.bytes), u.max_bytes.map(|m| format!(" / {}", gb(Some(m)))))], share, false);
                    }
                });
            }
        });
        if let Some(i) = remove {
            d.limits.remove(i);
            self.limits.remove(i);
        }
    }

    fn params(&mut self, ui: &mut Ui, t: &Tokens) {
        let Some(d) = &mut self.draft else { return };
        let mut remove = None;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            if card_head(ui, "query parameters", Some("add parameter"), t) {
                d.params.push(DomainParam { domain: String::new(), name: String::new(), value: String::new() });
            }
            note(
                ui,
                "Added to the url of every request to the domain: API keys that a site wants in the url. rule34.xxx needs its api_key and user_id (from the account's options page) on api.rule34.xxx. e621 leaves some posts out for anyone not signed in (a search then finds fewer than the site shows): give it your account as login (your user name) and api_key (account, then \u{201c}Manage API Access\u{201d}) on e621.net. SauceNAO, which the companion extension's \u{201c}look up image\u{201d} asks for an image's original, needs an account's api_key on saucenao.com. (FuzzySearch, the other lookup, takes its key as a header: x-api-key on api.fuzzysearch.net.)",
                t,
            );
            // `.header-row`: 1fr 1fr 2fr and the button
            let unit = ((ui.available_width() - 90.0 - 3.0 * 8.0) / 4.0).max(60.0);
            for (i, p) in d.params.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    Field::new(&mut p.domain).hint("api.rule34.xxx").width(unit).id(Id::unique(("param-domain", i))).show(ui);
                    Field::new(&mut p.name).hint("api_key").width(unit).id(Id::unique(("param-name", i))).show(ui);
                    // a key: drawn as dots
                    Field::new(&mut p.value).password().hint("value").width(unit * 2.0).id(Id::unique(("param-value", i))).show(ui);
                    if ui.add(Button::new("remove").small().danger()).clicked() {
                        remove = Some(i);
                    }
                });
                // a key copied out of a field that draws dots comes over as the dots
                let value = p.value.trim();
                if value.chars().count() >= 4 && value.chars().all(|c| matches!(c, '\u{2022}' | '\u{25cf}' | '\u{b7}' | '*')) {
                    wrapped(ui, "This value is only dots, not the key: it was copied out of a field that draws its text as dots. Paste the key here again, straight from the site.", 12.0, t.danger);
                }
            }
        });
        if let Some(i) = remove {
            d.params.remove(i);
        }
    }

    fn headers(&mut self, ui: &mut Ui, t: &Tokens) {
        let Some(d) = &mut self.draft else { return };
        let mut remove = None;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            if card_head(ui, "headers", Some("add header"), t) {
                d.headers.push(DomainHeader { domain: String::new(), name: String::new(), value: String::new() });
            }
            note(ui, "Sent with every request to the domain and its subdomains. Built-in downloaders add their own (pixiv images need a Referer).", t);
            let unit = ((ui.available_width() - 90.0 - 3.0 * 8.0) / 4.0).max(60.0);
            for (i, h) in d.headers.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    Field::new(&mut h.domain).hint("i.pximg.net").width(unit).id(Id::unique(("header-domain", i))).show(ui);
                    Field::new(&mut h.name).hint("Referer").width(unit).id(Id::unique(("header-name", i))).show(ui);
                    Field::new(&mut h.value).hint("https://www.pixiv.net/").width(unit * 2.0).id(Id::unique(("header-value", i))).show(ui);
                    if ui.add(Button::new("remove").small().danger()).clicked() {
                        remove = Some(i);
                    }
                });
            }
        });
        if let Some(i) = remove {
            d.headers.remove(i);
        }
    }

    /// `TagRulesCard`: the siblings and parents of one tag service, edited
    /// as rows and saved whole.
    fn tag_rules(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        if self.services.is_empty() {
            return;
        }
        let (mut save, mut discard, mut switch) = (false, false, false);
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                kit::say(ui, "tag siblings and parents", 14.0, BOLD, t.text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let names: Vec<&str> = self.services.iter().map(|s| s.name.as_str()).collect();
                    switch = kit::select(ui, "settings-rules-service", &mut self.service, &names, 220.0);
                });
            });
            note(ui, "A sibling shows and searches as another tag: files tagged the left one appear under the right one. A parent is added whenever its child is present. Stored tags are never rewritten; the rules apply when tags are shown or searched.", t);
            if self.rules.is_none() {
                if self.rules_error.is_none() {
                    kit::say(ui, "loading\u{2026}", 12.5, REGULAR, t.muted);
                }
            } else {
                for (title, add, left, right, rows, salt) in [
                    ("siblings", "add sibling", "these tags (separate with spaces, use _ inside a tag)", "show as this tag", &mut self.siblings, "sibling"),
                    ("parents", "add parent", "child tags (separate with spaces, use _ inside a tag)", "also get these tags", &mut self.parents, "parent"),
                ] {
                    let mut remove = None;
                    boxed(ui, t, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            kit::say(ui, title, 13.0, BOLD, t.text);
                            kit::say(ui, &to_pairs(rows).len().to_string(), 12.0, REGULAR, t.muted);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(Button::new(add).small()).clicked() {
                                    rows.push((String::new(), String::new()));
                                    self.rules_dirty = true;
                                }
                            });
                        });
                        if rows.is_empty() {
                            kit::say(ui, "none", 12.0, REGULAR, t.muted);
                        }
                        // `.pair-row`: the two sides, an arrow between, and the button
                        let w = ((ui.available_width() - 90.0 - 30.0 - 16.0) / 2.0).max(80.0);
                        for (i, row) in rows.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let r = Field::new(&mut row.0).hint(left).width(w).id(Id::unique((salt, "left", i))).show(ui);
                                self.rules_dirty |= self.suggest.under(ui.ctx(), &r, &mut row.0, Sep::Space, false) | r.changed();
                                kit::say(ui, "\u{2192}", 13.0, REGULAR, t.muted);
                                let r = Field::new(&mut row.1).hint(right).width(w).id(Id::unique((salt, "right", i))).show(ui);
                                self.rules_dirty |= self.suggest.under(ui.ctx(), &r, &mut row.1, Sep::Space, false) | r.changed();
                                if ui.add(Button::new("remove").small().danger()).clicked() {
                                    remove = Some(i);
                                }
                            });
                        }
                    });
                    if let Some(i) = remove {
                        rows.remove(i);
                        self.rules_dirty = true;
                    }
                }
            }
            if let Some(e) = &self.rules_error {
                wrapped(ui, e, 12.5, t.danger);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                save = ui.add(Button::new("save rules").primary().enabled(self.rules_dirty && !self.rules_saving)).clicked();
                discard = self.rules_dirty && ui.add(Button::new("discard changes")).clicked();
            });
        });
        if switch {
            (self.rules, self.rules_dirty, self.rules_error) = (None, false, None);
            self.load_rules(&ctx);
        }
        if discard && let Some(r) = &self.rules {
            (self.siblings, self.parents) = (to_rows(&r.siblings), to_rows(&r.parents));
            (self.rules_dirty, self.rules_error) = (false, None);
        }
        if save {
            // a tag shows as one other tag, never several
            if let Some(many) = self.siblings.iter().map(|r| tags_of(&r.1)).find(|right| right.len() > 1) {
                self.rules_error = Some(format!("a sibling shows as one tag, and \u{201c}{}\u{201d} is {} tags. Put one tag on the right, or use a parent rule to add several.", words_of(&many), many.len()));
                return;
            }
            let Some(name) = self.services.get(self.service).map(|s| s.name.clone()) else { return };
            let body = TagRulesBody { siblings: to_pairs(&self.siblings), parents: to_pairs(&self.parents), sources: self.rules.as_ref().map(|r| r.sources.clone()).unwrap_or_default() };
            self.rules_saving = true;
            self.run(&ctx, move |c| Msg::Rules(c.set_tag_rules(Some(&name), &body).map_err(|e| e.to_string())));
        }
    }

    // ------------------------------------------------------------- the side

    fn side(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        self.cookies(ui, t);
        self.source_tags(ui, t);
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            card_head(ui, "companion extension", None, t);
            note(ui, "Sites like pixiv have no API keys: the downloader needs the session cookie of a logged-in browser. The Hyrust companion extension (in the repository under extension/) reads the cookies of the domains you choose and sends them here, so a login never has to be pasted by hand. It needs this address and an access key with the \u{201c}cookies, headers and network\u{201d} permission from the agents & keys page.", t);
            pair(ui, "server", self.client.server().trim_end_matches('/'), true, t);
            pair(ui, "endpoint", "POST /api/v1/network/cookies", true, t);
        });
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            card_head(ui, "daemon", None, t);
            pair(ui, "user agent", self.info.as_ref().map_or("", |i| i.user_agent.as_str()), true, t);
            match self.info.as_ref().and_then(|i| i.config_proxy.as_deref()) {
                Some(proxy) => pair(ui, "hyrust.toml proxy", proxy, true, t),
                None => pair(ui, "hyrust.toml proxy", "none", false, t),
            }
        });
        let _ = ctx;
    }

    /// `CookiesCard`: the login cookies kept for each domain, and adding some.
    fn cookies(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let mut by_domain: Vec<(String, Vec<&DomainCookie>)> = Vec::new();
        for c in self.info.iter().flat_map(|i| &i.cookies) {
            match by_domain.iter_mut().find(|d| d.0 == c.domain) {
                Some(d) => d.1.push(c),
                None => by_domain.push((c.domain.clone(), vec![c])),
            }
        }
        by_domain.sort_by(|a, b| a.0.cmp(&b.0));
        let mut delete: Option<(String, Option<String>)> = None;
        let mut store = None;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            card_head(ui, "site cookies", None, t);
            note(ui, "Login cookies sent with requests to each domain. Values are stored in the library and never shown again.", t);
            if by_domain.is_empty() {
                kit::say(ui, "no cookies stored", 13.0, REGULAR, t.muted);
            }
            for (domain, list) in &by_domain {
                boxed(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        kit::say(ui, domain, 13.0, BOLD, t.text);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(Button::new("remove all").small().danger()).clicked() {
                                delete = Some((domain.clone(), None));
                            }
                        });
                    });
                    for c in list {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let g = text::mono(ui.ctx(), &c.name, 12.0, REGULAR, t.text, 0.0, 0.0);
                            let (rect, _) = ui.allocate_exact_size(vec2(g.size().x.min(150.0), g.size().y), Sense::hover());
                            ui.painter().with_clip_rect(rect).galley(rect.min, g, t.text);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(Button::new("remove").small().link()).clicked() {
                                    delete = Some((domain.clone(), Some(c.name.clone())));
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    let expires = c.expires_ms.map_or(" \u{b7} session".to_string(), |ms| format!(" \u{b7} expires {}", date(ms, Date::Long)));
                                    let set = if c.updated_ms > 0 { format!(" \u{b7} set {}", date(c.updated_ms, Date::Long)) } else { String::new() };
                                    let said = format!("{}{expires}{set}", c.value);
                                    let g = text::line(ui.ctx(), &said, 12.0, REGULAR, t.muted, 1.3);
                                    let (rect, _) = ui.allocate_exact_size(vec2(g.size().x.min(ui.available_width()), g.size().y), Sense::hover());
                                    ui.painter().with_clip_rect(rect).galley(rect.min, g, t.muted);
                                });
                            });
                        });
                    }
                });
            }
            let width = ui.available_width();
            kit::labelled_field(ui, "domain", Field::new(&mut self.cookie.0).hint("pixiv.net").width(width).id(Id::unique("settings-cookie-domain")));
            kit::labelled(ui, "cookies, as name=value separated by ; or newlines", |ui| kit::text_area(ui, &mut self.cookie.1, "PHPSESSID=\u{2026}", Some(width), 3));
            let parsed = cookies_of(&self.cookie.0, &self.cookie.1);
            let label = if self.storing { "storing\u{2026}".to_string() } else { format!("store {}cookie{}", if parsed.is_empty() { String::new() } else { format!("{} ", parsed.len()) }, if parsed.len() == 1 { "" } else { "s" }) };
            if ui.add(Button::new(&label).primary().enabled(!self.storing && !self.cookie.0.trim().is_empty() && !parsed.is_empty())).clicked() {
                store = Some(parsed);
            }
        });
        if let Some(cookies) = store {
            self.storing = true;
            self.cookie.1.clear();
            self.run(&ctx, move |c| Msg::Cookies(c.put_cookies(&CookiesBody { cookies, replace_domains: false }).map(|_| "cookies stored and applied").map_err(|e| e.to_string())));
        }
        if let Some((domain, name)) = delete {
            self.run(&ctx, move |c| Msg::Cookies(c.delete_cookies(&domain, name.as_deref()).map(|_| "cookies removed").map_err(|e| e.to_string())));
        }
    }

    /// `SourceTagsCard`: whether downloads are tagged with their site, and
    /// the same for the files already here: found a site first, tagged
    /// for the sites ticked.
    fn source_tags(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let (mut toggle, mut find, mut apply) = (None, false, false);
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            card_head(ui, "source tags", None, t);
            ui.add_enabled_ui(self.source.is_some() && self.source_busy.is_none(), |ui| {
                let mut on = self.source.unwrap_or(true);
                if kit::checkbox(ui, &mut on, "tag each download with its site").changed() {
                    toggle = Some(on);
                }
            });
            note(ui, "A file read from e621 gets source:e621. Files already here can get the tag too. A file that has any source: tag is left alone, and each of the others counts once: for the booru when it has a booru's address (the other sites are the sources the booru names), otherwise for the site most of its addresses are on.", t);
            let sites = self.missing.clone().unwrap_or_default();
            let count: u64 = sites.iter().filter(|s| self.picked.contains(&s.site)).map(|s| u64::from(s.files)).sum();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                find = ui.add(Button::new(if self.source_busy == Some("looking\u{2026}") { "looking\u{2026}" } else { "find files without their tag" }).small().enabled(self.source_busy.is_none())).clicked();
                if count > 0 {
                    let label = if self.source_busy == Some("tagging\u{2026}") { "tagging\u{2026}".to_string() } else { format!("tag {} files", commas(count)) };
                    apply = ui.add(Button::new(&label).small().primary().enabled(self.source_busy.is_none())).clicked();
                }
            });
            if self.missing.is_some() && sites.is_empty() {
                note(ui, "Every file from a known site has its tag.", t);
            }
            for s in &sites {
                let mut on = self.picked.contains(&s.site);
                if kit::checkbox(ui, &mut on, &format!("source:{} \u{b7} {} files", s.site, commas(u64::from(s.files)))).changed() {
                    if on {
                        self.picked.push(s.site.clone());
                    } else {
                        self.picked.retain(|x| *x != s.site);
                    }
                }
            }
            if let Some(files) = self.tagged.filter(|_| self.source_busy.is_none()) {
                note(ui, &format!("Tagged {} files.", commas(u64::from(files))), t);
            }
            if let Some(e) = &self.source_error {
                wrapped(ui, e, 12.0, t.danger);
            }
        });
        if let Some(on) = toggle {
            self.source_busy = Some("saving\u{2026}");
            self.run(&ctx, move |c| Msg::Source(c.set_source_tags(on).map(|s| s.enabled).map_err(|e| e.to_string())));
        }
        if find {
            self.source_busy = Some("looking\u{2026}");
            self.run(&ctx, |c| Msg::Missing(c.source_tags_missing().map(|m| m.sites).map_err(|e| e.to_string())));
        }
        if apply {
            self.source_busy = Some("tagging\u{2026}");
            let sites = self.picked.clone();
            self.run(&ctx, move |c| Msg::Applied(c.apply_source_tags(&sites).map(|a| a.files).map_err(|e| e.to_string())));
        }
    }
}

// ------------------------------------------------------------------ pieces

/// `.card-head`: a card's title over a line, with a button at its right.
/// Gives whether the button was pressed.
fn card_head(ui: &mut Ui, title: &str, button: Option<&str>, t: &Tokens) -> bool {
    let pressed = ui
        .horizontal(|ui| {
            ui.set_min_height(28.0);
            kit::say(ui, title, 14.0, BOLD, t.text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| button.is_some_and(|b| ui.add(Button::new(b).small()).clicked())).inner
        })
        .inner;
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(line.expand2(vec2(16.0, 0.0)), 0.0, t.line);
    pressed
}

/// A bordered box inside a card: a route, a domain's cookies, a list of rules.
fn boxed(ui: &mut Ui, t: &Tokens, contents: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE.stroke(Stroke::new(1.0, t.line)).corner_radius(corner(10.0)).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.0;
        contents(ui);
    });
}

/// `dl.kv`: a name at the left and what it is beside it, in code when it is one.
fn pair(ui: &mut Ui, name: &str, value: &str, code: bool, t: &Tokens) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let g = text::line(ui.ctx(), name, 12.5, REGULAR, t.muted, 1.3);
        let (rect, _) = ui.allocate_exact_size(vec2(110.0, g.size().y), Sense::hover());
        ui.painter().galley(rect.min, g, t.muted);
        let ink = if code { t.text } else { t.muted };
        let g = if code { text::mono(ui.ctx(), value, 11.5, REGULAR, ink, 0.0, 0.0) } else { text::line(ui.ctx(), value, 12.5, REGULAR, ink, 1.3) };
        let (rect, response) = ui.allocate_exact_size(vec2(g.size().x.min(ui.available_width()), g.size().y), Sense::hover());
        let cut = g.size().x > rect.width() + 0.5;
        ui.painter().with_clip_rect(rect).galley(rect.min, g, ink);
        if cut {
            kit::tooltip(ui, &response, value);
        }
    });
}

/// `TestResult`: "ok" in green or "failed" in red, what it found, and the
/// time it took coloured by speed (green under a second, orange under
/// two, red beyond).
fn test_result(ui: &mut Ui, test: Option<&Test>, t: &Tokens) {
    ui.spacing_mut().item_spacing.x = 4.0;
    match test {
        None => {}
        Some(Test::Running) => drop(kit::say(ui, "testing\u{2026}", 12.5, REGULAR, t.muted)),
        Some(Test::Failed(e)) => {
            kit::say(ui, "failed", 12.5, BOLD, t.danger);
            let g = text::line(ui.ctx(), &format!(": {e}"), 12.5, REGULAR, t.muted, 1.3);
            let (rect, response) = ui.allocate_exact_size(vec2(g.size().x.min(ui.available_width().max(40.0)), g.size().y), Sense::hover());
            ui.painter().with_clip_rect(rect).galley(rect.min, g, t.muted);
            kit::tooltip(ui, &response, e);
        }
        Some(Test::Ok(found, ms)) => {
            kit::say(ui, "ok", 12.5, BOLD, STATE_GOOD);
            kit::say(ui, &format!("\u{b7} {found} \u{b7}"), 12.5, REGULAR, t.muted);
            let ink = if *ms < 1000 { STATE_GOOD } else if *ms < 2000 { Color32::from_rgb(0xf0, 0xa9, 0x4a) } else { t.danger };
            kit::say(ui, &format!("{ms} ms"), 12.5, BOLD, ink);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_rows_and_back() {
        let pairs = vec![["cat".to_string(), "feline".to_string()], ["house cat".to_string(), "feline".to_string()], ["dog".to_string(), "canine".to_string()]];
        let rows = to_rows(&pairs);
        assert_eq!(rows, vec![("cat house_cat".to_string(), "feline".to_string()), ("dog".to_string(), "canine".to_string())]);
        assert_eq!(to_pairs(&rows), pairs);
        // several on each side stand for a rule from each to each
        assert_eq!(to_pairs(&[("a b".to_string(), "x y".to_string())]).len(), 4);
        assert!(to_pairs(&[("a".to_string(), String::new())]).is_empty());
    }

    #[test]
    fn cookies_and_caps_read_as_the_web_apps() {
        let cookies = cookies_of(" pixiv.net ", "PHPSESSID=abc=def; other = 1\n=nameless\nnovalue");
        assert_eq!(cookies.iter().map(|c| (c.name.as_str(), c.value.as_str())).collect::<Vec<_>>(), vec![("PHPSESSID", "abc=def"), ("other", "1")]);
        assert!(cookies.iter().all(|c| c.domain == "pixiv.net" && c.path == "/" && c.secure));
        assert_eq!((gb(None).as_str(), gb(Some(8 << 30)).as_str(), gb(Some(3 << 29)).as_str(), gb(Some(512 << 20)).as_str()), ("no cap", "8 GB", "1.5 GB", "512 MB"));
        assert_eq!((size(512).as_str(), size(1536).as_str()), ("512 B", "1.5 KB"));
    }
}
