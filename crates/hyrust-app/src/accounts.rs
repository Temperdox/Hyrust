//! The management view's accounts page (`AccountsPage.tsx`, with the
//! kicks and bans of `Blocks.tsx`): the people who sign in to the booru
//! (and, staff, to this app). Guests are anyone not signed in. A
//! moderator approves sign-ups; an admin makes users moderators, removes
//! them and hands out invite codes; the owner does that to admins too
//! and makes admins. Also here, because they are about people: invite keys
//! (an account and the key its person connects with) and the roles of
//! the library's own making (a name, a rank, what it may do, which pages
//! it may open, what it may see), given to accounts in their rows.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Context, Id, Layout, Margin, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{AccessKeyInfo, AccountSettings, BlockInfo, BlockKind, CustomRole, InviteInfo, NewBlock, NewInvite, Permission, Role, RolesInfo, Sees, SeesLevel, UserInfo};
use hyrust_client::{Client, Me};

use crate::keys::{Chip, chip, head, mono_block, note, permission_labels, typed_tags, wrapped};
use crate::kit::paint::corner;
use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::Tokens;
use crate::kit::{self, Button, Field};
use crate::review::{IdentityCard, ReportsCard, RequestsCard};
use crate::stats::{Date, date};

const DAY_MS: u64 = 86_400_000;
/// How long a kick or ban lasts: its name and its minutes (none: for good).
const DURATIONS: [(&str, Option<u32>); 6] = [("15 minutes", Some(15)), ("1 hour", Some(60)), ("1 day", Some(1440)), ("1 week", Some(10_080)), ("30 days", Some(43_200)), ("for good", None)];
const UNITS: [(&str, f64); 3] = [("minutes", 1.0), ("hours", 60.0), ("days", 1440.0)];
const REVIEWERS: [(Role, &str); 4] = [(Role::User, "users and above"), (Role::Moderator, "moderators and above"), (Role::Admin, "admins and the owner"), (Role::Owner, "the owner only")];

fn at(role: Option<Role>, min: Role) -> bool {
    role.is_some_and(|r| r.rank() >= min.rank())
}

/// The roles `me` may give an account that has `target` now.
fn assignable(me: Option<Role>, target: Role) -> Vec<Role> {
    match me {
        Some(Role::Owner) if target != Role::Owner => vec![Role::Unverified, Role::User, Role::Moderator, Role::Admin],
        Some(Role::Admin) if target.rank() < Role::Admin.rank() => vec![Role::Unverified, Role::User, Role::Moderator],
        _ => Vec::new(),
    }
}

/// How an account signs in, from its source as serde writes it
/// (`"local"`, `{"oidc": ..}`, `{"proxy": ..}`, `{"sync": {"source": ..}}`).
fn source_label(source: &serde_json::Value) -> String {
    if source.as_str() == Some("local") {
        "password".to_string()
    } else if source.get("proxy").is_some() {
        "proxy".to_string()
    } else if source.get("oidc").is_some() {
        "OpenID Connect".to_string()
    } else {
        format!("sync: {}", source.pointer("/sync/source").and_then(|s| s.as_str()).unwrap_or("another service"))
    }
}

fn when(ms: Option<u64>) -> String {
    ms.filter(|ms| *ms > 0).map_or("never".to_string(), |ms| date(ms, Date::Long))
}

fn unit(n: u64, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// "2 days 3 hours", "4 minutes 10 seconds".
fn time_left(ms: u64) -> String {
    let s = ms / 1000;
    let (d, h, m) = (s / 86_400, s % 86_400 / 3600, s % 3600 / 60);
    if d > 0 {
        if h > 0 { format!("{} {}", unit(d, "day"), unit(h, "hour")) } else { unit(d, "day") }
    } else if h > 0 {
        if m > 0 { format!("{} {}", unit(h, "hour"), unit(m, "minute")) } else { unit(h, "hour") }
    } else if m > 0 {
        format!("{} {}", unit(m, "minute"), unit(s % 60, "second"))
    } else {
        unit(s, "second")
    }
}

/// The last millisecond of a day typed as `2026-12-31`, in UTC.
fn day_end_ms(text: &str) -> Option<u64> {
    let mut parts = text.trim().split('-').map(str::parse::<i64>);
    let (y, m, d) = (parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?);
    if parts.next().is_some() || !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // days since 1970-01-01: Howard Hinnant's `days_from_civil`
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days as u64 * DAY_MS + DAY_MS - 1)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Everything the page shows, read in one go.
#[derive(Default)]
struct Loaded {
    me: Option<Me>,
    has_owner: bool,
    users: Vec<UserInfo>,
    invites: Vec<InviteInfo>,
    settings: Option<AccountSettings>,
    blocks: Vec<BlockInfo>,
    /// The roles of the library's own making, and the pages there are;
    /// or why the server would not say.
    roles: Option<RolesInfo>,
    roles_error: Option<String>,
    /// The access keys, for those that act as an account (shown in its row).
    keys: Vec<AccessKeyInfo>,
}

/// Colours a role can have at a click (Discord's palette), a row of
/// bright ones over a row of deep ones.
const ROLE_COLOURS: [&str; 20] = [
    "#1abc9c", "#2ecc71", "#3498db", "#9b59b6", "#e91e63", "#f1c40f", "#e67e22", "#e74c3c", "#95a5a6", "#607d8b",
    "#11806a", "#1f8b4c", "#206694", "#71368a", "#ad1457", "#c27c0e", "#a84300", "#992d22", "#979c9f", "#546e7a",
];

/// `#rrggbb` as a colour.
fn hex_colour(hex: &str) -> Option<egui::Color32> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let n = u32::from_str_radix(h, 16).ok()?;
    Some(egui::Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

/// A role's colour, if it has one.
fn role_colour(r: &CustomRole) -> Option<egui::Color32> {
    r.colour.as_deref().and_then(hex_colour)
}

/// A dot of a role's colour (grey for none), as Discord shows beside a role.
fn colour_dot(ui: &mut Ui, colour: Option<egui::Color32>, t: &Tokens) {
    let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 6.0, colour.unwrap_or(t.muted));
}

/// A role held, as a pill of its colour; with a cross when it may be
/// taken off. Gives whether it was pressed to take it off.
fn role_pill(ui: &mut Ui, r: &CustomRole, removable: bool, t: &Tokens) -> bool {
    let colour = role_colour(r).unwrap_or(t.muted);
    let words = if removable { format!("{}  \u{d7}", r.name) } else { r.name.clone() };
    let g = text::line(ui.ctx(), &words, 11.5, SEMIBOLD, colour, 1.3);
    let size = vec2(g.size().x + 16.0, g.size().y + 6.0);
    let (rect, response) = ui.allocate_exact_size(size, if removable { Sense::click() } else { Sense::hover() });
    let fill = colour.gamma_multiply(if response.hovered() { 0.28 } else { 0.16 });
    ui.painter().rect(rect, corner(999.0), fill, Stroke::new(1.0, colour.gamma_multiply(0.55)), egui::StrokeKind::Inside);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, colour);
    if removable {
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        kit::tooltip(ui, &response, &format!("take {} off", r.name));
        return response.clicked();
    }
    false
}

/// The ranks a role of the library's own making may stand at.
const BASES: [(Role, &str); 3] = [(Role::User, "a user's"), (Role::Moderator, "a moderator's"), (Role::Admin, "an admin's")];
/// What such a role may see: as its rank does, or a level of its own.
const ROLE_SEES: [(Option<SeesLevel>, &str); 5] = [
    (None, "what its rank sees"),
    (Some(SeesLevel::Everything), "everything"),
    (Some(SeesLevel::Staff), "what staff see"),
    (Some(SeesLevel::Users), "what users see"),
    (Some(SeesLevel::Guests), "what guests see"),
];

/// A role being made or changed.
struct RoleForm {
    id: u32,
    name: String,
    base: usize,
    perms: Vec<Permission>,
    /// Whether it names its pages itself, and those it names.
    own_pages: bool,
    pages: Vec<String>,
    /// Which of `ROLE_SEES`, and tags of its own to hide, as typed.
    sees: usize,
    hide: String,
    /// Its colour as `#rrggbb`; empty for none.
    colour: String,
}

impl RoleForm {
    fn new() -> Self {
        Self { id: 0, name: String::new(), base: 0, perms: vec![Permission::SearchForAndFetchFiles], own_pages: false, pages: Vec::new(), sees: 0, hide: String::new(), colour: ROLE_COLOURS[2].to_string() }
    }

    fn of(r: &CustomRole) -> Self {
        Self {
            id: r.id,
            name: r.name.clone(),
            base: BASES.iter().position(|b| b.0 == r.base).unwrap_or(0),
            perms: r.permissions.clone(),
            own_pages: r.pages.is_some(),
            pages: r.pages.clone().unwrap_or_default(),
            sees: r.sees.as_ref().and_then(|s| ROLE_SEES.iter().position(|o| o.0 == Some(s.level))).unwrap_or(0),
            hide: r.sees.as_ref().map_or(String::new(), |s| s.hide.join(", ")),
            colour: r.colour.clone().unwrap_or_default(),
        }
    }

    fn role(&self) -> CustomRole {
        let hide = typed_tags(&self.hide);
        // tags of its own to hide, with no level chosen: on top of its rank's
        let sees = match ROLE_SEES[self.sees.min(ROLE_SEES.len() - 1)].0 {
            Some(level) => Some(Sees { level, hide }),
            None if !hide.is_empty() => Some(Sees { level: SeesLevel::of(BASES[self.base].0), hide }),
            None => None,
        };
        let colour = Some(self.colour.trim().to_string()).filter(|c| !c.is_empty());
        CustomRole { id: self.id, name: self.name.trim().to_string(), colour, base: BASES[self.base.min(2)].0, permissions: self.perms.clone(), pages: self.own_pages.then(|| self.pages.clone()), sees }
    }
}

enum Msg {
    /// A key copied (its name), or why not.
    Copied(Result<String, String>),
    /// A key regenerated: whose, and the new key, shown once.
    Regenerated(Result<(String, String), String>),
    Invited(Result<(String, String), String>),
    Loaded(Box<Loaded>),
    Done(Result<String, String>),
    Addresses(u32, Vec<String>),
}

/// The kick or ban being written: for an account, or for addresses alone.
struct BlockForm {
    user: Option<(u32, String)>,
    kind: usize,
    duration: usize,
    custom: String,
    unit: usize,
    reason: String,
    with_addresses: bool,
    extra: String,
    /// The addresses the account connected from lately, once known.
    seen: Option<Vec<String>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Confirm {
    Remove,
}

pub struct AccountsPage {
    client: Client,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    loaded: Option<Loaded>,
    asked: Instant,
    busy: bool,
    error: Option<String>,
    said: Option<String>,
    /// The sign-up settings as they are being changed.
    draft: Option<AccountSettings>,
    days: String,
    old_password: String,
    new_password: String,
    claim: (String, String),
    adding: (String, String, usize),
    invite: (String, String, String),
    /// The invite key form (their name, their role), and the key made.
    inviting: (String, usize),
    invited: Option<(String, String)>,
    /// The role being made or changed, and the one asked to be removed.
    role_form: Option<RoleForm>,
    /// An account's key whose regenerating (true) or revoking (false) is
    /// being confirmed.
    confirm_key: Option<(String, bool)>,
    /// An account's key just regenerated: whose, and the key, shown once.
    renewed: Option<(String, String)>,
    confirm_role: Option<u32>,
    confirm: Option<(u32, Confirm)>,
    resetting: Option<(u32, String)>,
    blocking: Option<BlockForm>,
    past: bool,
    reports: ReportsCard,
    requests: RequestsCard,
    /// Made when the owner is seen to be the one looking.
    identity: Option<IdentityCard>,
}

impl AccountsPage {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let (reports, requests) = (ReportsCard::new(client.clone(), ctx), RequestsCard::new(client.clone(), ctx));
        let page = Self {
            client,
            tx,
            rx,
            loaded: None,
            asked: Instant::now(),
            busy: false,
            error: None,
            said: None,
            draft: None,
            days: String::new(),
            old_password: String::new(),
            new_password: String::new(),
            claim: (String::new(), String::new()),
            adding: (String::new(), String::new(), 0),
            invite: ("1".to_string(), String::new(), String::new()),
            inviting: (String::new(), 0),
            invited: None,
            role_form: None,
            confirm_key: None,
            renewed: None,
            confirm_role: None,
            confirm: None,
            resetting: None,
            blocking: None,
            past: false,
            reports,
            requests,
            identity: None,
        };
        page.load(ctx);
        page
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&client));
            ctx.request_repaint();
        });
    }

    /// Read everything this credential may see: a moderator the accounts,
    /// the settings and who is kept out; an admin the invite codes too.
    fn load(&self, ctx: &Context) {
        self.run(ctx, |c| {
            let me = c.me().ok();
            let role = me.as_ref().and_then(|m| Role::parse(&m.role));
            let mut l = Loaded { me, has_owner: c.auth_config().ok().and_then(|v| v.get("has_owner").and_then(serde_json::Value::as_bool)).unwrap_or(true), ..Loaded::default() };
            if at(role, Role::Moderator) {
                l.users = c.users().unwrap_or_default();
                l.settings = c.account_settings().ok();
                l.blocks = c.blocks().unwrap_or_default();
                // (a server from before roles could be made answers nothing)
                l.keys = c.access_keys().unwrap_or_default();
                match c.roles() {
                    Ok(r) => l.roles = Some(r),
                    Err(e) => l.roles_error = Some(e.to_string()),
                }
            }
            if at(role, Role::Admin) {
                l.invites = c.invites().unwrap_or_default();
            }
            Msg::Loaded(Box::new(l))
        });
    }

    /// Do something to the accounts, say `done` when it worked, and read
    /// the page again either way.
    fn act(&mut self, ctx: &Context, done: String, work: impl FnOnce(&Client) -> hyrust_client::Result<()> + Send + 'static) {
        self.busy = true;
        self.run(ctx, move |c| Msg::Done(work(c).map(|()| done).map_err(|e| e.to_string())));
    }

    pub fn status(&self) -> String {
        match (&self.said, &self.loaded) {
            (Some(said), _) => said.clone(),
            (None, Some(l)) if !l.users.is_empty() => format!("accounts: {}", l.users.len()),
            _ => "accounts".to_string(),
        }
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Invited(made) => {
                    self.busy = false;
                    match made {
                        Ok(made) => {
                            (self.error, self.said) = (None, Some(format!("invite key made for {}", made.0)));
                            self.invited = Some(made);
                            self.inviting.0.clear();
                        }
                        Err(e) => self.error = Some(e),
                    }
                    self.asked = Instant::now();
                    self.load(ctx);
                }
                Msg::Loaded(l) => {
                    // settings being changed stay as they are typed
                    if self.draft.is_none() || self.draft == self.loaded.as_ref().and_then(|l| l.settings.clone()) {
                        self.draft = l.settings.clone();
                        self.days = l.settings.as_ref().map_or(String::new(), |s| s.session_days.to_string());
                    }
                    self.loaded = Some(*l);
                }
                Msg::Done(done) => {
                    self.busy = false;
                    match done {
                        Ok(said) => (self.error, self.said) = (None, Some(said)),
                        Err(e) => self.error = Some(e),
                    }
                    self.asked = Instant::now();
                    self.load(ctx);
                }
                Msg::Copied(Ok(name)) => (self.error, self.said) = (None, Some(format!("the key \u{201c}{name}\u{201d} is on the clipboard"))),
                Msg::Copied(Err(e)) => self.error = Some(e),
                Msg::Regenerated(made) => {
                    self.busy = false;
                    match made {
                        Ok(made) => (self.error, self.said, self.renewed) = (None, Some(format!("a new key for {}", made.0)), Some(made)),
                        Err(e) => self.error = Some(e),
                    }
                    self.asked = Instant::now();
                    self.load(ctx);
                }
                Msg::Addresses(user, seen) => {
                    if let Some(form) = &mut self.blocking
                        && form.user.as_ref().is_some_and(|u| u.0 == user)
                    {
                        form.seen = Some(seen);
                    }
                }
            }
        }
        // sign-ups arrive and kicks run out on their own
        if self.asked.elapsed() >= Duration::from_secs(30) {
            self.asked = Instant::now();
            self.load(ctx);
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let t = kit::tokens(&ctx);
        // a reported file opened whole takes the page's place until it is closed
        if self.reports.view(ui, space) {
            return;
        }
        let inner = Rect::from_min_max(space.min + vec2(24.0, 6.0), space.max - vec2(24.0, 8.0));
        let Some(l) = self.loaded.take() else {
            ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
                ui.add_space(12.0);
                kit::say(ui, "loading accounts\u{2026}", 13.0, REGULAR, t.muted);
            });
            return;
        };
        let role = l.me.as_ref().and_then(|m| Role::parse(&m.role));
        let wide = inner.width() >= 1000.0;
        let main = if wide {
            let side = Rect::from_min_max(inner.min, pos2(inner.left() + 420.0, inner.bottom()));
            ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
                kit::scroll::page(ui, "accounts-side", |ui| {
                    ui.add_space(12.0);
                    ui.spacing_mut().item_spacing.y = 16.0;
                    self.side(ui, &l, role, &t);
                    ui.add_space(48.0);
                });
            });
            Rect::from_min_max(pos2(side.right() + 16.0, inner.top()), inner.max)
        } else {
            inner
        };
        ui.scope_builder(UiBuilder::new().max_rect(main), |ui| {
            kit::scroll::page(ui, "accounts-main", |ui| {
                ui.add_space(12.0);
                ui.spacing_mut().item_spacing.y = 16.0;
                if !wide {
                    self.side(ui, &l, role, &t);
                }
                self.main(ui, &l, role, &t);
                ui.add_space(48.0);
            });
        });
        self.block_dialog(&ctx, role, &t);
        self.loaded = Some(l);
    }

    // ------------------------------------------------------------- the side

    fn side(&mut self, ui: &mut Ui, l: &Loaded, role: Option<Role>, t: &Tokens) {
        let ctx = ui.ctx().clone();
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "you", 14.0, BOLD, t.text);
            let Some(me) = &l.me else { return note(ui, "the server did not say who this is", t) };
            let how = match me.kind.as_str() {
                "session" => "signed in as",
                "key" => "connected with the key",
                _ => "connected as",
            };
            note(ui, &format!("{how} {} \u{b7} {}", me.name, me.role), t);
            if me.kind != "session" {
                return;
            }
            // `PasswordForm`
            let width = ui.available_width();
            Field::new(&mut self.old_password).password().hint("current password").width(width).id(Id::unique("accounts-old-password")).show(ui);
            Field::new(&mut self.new_password).password().hint("new password (8+)").width(width).id(Id::unique("accounts-new-password")).show(ui);
            if ui.add(Button::new("change password").small().enabled(!self.old_password.is_empty() && self.new_password.chars().count() >= 8 && !self.busy)).clicked() {
                let (old, new) = (std::mem::take(&mut self.old_password), std::mem::take(&mut self.new_password));
                self.act(&ctx, "password changed; your other sessions ended".to_string(), move |c| c.change_password(&old, &new));
            }
        });
        if !l.has_owner && at(role, Role::Admin) {
            kit::card(ui, 16.0, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                kit::say(ui, "claim ownership", 14.0, BOLD, t.text);
                note(ui, "This library has no owner yet. Make your own account as the owner: the one person who makes admins and passes ownership on.", t);
                let width = ui.available_width();
                kit::labelled_field(ui, "name", Field::new(&mut self.claim.0).width(width).id(Id::unique("accounts-claim-name")));
                kit::labelled_field(ui, "password", Field::new(&mut self.claim.1).password().hint("at least 8 characters").width(width).id(Id::unique("accounts-claim-password")));
                if ui.add(Button::new("become the owner").primary().enabled(self.claim.0.trim().chars().count() >= 3 && self.claim.1.chars().count() >= 8 && !self.busy)).clicked() {
                    let (name, password) = (self.claim.0.trim().to_string(), std::mem::take(&mut self.claim.1));
                    self.claim.0.clear();
                    self.act(&ctx, format!("{name} is the owner"), move |c| c.claim_owner(&name, &password));
                }
            });
        }
        if let (Some(saved), Some(mut s)) = (&l.settings, self.draft.clone()) {
            let can_edit = at(role, Role::Admin);
            let mut save = false;
            kit::card(ui, 16.0, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.add_enabled_ui(can_edit, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    kit::say(ui, "sign-up and guests", 14.0, BOLD, t.text);
                    kit::checkbox(ui, &mut s.guest_browse, "guests may browse the booru");
                    note(ui, "content rules for guests apply; this app stays closed to them", t);
                    kit::checkbox(ui, &mut s.signup_approval, "sign-ups wait for a moderator's approval");
                    kit::checkbox(ui, &mut s.signup_invites, "an invite code lets people in at once");
                    kit::checkbox(ui, &mut s.signup_open, "open: anyone who signs up is a user at once");
                    note(
                        ui,
                        if !s.signup_open && !s.signup_approval && !s.signup_invites {
                            "Sign-up is closed: accounts are added here only."
                        } else if s.signup_open {
                            "Anyone can sign up and use the booru straight away."
                        } else if s.signup_approval && s.signup_invites {
                            "With a code, people get in at once; without one, they wait for approval."
                        } else if s.signup_invites {
                            "Signing up needs an invite code."
                        } else {
                            "Every sign-up waits for approval."
                        },
                        t,
                    );
                    let width = ui.available_width();
                    if kit::labelled_field(ui, "sign-ins last (days)", Field::new(&mut self.days).width(width).id(Id::unique("accounts-session-days"))).changed() {
                        s.session_days = self.days.trim().parse::<u32>().unwrap_or(1).clamp(1, 3650);
                    }
                    for (title, label, salt, role_of, users_of) in [
                        ("subscription requests", "accepted or denied by", "accounts-request-role", &mut s.request_role, &mut s.request_users),
                        ("post review", "reported posts are reviewed by", "accounts-report-role", &mut s.report_role, &mut s.report_users),
                    ] {
                        kit::say(ui, title, 14.0, BOLD, t.text);
                        let mut chosen = REVIEWERS.iter().position(|r| r.0 == *role_of).unwrap_or(1);
                        let names: Vec<&str> = REVIEWERS.iter().map(|r| r.1).collect();
                        if kit::labelled(ui, label, |ui| kit::select(ui, salt, &mut chosen, &names, width)) {
                            *role_of = REVIEWERS[chosen].0;
                        }
                        // accounts below that role can be let in one by one
                        let below: Vec<&UserInfo> = l.users.iter().filter(|u| is_active(u) && u.role.rank() >= Role::User.rank() && u.role.rank() < role_of.rank()).collect();
                        if !below.is_empty() {
                            note(ui, "and these accounts as well:", t);
                            for u in below {
                                let mut on = users_of.contains(&u.id);
                                if kit::checkbox(ui, &mut on, &format!("{} ({})", u.name, u.role.name())).changed() {
                                    if on {
                                        users_of.push(u.id);
                                    } else {
                                        users_of.retain(|x| *x != u.id);
                                    }
                                }
                            }
                        }
                    }
                });
                if can_edit {
                    save = ui.add(Button::new("save").primary().enabled(s != *saved && !self.busy)).clicked();
                }
            });
            self.draft = Some(s.clone());
            if save {
                self.act(&ctx, "account settings saved".to_string(), move |c| c.set_account_settings(&s).map(|_| ()));
            }
        }
        if at(role, Role::Admin) {
            kit::card(ui, 16.0, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                kit::say(ui, "add an account", 14.0, BOLD, t.text);
                let width = ui.available_width();
                kit::labelled_field(ui, "name", Field::new(&mut self.adding.0).hint("3 to 32 letters, digits, _ - .").width(width).id(Id::unique("accounts-add-name")));
                kit::labelled_field(ui, "password", Field::new(&mut self.adding.1).password().hint("at least 8 characters").width(width).id(Id::unique("accounts-add-password")));
                let roles: &[Role] = if role == Some(Role::Owner) { &[Role::User, Role::Moderator, Role::Admin] } else { &[Role::User, Role::Moderator] };
                let names: Vec<&str> = roles.iter().map(|r| r.name()).collect();
                self.adding.2 = self.adding.2.min(roles.len() - 1);
                kit::labelled(ui, "role", |ui| kit::select(ui, "accounts-add-role", &mut self.adding.2, &names, width));
                if ui.add(Button::new("add").primary().enabled(self.adding.0.trim().chars().count() >= 3 && self.adding.1.chars().count() >= 8 && !self.busy)).clicked() {
                    let (name, password, role) = (self.adding.0.trim().to_string(), std::mem::take(&mut self.adding.1), roles[self.adding.2]);
                    self.adding.0.clear();
                    self.act(&ctx, format!("added {name}"), move |c| c.create_user(&name, &password, role));
                }
            });
            self.invite_key(ui, role, t);
        }
        if let Some(e) = &self.error {
            wrapped(ui, e, 12.5, t.danger);
        }
    }

    /// One key that acts as an account: copy, regenerate, revoke; and the
    /// new key once regenerated.
    fn account_key(&mut self, ui: &mut Ui, k: &AccessKeyInfo, who: &str, t: &Tokens) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            kit::say(ui, &format!("key \u{201c}{}\u{201d}", k.name), 12.5, SEMIBOLD, t.text_soft);
            kit::say(ui, &format!("{}\u{2026} \u{b7} made {}", k.key_prefix, date(k.created_ms, Date::Long)), 12.0, REGULAR, t.muted);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (prefix, name, who) = (k.key_prefix.clone(), k.name.clone(), who.to_string());
                match self.confirm_key.clone().filter(|(p, _)| *p == k.key_prefix) {
                    Some((_, regen)) => {
                        if ui.add(Button::new("keep").small().link()).clicked() {
                            self.confirm_key = None;
                        }
                        let word = if regen { "regenerate: the old key stops working" } else { "revoke for good" };
                        if ui.add(Button::new(word).small().danger().enabled(!self.busy)).clicked() {
                            self.confirm_key = None;
                            self.busy = true;
                            if regen {
                                self.run(&ctx, move |c| Msg::Regenerated(c.regenerate_key(&prefix).map(|key| (who, key)).map_err(|e| e.to_string())));
                            } else {
                                self.act(&ctx, format!("revoked {who}'s key \u{201c}{name}\u{201d}"), move |c| c.revoke_key(&prefix).map(|_| ()));
                            }
                        }
                    }
                    None => {
                        if ui.add(Button::new("revoke").small()).clicked() {
                            self.confirm_key = Some((k.key_prefix.clone(), false));
                        }
                        if ui.add(Button::new("regenerate").small()).clicked() {
                            self.confirm_key = Some((k.key_prefix.clone(), true));
                        }
                        if ui.add(Button::new("copy key").small()).clicked() {
                            let ctx2 = ctx.clone();
                            self.run(&ctx, move |c| match c.reveal_key(&prefix) {
                                Ok(key) => {
                                    ctx2.copy_text(key);
                                    Msg::Copied(Ok(name))
                                }
                                Err(e) => Msg::Copied(Err(e.to_string())),
                            });
                        }
                    }
                }
            });
        });
        if let Some((_, key)) = self.renewed.clone().filter(|(w, _)| w == who) {
            note(ui, "The new key, shown this once; the old one no longer works.", t);
            egui::Frame::NONE.fill(t.primary_bg).corner_radius(corner(10.0)).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                mono_block(ui, &key, 13.0, t.primary_fg, true);
            });
            ui.horizontal(|ui| {
                if ui.add(Button::new("copy the key").small()).clicked() {
                    ui.ctx().copy_text(key.clone());
                }
                if ui.add(Button::new("done").small()).clicked() {
                    self.renewed = None;
                }
            });
        }
    }

    /// Invite keys: an account for a person and the key they connect with,
    /// in the app's "invite key" field. The key acts as their account.
    fn invite_key(&mut self, ui: &mut Ui, role: Option<Role>, t: &Tokens) {
        let roles: &[Role] = if role == Some(Role::Owner) { &[Role::User, Role::Moderator, Role::Admin] } else { &[Role::User, Role::Moderator] };
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "invite someone", 14.0, BOLD, t.text);
            note(ui, "Make an invite key for a person: it makes their account and the key they connect with, in the app's \u{201c}invite key\u{201d} field. Whoever connects with it is that account, with its name, role, presence and messages. Revoking the key (on the keys page) leaves the account.", t);
            let width = ui.available_width();
            kit::labelled_field(ui, "their name", Field::new(&mut self.inviting.0).hint("the name they will have here").width(width).id(Id::unique("accounts-invite-name")));
            let names: Vec<&str> = roles.iter().map(|r| r.name()).collect();
            self.inviting.1 = self.inviting.1.min(roles.len() - 1);
            kit::labelled(ui, "role", |ui| kit::select(ui, "accounts-invite-role", &mut self.inviting.1, &names, width));
            if ui.add(Button::new("make invite key").primary().enabled(!self.inviting.0.trim().is_empty() && !self.busy)).clicked() {
                let (name, role) = (self.inviting.0.trim().to_string(), roles[self.inviting.1]);
                self.busy = true;
                self.run(ui.ctx(), move |c| Msg::Invited(c.invite_key(&name, role).map(|r| (r.name, r.access_key)).map_err(|e| e.to_string())));
            }
            if let Some((name, key)) = self.invited.clone() {
                kit::say(ui, &format!("invite key for {name}"), 12.5, BOLD, t.text);
                note(ui, "Send it to them privately. It is shown this once.", t);
                egui::Frame::NONE.fill(t.primary_bg).corner_radius(corner(10.0)).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    mono_block(ui, &key, 13.0, t.primary_fg, true);
                });
                ui.horizontal(|ui| {
                    if ui.add(Button::new("copy the key").small()).clicked() {
                        ui.ctx().copy_text(key.clone());
                    }
                    if ui.add(Button::new("done").small()).clicked() {
                        self.invited = None;
                    }
                });
            }
        });
    }

    /// The roles of the library's own making: each with its rank, what it
    /// may do, its pages and what it sees; making and changing one.
    fn roles(&mut self, ui: &mut Ui, l: &Loaded, role: Option<Role>, t: &Tokens) {
        let Some(info) = &l.roles else {
            // say why there are none, rather than leave the card out
            if at(role, Role::Admin) {
                kit::card(ui, 16.0, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    kit::say(ui, "roles", 14.0, BOLD, t.text);
                    let why = l.roles_error.as_deref().unwrap_or("no answer");
                    let old = why.contains("404") || why.to_ascii_lowercase().contains("not found");
                    wrapped(ui, &if old { "This server is from before roles could be made. Update the server (hyrustd) to make roles with a name, a colour and permissions of their own.".to_string() } else { format!("The server would not list the roles: {why}") }, 12.5, t.danger);
                });
            }
            return;
        };
        let ctx = ui.ctx().clone();
        let owner = role == Some(Role::Owner);
        let labels = permission_labels();
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                kit::say(ui, "roles", 14.0, BOLD, t.text);
                kit::say(ui, &info.roles.len().to_string(), 13.0, REGULAR, t.muted);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if info.may_edit && self.role_form.is_none() && ui.add(Button::new("new role").small()).clicked() {
                        self.role_form = Some(RoleForm::new());
                    }
                });
            });
            note(ui, "Roles are ranked, highest first: an account may hold several, and the highest one it holds decides what it may do, which booru pages it may open, what it sees and its colour. Each stands at a built-in rank (user, moderator or admin), which says whom it may manage, and never goes above a role of a higher rank. The owner stands above them all. Give roles in the account's row.", t);
            if info.roles.is_empty() && self.role_form.is_none() {
                kit::say(ui, "no roles of your own yet", 12.5, REGULAR, t.muted);
            }
            let order: Vec<u32> = info.roles.iter().map(|x| x.id).collect();
            for (at, r) in info.roles.iter().enumerate() {
                if self.role_form.as_ref().is_some_and(|f| f.id == r.id) {
                    continue;
                }
                let may = info.may_edit && (owner || r.base != Role::Admin);
                let holders = l.users.iter().filter(|u| u.custom_roles.contains(&r.id) || u.custom_role == Some(r.id)).count();
                // moved within its rank only: the server holds to it too
                let up = at > 0 && info.roles[at - 1].base == r.base;
                let down = info.roles.get(at + 1).is_some_and(|n| n.base == r.base);
                row_box(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        kit::say(ui, &format!("{}", at + 1), 12.0, SEMIBOLD, t.muted);
                        colour_dot(ui, role_colour(r), t);
                        kit::say(ui, &r.name, 13.0, BOLD, role_colour(r).unwrap_or(t.text));
                        let rank = BASES.iter().find(|b| b.0 == r.base).map_or("a user's", |b| b.1);
                        kit::say(ui, &format!("at {rank} rank \u{b7} {}", unit(holders as u64, "account")), 12.0, REGULAR, t.muted);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if !may {
                                return;
                            }
                            if self.confirm_role == Some(r.id) {
                                if ui.add(Button::new("keep").small().link()).clicked() {
                                    self.confirm_role = None;
                                }
                                if ui.add(Button::new("remove for good").small().danger().enabled(!self.busy)).clicked() {
                                    self.confirm_role = None;
                                    let (id, name) = (r.id, r.name.clone());
                                    self.act(&ctx, format!("removed the role {name}"), move |c| c.delete_role(id));
                                }
                            } else {
                                if ui.add(Button::new("remove").small()).clicked() {
                                    self.confirm_role = Some(r.id);
                                }
                                if ui.add(Button::new("change").small()).clicked() {
                                    self.role_form = Some(RoleForm::of(r));
                                }
                                for (word, go, to) in [("move down", down, at + 1), ("move up", up, at.wrapping_sub(1))] {
                                    if go && ui.add(Button::new(word).small().enabled(!self.busy)).clicked() {
                                        let mut new = order.clone();
                                        new.swap(at, to);
                                        let said = format!("moved {} {}", r.name, if to < at { "up" } else { "down" });
                                        self.act(&ctx, said, move |c| c.order_roles(&new).map(|_| ()));
                                    }
                                }
                            }
                        });
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        if r.permissions.is_empty() {
                            chip(ui, "may do nothing", Chip::Muted, false, t);
                        } else if r.permissions.len() >= labels.len() {
                            chip(ui, "may do everything", Chip::Warn, false, t);
                        } else {
                            for (_, label, _) in labels.iter().filter(|p| r.permissions.contains(&p.0)) {
                                chip(ui, label, Chip::Plain, false, t);
                            }
                        }
                    });
                    let pages = match &r.pages {
                        None => "the pages its rank may open".to_string(),
                        Some(p) if p.is_empty() => "no booru pages".to_string(),
                        Some(p) => format!("pages: {}", p.join(", ")),
                    };
                    let sees = match &r.sees {
                        None => "sees what its rank sees".to_string(),
                        Some(s) if s.hide.is_empty() => format!("sees {}", s.level.label()),
                        Some(s) => format!("sees {}, never files tagged {}", s.level.label(), s.hide.join(", ")),
                    };
                    note(ui, &format!("{pages} \u{b7} {sees}"), t);
                });
            }
            let mut close = false;
            if let Some(form) = &mut self.role_form {
                row_box(ui, t, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    kit::say(ui, if form.id == 0 { "new role" } else { "change the role" }, 13.0, BOLD, t.text);
                    let width = ui.available_width().min(520.0);
                    kit::labelled_field(ui, "name", Field::new(&mut form.name).hint("e.g. tagger, trusted, junior moderator").width(width).id(Id::unique("accounts-role-name")));
                    // colour: a swatch to click, or one's own; shown on its holders' names
                    kit::say(ui, "colour", 12.5, BOLD, t.text_soft);
                    let chosen = hex_colour(&form.colour);
                    for row in [&ROLE_COLOURS[..10], &ROLE_COLOURS[10..]] {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for hex in row {
                                let c = hex_colour(hex).unwrap_or(t.muted);
                                let (rect, r) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                                ui.painter().rect_filled(rect, corner(6.0), c);
                                if chosen == Some(c) {
                                    ui.painter().rect_stroke(rect.expand(2.5), corner(8.0), Stroke::new(2.0, t.text), egui::StrokeKind::Outside);
                                }
                                if r.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if r.clicked() {
                                    form.colour = (*hex).to_string();
                                }
                            }
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        Field::new(&mut form.colour).hint("#rrggbb").width(120.0).id(Id::unique("accounts-role-colour")).show(ui);
                        if ui.add(Button::new("no colour").small().link()).clicked() {
                            form.colour.clear();
                        }
                        // how it will look on a name
                        let shown = if form.name.trim().is_empty() { "new role" } else { form.name.trim() };
                        colour_dot(ui, hex_colour(&form.colour), t);
                        kit::say(ui, shown, 13.0, BOLD, hex_colour(&form.colour).unwrap_or(t.text));
                    });
                    let bad_colour = !form.colour.trim().is_empty() && hex_colour(&form.colour).is_none();
                    if bad_colour {
                        wrapped(ui, "a colour is # and six hex digits, like #3498db", 12.0, t.danger);
                    }
                    let bases: Vec<&str> = BASES.iter().take(if owner { 3 } else { 2 }).map(|b| b.1).collect();
                    form.base = form.base.min(bases.len() - 1);
                    kit::labelled(ui, "its rank (whom it may manage, and what it is counted as wherever a rank is asked)", |ui| kit::select(ui, "accounts-role-base", &mut form.base, &bases, width));
                    kit::say(ui, "what it may do", 12.5, BOLD, t.text_soft);
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        for (id, label, detail) in &labels {
                            let mut on = form.perms.contains(id);
                            let response = kit::checkbox(ui, &mut on, label);
                            ui.horizontal(|ui| {
                                ui.add_space(26.0);
                                note(ui, detail, t);
                            });
                            if response.changed() {
                                if on {
                                    form.perms.push(*id);
                                } else {
                                    form.perms.retain(|p| p != id);
                                }
                            }
                        }
                    });
                    kit::say(ui, "the booru pages it may open", 12.5, BOLD, t.text_soft);
                    let mut by_rank = !form.own_pages;
                    if kit::checkbox(ui, &mut by_rank, "those its rank may open").changed() {
                        form.own_pages = !by_rank;
                        if form.own_pages && form.pages.is_empty() {
                            // start from every page; untick what it should not open
                            form.pages = info.pages.iter().map(|p| p.0.clone()).collect();
                        }
                    }
                    if form.own_pages {
                        ui.scope(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            for (id, label) in &info.pages {
                                let mut on = form.pages.contains(id);
                                if kit::checkbox(ui, &mut on, label).changed() {
                                    if on {
                                        form.pages.push(id.clone());
                                    } else {
                                        form.pages.retain(|p| p != id);
                                    }
                                }
                            }
                        });
                    }
                    let sees: Vec<&str> = ROLE_SEES.iter().map(|o| o.1).collect();
                    kit::labelled(ui, "what it may see (whose content rules apply)", |ui| kit::select(ui, "accounts-role-sees", &mut form.sees, &sees, width));
                    kit::labelled_field(ui, "never show it files tagged (optional, commas between)", Field::new(&mut form.hide).hint("e.g. private, rating:explicit").width(width).id(Id::unique("accounts-role-hide")));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if ui.add(Button::new(if form.id == 0 { "make the role" } else { "save" }).primary().enabled(!form.name.trim().is_empty() && !bad_colour && !self.busy)).clicked() {
                            let made = form.role();
                            let said = if form.id == 0 { format!("made the role {}", made.name) } else { format!("saved the role {}", made.name) };
                            self.busy = true;
                            let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
                            std::thread::spawn(move || {
                                let _ = tx.send(Msg::Done(client.save_role(&made).map(|_| said).map_err(|e| e.to_string())));
                                ctx.request_repaint();
                            });
                            close = true;
                        }
                        if ui.add(Button::new("cancel").link()).clicked() {
                            close = true;
                        }
                    });
                });
            }
            if close {
                self.role_form = None;
            }
        });
    }

    // ------------------------------------------------------------- the main

    fn main(&mut self, ui: &mut Ui, l: &Loaded, role: Option<Role>, t: &Tokens) {
        let ctx = ui.ctx().clone();
        if !at(role, Role::Moderator) {
            kit::card(ui, 16.0, |ui| kit::say(ui, "Managing accounts needs a moderator or above.", 13.0, REGULAR, t.muted));
            return;
        }
        let me_name = l.me.as_ref().map(|m| m.name.as_str());
        // the roles of the library's own making, for those who may give them
        let custom: &[CustomRole] = l.roles.as_ref().map_or(&[], |r| r.roles.as_slice());
        let may_give = l.roles.as_ref().is_some_and(|r| r.may_edit);
        // waiting for approval: unverified accounts ("pending" is how they were kept before that role)
        let (pending, others): (Vec<&UserInfo>, Vec<&UserInfo>) = l.users.iter().partition(|u| status_of(u) == "pending" || (u.role == Role::Unverified && is_active(u)));
        kit::attention_card(ui, 16.0, !pending.is_empty(), |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            head(ui, "waiting for approval", pending.len(), &if pending.is_empty() { t.clone() } else { t.on_gradient() });
            if pending.is_empty() {
                kit::say(ui, "nobody is waiting", 12.5, REGULAR, t.muted);
            }
            for u in &pending {
                row_box(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        kit::say(ui, &u.name, 13.0, BOLD, t.text);
                        kit::say(ui, &format!("signed up {}", when(Some(u.created_ms))), 12.0, REGULAR, t.muted);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let (id, name) = (u.id, u.name.clone());
                            if ui.add(Button::new("turn down").small().enabled(!self.busy)).clicked() {
                                self.act(&ctx, format!("turned down {name}"), move |c| c.reject_user(id));
                            } else if ui.add(Button::new("approve").small().primary().enabled(!self.busy)).clicked() {
                                self.act(&ctx, format!("approved {name}"), move |c| c.approve_user(id));
                            }
                        });
                    });
                });
            }
        });
        let now = now_ms();
        let live = |b: &BlockInfo| b.active && b.until_ms.is_none_or(|until| until > now);
        self.reports.ui(ui, t);
        self.requests.ui(ui, t);
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            head(ui, "accounts", others.len(), t);
            for u in &others {
                let kept = l.blocks.iter().find(|b| live(b) && b.user == Some(u.id));
                let keys: Vec<&AccessKeyInfo> = l.keys.iter().filter(|k| k.account.as_deref() == Some(u.name.as_str())).collect();
                self.user_row(ui, u, role, me_name, kept, now, custom, may_give, &keys, t);
            }
        });
        self.roles(ui, l, role, t);
        // `BlocksCard`: who is kept out, with the time left and "lift"
        let (active, over): (Vec<&BlockInfo>, Vec<&BlockInfo>) = l.blocks.iter().partition(|b| live(b));
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                kit::say(ui, "kicked and banned", 14.0, BOLD, t.text);
                kit::say(ui, &active.len().to_string(), 13.0, REGULAR, t.muted);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if at(role, Role::Admin) && ui.add(Button::new("block an address").small()).clicked() {
                        self.blocking = Some(BlockForm { user: None, kind: 1, duration: 5, custom: String::new(), unit: 1, reason: String::new(), with_addresses: false, extra: String::new(), seen: None });
                    }
                });
            });
            if active.is_empty() {
                kit::say(ui, "nobody is kept out", 12.5, REGULAR, t.muted);
            }
            let mut rows = active;
            if !over.is_empty() {
                let n = over.len();
                if self.past {
                    rows.extend(over);
                }
                for (i, b) in rows.iter().enumerate() {
                    if i + n == rows.len() && self.past && ui.add(Button::new(&format!("hide {n} past")).small().link()).clicked() {
                        self.past = false;
                    }
                    self.block_row(ui, b, live(b), now, t);
                }
                if !self.past && ui.add(Button::new(&format!("show {n} past")).small().link()).clicked() {
                    self.past = true;
                }
            } else {
                for b in &rows {
                    self.block_row(ui, b, true, now, t);
                }
            }
        });
        if at(role, Role::Admin) {
            self.invites(ui, l, now, t);
        }
        if role == Some(Role::Owner) {
            let client = self.client.clone();
            self.identity.get_or_insert_with(|| IdentityCard::new(client, &ctx)).ui(ui, t);
        }
        // what a card did is the status line's to say
        if let Some(said) = [self.reports.take_said(), self.requests.take_said(), self.identity.as_mut().and_then(IdentityCard::take_said)].into_iter().flatten().next_back() {
            self.said = Some(said);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn user_row(&mut self, ui: &mut Ui, u: &UserInfo, my_role: Option<Role>, me_name: Option<&str>, kept: Option<&BlockInfo>, now: u64, custom: &[CustomRole], may_give: bool, keys: &[&AccessKeyInfo], t: &Tokens) {
        let ctx = ui.ctx().clone();
        let roles = assignable(my_role, u.role);
        // roles made here that stand at a rank this one may give
        let own: Vec<&CustomRole> = custom.iter().filter(|r| may_give && roles.contains(&r.base)).collect();
        // the roles of the library's own it holds, highest first; the
        // highest decides, and gives its colour
        let holding: Vec<&CustomRole> = custom.iter().filter(|r| u.custom_roles.contains(&r.id) || u.custom_role == Some(r.id)).collect();
        let held = holding.first().copied();
        let source = serde_json::to_value(&u.source).unwrap_or_default();
        let local = source.as_str() == Some("local");
        let manage = !roles.is_empty();
        let disabled = status_of(u) == "disabled";
        // a signed-in account is the one of its own name; a key is nobody's
        let mine = me_name == Some(u.name.as_str()) && my_role == Some(u.role);
        // moderators and above keep out anyone below their own role
        let can_block = at(my_role, Role::Moderator) && !mine && my_role.is_some_and(|r| r.rank() > u.role.rank());
        let (id, name) = (u.id, u.name.clone());
        row_box(ui, t, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if let Some(r) = held {
                    colour_dot(ui, role_colour(r), t);
                }
                kit::say(ui, &u.name, 13.0, BOLD, if disabled { t.muted } else { held.and_then(role_colour).unwrap_or(t.text) });
                if mine {
                    chip(ui, "you", Chip::Plain, false, t);
                }
                // the owner takes their own labels off; others, whoever gives the role
                let owner_self = mine && u.role == Role::Owner;
                let ids: Vec<u32> = holding.iter().map(|r| r.id).collect();
                for r in &holding {
                    let removable = local && (owner_self || own.iter().any(|o| o.id == r.id));
                    if role_pill(ui, r, removable, t) {
                        let rest: Vec<u32> = ids.iter().copied().filter(|x| *x != r.id).collect();
                        let said = format!("took {} off {}", r.name, if owner_self { "you".to_string() } else { name.clone() });
                        self.act(&ctx, said, move |c| c.set_roles(id, &rest).map(|_| ()));
                    }
                }
                let invite = u.invite.as_ref().map_or(String::new(), |i| format!(" \u{b7} invite {i}"));
                kit::say(ui, &format!("{} \u{b7} last sign-in {}{invite}", source_label(&source), when(u.last_login_ms)), 12.0, REGULAR, t.muted);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if let Some(b) = kept {
                        let left = b.until_ms.map_or("for good".to_string(), |until| time_left(until.saturating_sub(now)));
                        let response = chip(ui, &format!("{} \u{b7} {left}", if b.kind == BlockKind::Kick { "kicked" } else { "banned" }), Chip::Warn, false, t);
                        if !b.reason.is_empty() {
                            kit::tooltip(ui, &response, &b.reason);
                        }
                    }
                    if disabled {
                        chip(ui, "disabled", Chip::Muted, false, t);
                    }
                    // a role to add: those this one may give, not held yet
                    let addable: Vec<&CustomRole> = if owner_self { custom.iter().collect() } else if manage && local { own.clone() } else { Vec::new() };
                    let addable: Vec<&CustomRole> = addable.into_iter().filter(|r| !ids.contains(&r.id)).collect();
                    if !addable.is_empty() {
                        let names: Vec<&str> = std::iter::once("add a role").chain(addable.iter().map(|r| r.name.as_str())).collect();
                        let mut chosen = 0;
                        if kit::select(ui, &format!("accounts-add-role-{id}"), &mut chosen, &names, 150.0)
                            && let Some(r) = chosen.checked_sub(1).and_then(|at| addable.get(at))
                        {
                            let mut with = ids.clone();
                            with.push(r.id);
                            let said = if owner_self { format!("you wear {} (still the owner)", r.name) } else { format!("{name} has the role {}", r.name) };
                            self.act(&ctx, said, move |c| c.set_roles(id, &with).map(|_| ()));
                        }
                    }
                    if manage && local {
                        // the built-in rank; with roles held, the highest one's
                        let names: Vec<&str> = roles.iter().map(|r| r.name()).collect();
                        let mut names = names;
                        let mut chosen = roles.iter().position(|r| *r == u.role).unwrap_or_else(|| {
                            names.push(u.role.name());
                            names.len() - 1
                        });
                        let picked = kit::select(ui, &format!("accounts-role-{id}"), &mut chosen, &names, 140.0);
                        if picked && chosen < roles.len() {
                            let role = roles[chosen];
                            let said = if holding.is_empty() { format!("{name} is now {}", role.name()) } else { format!("{name} is now {} (their roles taken off)", role.name()) };
                            self.act(&ctx, said, move |c| c.update_user(id, &serde_json::json!({ "role": role })));
                        }
                    } else {
                        let response = chip(ui, u.role.name(), if u.role == Role::Owner { Chip::Warn } else { Chip::Plain }, false, t);
                        if !local {
                            kit::tooltip(ui, &response, "this role comes from another service");
                        }
                        if u.role == Role::Owner {
                            kit::tooltip(ui, &response, "The owner stands above every role, for good: roles worn show their names and colour and take nothing away.");
                        }
                    }
                });
            });
            // the keys that act as this account (an invite key, the owner's
            // own), each with what can be done to it
            for k in keys {
                self.account_key(ui, k, &name, t);
            }
            if !(manage || (can_block && kept.is_none())) {
                return;
            }
            // `.account-actions`
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                if can_block && kept.is_none() {
                    for (kind, word, duration) in [(0, "kick", 1), (1, "ban", 5)] {
                        if ui.add(Button::new(word).small()).clicked() {
                            self.blocking = Some(BlockForm { user: Some((id, name.clone())), kind, duration, custom: String::new(), unit: 1, reason: String::new(), with_addresses: false, extra: String::new(), seen: None });
                            if at(my_role, Role::Admin) {
                                self.run(&ctx, move |c| Msg::Addresses(id, c.user_addresses(id).unwrap_or_default()));
                            }
                        }
                    }
                }
                if !manage {
                    return;
                }
                if ui.add(Button::new(if disabled { "enable" } else { "disable" }).small().enabled(!self.busy)).clicked() {
                    let name = name.clone();
                    self.act(&ctx, format!("{name} {}", if disabled { "enabled" } else { "disabled" }), move |c| c.update_user(id, &serde_json::json!({ "disabled": !disabled })));
                }
                if local {
                    match &mut self.resetting {
                        Some((who, password)) if *who == id => {
                            Field::new(password).password().hint("new password (8+)").width(190.0).id(Id::unique(("accounts-reset", id))).show(ui);
                            let long = password.chars().count() >= 8;
                            if ui.add(Button::new("set").small().primary().enabled(long && !self.busy)).clicked() {
                                let (password, name) = (std::mem::take(password), name.clone());
                                self.resetting = None;
                                self.act(&ctx, format!("{name}'s password reset"), move |c| c.update_user(id, &serde_json::json!({ "password": password })));
                            } else if ui.add(Button::new("cancel").small().link()).clicked() {
                                self.resetting = None;
                            }
                        }
                        _ => {
                            if ui.add(Button::new("reset password").small()).clicked() {
                                self.resetting = Some((id, String::new()));
                            }
                        }
                    }
                }
                let asking = self.confirm.filter(|c| c.0 == id).map(|c| c.1);
                let sure = asking == Some(Confirm::Remove);
                let button = Button::new(if sure { "remove for good" } else { "remove" }).small();
                if ui.add(if sure { button.danger() } else { button }).clicked() {
                    if sure {
                        self.confirm = None;
                        let name = name.clone();
                        self.act(&ctx, format!("removed {name}"), move |c| c.delete_user(id));
                    } else {
                        self.confirm = Some((id, Confirm::Remove));
                    }
                }
                if asking.is_some() && ui.add(Button::new("keep").small().link()).clicked() {
                    self.confirm = None;
                }
            });
        });
    }

    fn block_row(&mut self, ui: &mut Ui, b: &BlockInfo, on: bool, now: u64, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let who = b.user_name.clone().unwrap_or_else(|| b.addresses.join(", "));
        let word = if b.kind == BlockKind::Kick { "kicked" } else { "banned" };
        row_box(ui, t, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                chip(ui, word, if on { Chip::Warn } else { Chip::Muted }, false, t);
                kit::say(ui, &who, 13.0, BOLD, if on { t.text } else { t.muted });
                if b.user_name.is_some() && !b.addresses.is_empty() {
                    kit::say(ui, &format!("+ {}", b.addresses.join(", ")), 12.0, REGULAR, t.muted);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    if on {
                        if ui.add(Button::new("lift").small().enabled(!self.busy)).clicked() {
                            let (id, kind) = (b.id, if b.kind == BlockKind::Kick { "kick" } else { "ban" });
                            let who = b.user_name.clone().unwrap_or_else(|| "that address".to_string());
                            self.act(&ctx, format!("lifted the {kind} on {who}"), move |c| c.lift_block(id));
                        }
                        let left = b.until_ms.map_or("for good".to_string(), |until| format!("{} left", time_left(until.saturating_sub(now))));
                        kit::say(ui, &left, 12.5, BOLD, t.text);
                    } else {
                        let said = if b.lifted_ms.is_some() { format!("lifted by {}", b.lifted_by.as_deref().unwrap_or("someone")) } else { "ran out".to_string() };
                        kit::say(ui, &said, 12.0, REGULAR, t.muted);
                    }
                });
            });
            let why = if b.reason.is_empty() { "no reason given" } else { &b.reason };
            note(ui, &format!("by {} on {} \u{b7} {why}", b.by, date(b.created_ms, Date::Long)), t);
        });
    }

    /// `InvitesCard`: the codes that let people sign up, and making one.
    fn invites(&mut self, ui: &mut Ui, l: &Loaded, now: u64, t: &Tokens) {
        let ctx = ui.ctx().clone();
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                kit::say(ui, "invite codes", 14.0, BOLD, t.text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| kit::say(ui, &format!("{} usable", l.invites.iter().filter(|i| i.usable).count()), 13.0, REGULAR, t.muted));
            });
            let expires = self.invite.1.trim();
            let bad_date = !expires.is_empty() && day_end_ms(expires).is_none_or(|ms| ms < now);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                kit::labelled_field(ui, "uses", Field::new(&mut self.invite.0).hint("unlimited").width(100.0).id(Id::unique("accounts-invite-uses")));
                kit::labelled_field(ui, "expires", Field::new(&mut self.invite.1).hint("never").width(130.0).id(Id::unique("accounts-invite-expires")));
                let room = (ui.available_width() - 130.0).max(120.0);
                kit::labelled_field(ui, "note", Field::new(&mut self.invite.2).hint("who it is for").width(room).id(Id::unique("accounts-invite-note")));
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    if ui.add(Button::new("make code").primary().enabled(!bad_date && !self.busy)).clicked() {
                        let uses = self.invite.0.trim();
                        let body = NewInvite { max_uses: (!uses.is_empty()).then(|| uses.parse::<u32>().unwrap_or(1).max(1)), expires_ms: day_end_ms(self.invite.1.trim()), note: std::mem::take(&mut self.invite.2) };
                        self.act(&ctx, "invite code made".to_string(), move |c| c.create_invite(&body));
                    }
                });
            });
            note(ui, if bad_date { "Expires is a day still to come, written like 2027-01-31 (it ends with that day, UTC)." } else { "Leave uses empty for unlimited and expires empty for never." }, t);
            for i in &l.invites {
                row_box(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let ink = if i.usable { t.text } else { t.muted };
                        let g = text::mono(ui.ctx(), &i.code, 13.0, BOLD, ink, 0.0, 0.0);
                        let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                        ui.painter().galley(rect.min, g, ink);
                        if ui.add(Button::new("copy").small().link()).clicked() {
                            ui.ctx().copy_text(i.code.clone());
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if ui.add(Button::new("revoke").small().enabled(!self.busy)).clicked() {
                                let code = i.code.clone();
                                self.act(&ctx, format!("revoked {code}"), move |c| c.revoke_invite(&code));
                            }
                            if !i.usable {
                                chip(ui, if i.max_uses.is_some_and(|max| i.uses >= max) { "used up" } else { "expired" }, Chip::Muted, false, t);
                            }
                            // what is left is the words'
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                let mut said = format!("{}/{} used \u{b7} {} \u{b7} by {}", i.uses, i.max_uses.map_or("\u{221e}".to_string(), |m| m.to_string()), i.expires_ms.map_or("never expires".to_string(), |ms| format!("expires {}", date(ms, Date::Long))), i.created_by);
                                if !i.note.is_empty() {
                                    said.push_str(&format!(" \u{b7} {}", i.note));
                                }
                                if !i.used_by.is_empty() {
                                    said.push_str(&format!(" \u{b7} used by {}", i.used_by.join(", ")));
                                }
                                let g = text::line(ui.ctx(), &said, 12.0, REGULAR, t.muted, 1.3);
                                let (rect, response) = ui.allocate_exact_size(vec2(g.size().x.min(ui.available_width()), g.size().y), Sense::hover());
                                let cut = g.size().x > rect.width() + 0.5;
                                ui.painter().with_clip_rect(rect).galley(rect.min, g, t.muted);
                                if cut {
                                    kit::tooltip(ui, &response, &said);
                                }
                            });
                        });
                    });
                });
            }
        });
    }

    /// `BlockDialog`: kick or ban an account, or (with no account) block
    /// addresses.
    fn block_dialog(&mut self, ctx: &Context, role: Option<Role>, t: &Tokens) {
        let Some(mut form) = self.blocking.take() else { return };
        let can_addresses = at(role, Role::Admin);
        let word = ["kick", "ban"][form.kind];
        let title = form.user.as_ref().map_or("Block an address".to_string(), |u| format!("{} {}", if form.kind == 0 { "Kick" } else { "Ban" }, u.1));
        let custom = form.custom.trim().parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0);
        let use_custom = !form.custom.trim().is_empty();
        let addresses: Vec<String> = form.extra.split(|c: char| c.is_whitespace() || c == ',').filter(|a| !a.is_empty()).map(str::to_string).collect();
        let nothing = form.user.is_none() && addresses.is_empty();
        let bad = use_custom && custom.is_none();
        let ((go, cancel), dismissed) = kit::dialog(ctx, Id::unique("accounts-block"), 540.0, &title, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::segmented(ui, "accounts-block-kind", &mut form.kind, &["kick", "ban"]);
            note(
                ui,
                &format!(
                    "{} until the time is up or you lift it. They are told they were {}, why, and how long is left.",
                    if form.user.is_some() { "Signs them out everywhere now and keeps them out" } else { "Keeps anyone at these addresses out" },
                    if form.kind == 0 { "kicked" } else { "banned" }
                ),
                t,
            );
            kit::labelled(ui, "how long", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for (i, (label, _)) in DURATIONS.iter().enumerate() {
                        if chip(ui, label, if !use_custom && form.duration == i { Chip::Active } else { Chip::Plain }, true, t).clicked() {
                            form.duration = i;
                            form.custom.clear();
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    Field::new(&mut form.custom).hint("other").width(90.0).id(Id::unique("accounts-block-custom")).show(ui);
                    let names: Vec<&str> = UNITS.iter().map(|u| u.0).collect();
                    kit::select(ui, "accounts-block-unit", &mut form.unit, &names, 120.0);
                });
            });
            kit::labelled(ui, "reason (they see this)", |ui| kit::text_area(ui, &mut form.reason, "what they did", None, 2));
            if can_addresses {
                kit::labelled(ui, "addresses", |ui| {
                    if form.user.is_some() {
                        kit::checkbox(ui, &mut form.with_addresses, "also block the addresses they connected from lately");
                        match &form.seen {
                            Some(seen) if seen.is_empty() => note(ui, "(none noted yet)", t),
                            Some(seen) => note(ui, &format!("({})", seen.join(", ")), t),
                            None => {}
                        }
                    }
                    let hint = if form.user.is_some() { "more addresses or ranges, e.g. 203.0.113.0/24" } else { "an address or a range, e.g. 203.0.113.7 or 203.0.113.0/24" };
                    let width = ui.available_width();
                    Field::new(&mut form.extra).hint(hint).width(width).id(Id::unique("accounts-block-extra")).show(ui);
                    note(ui, "An address block stops everyone at that address, signed in or not. Your own address and this computer's are never blocked. Behind a reverse proxy, list it under trusted proxies first, or every visitor shares its address.", t);
                });
            }
            ui.horizontal(|ui| (ui.add(Button::new(word).danger().enabled(!nothing && !bad && !self.busy)).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
        });
        if go {
            form.reason.truncate(form.reason.char_indices().nth(500).map_or(form.reason.len(), |c| c.0));
            let body = NewBlock {
                kind: if form.kind == 0 { BlockKind::Kick } else { BlockKind::Ban },
                user: form.user.as_ref().map(|u| u.0),
                addresses,
                with_addresses: form.with_addresses,
                minutes: match custom {
                    Some(n) if use_custom => Some(((n * UNITS[form.unit].1).round() as u32).max(1)),
                    _ => DURATIONS[form.duration].1,
                },
                reason: form.reason.trim().to_string(),
            };
            let who = form.user.as_ref().map_or("that address".to_string(), |u| u.1.clone());
            self.act(ctx, format!("{} {who}", if form.kind == 0 { "kicked" } else { "banned" }), move |c| c.create_block(&body));
        } else if !(cancel || dismissed) {
            self.blocking = Some(form);
        }
    }
}

/// An account's status as serde writes it: `active`, `pending`, `disabled`.
fn status_of(u: &UserInfo) -> String {
    serde_json::to_value(u.status).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

fn is_active(u: &UserInfo) -> bool {
    status_of(u) == "active"
}

/// `.key-row`: one account's, block's or code's box.
fn row_box(ui: &mut Ui, t: &Tokens, contents: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE.fill(t.card_soft).stroke(Stroke::new(1.0, t.line)).corner_radius(corner(10.0)).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.0;
        contents(ui);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_are_given_only_downwards() {
        assert_eq!(assignable(Some(Role::Owner), Role::Admin), vec![Role::Unverified, Role::User, Role::Moderator, Role::Admin]);
        assert!(assignable(Some(Role::Owner), Role::Owner).is_empty());
        assert_eq!(assignable(Some(Role::Admin), Role::User), vec![Role::Unverified, Role::User, Role::Moderator]);
        assert!(assignable(Some(Role::Admin), Role::Admin).is_empty());
        assert!(assignable(Some(Role::Moderator), Role::User).is_empty() && assignable(None, Role::User).is_empty());
        assert!(at(Some(Role::Admin), Role::Moderator) && !at(Some(Role::User), Role::Moderator) && !at(None, Role::Guest));
    }

    #[test]
    fn times_and_days_read_as_the_web_apps() {
        assert_eq!(time_left(2 * 86_400_000 + 3 * 3_600_000 + 5000), "2 days 3 hours");
        assert_eq!(time_left(86_400_000), "1 day");
        assert_eq!(time_left(4 * 60_000 + 10_000), "4 minutes 10 seconds");
        assert_eq!(time_left(1000), "1 second");
        // 2026-12-08T00:00:00Z is 1_796_688_000_000
        assert_eq!(day_end_ms("2026-12-08"), Some(1_796_688_000_000 + DAY_MS - 1));
        assert_eq!(day_end_ms("1970-01-01"), Some(DAY_MS - 1));
        assert_eq!(day_end_ms(" 2024-02-29 ").map(|ms| date(ms, Date::Long)), Some("Feb 29, 2024".to_string()));
        assert!(day_end_ms("tomorrow").is_none() && day_end_ms("2026-13-01").is_none() && day_end_ms("2026-12").is_none());
    }

    #[test]
    fn a_sign_in_is_named_by_its_source() {
        assert_eq!(source_label(&serde_json::json!("local")), "password");
        assert_eq!(source_label(&serde_json::json!({ "oidc": { "issuer": "x", "subject": "y" } })), "OpenID Connect");
        assert_eq!(source_label(&serde_json::json!({ "proxy": { "name": "x" } })), "proxy");
        assert_eq!(source_label(&serde_json::json!({ "sync": { "source": "forum", "name": "x" } })), "sync: forum");
    }
}
