//! Friends, and someone else's game library, in the booru view.
//!
//! * [`FriendsCard`]: one's friends on this booru, the requests waiting
//!   either way, and finding someone by name to ask.
//! * [`SharedGames`]: the owner's Nexus as they share it (`/api/games`):
//!   a grid of covers and each game's page, with the marks the owner
//!   lets this account see. "Add to my library" keeps a game's page (what
//!   describes it, where it is got, its pictures) in one's own Hyrust,
//!   one of the saved connections with a management address. Nothing of
//!   the owner's copy comes: the game itself is downloaded from its site.
//! * [`PeoplePicker`] and [`audience_ui`]: who sees a part of one's own
//!   library, for Nexus's settings in the management view.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Context, Id, Rect, Sense, TextureHandle, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{Audience, FriendsInfo, GameSearch, GameSort, GamesAccess, Person, SharedGame, SharedGameList};
use hyrust_client::Client;
use hyrust_client::booru::Booru;
use hyrust_core::Role;

use crate::keys::{note, wrapped};
use crate::kit::text::{BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::Tokens;
use crate::kit::{self, Button, Chip, Field};

const CARD_W: f32 = 176.0;
const CAPTION_H: f32 = 50.0;
const GAP: f32 = 18.0;
const GRID_PAD: f32 = 14.0;
const LOADING_AT_ONCE: usize = 6;
/// How often what is shared with this account is asked again.
const ACCESS_EVERY: Duration = Duration::from_secs(60);
const SORTS: [(&str, GameSort, bool); 3] = [("title", GameSort::Title, false), ("recently added", GameSort::Added, true), ("recently changed", GameSort::Updated, true)];
const PROGRESS: [(&str, &str); 5] = [("not-started", "not started"), ("in-progress", "playing"), ("finished", "finished"), ("on-hold", "on hold"), ("dropped", "dropped")];

/// The same page, however it is spelled.
fn page_key(url: &str) -> String {
    url.trim().trim_end_matches('/').to_lowercase()
}

/// One of the saved connections with a management address: a library to
/// keep games in.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub name: String,
    pub address: String,
    pub credential: String,
}

impl Target {
    fn client(&self) -> Result<Client, String> {
        Client::new(&self.address, (!self.credential.is_empty()).then_some(self.credential.as_str())).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------- people

/// Asks a server for the people whose names have some text in them.
type Finder = Arc<dyn Fn(&str) -> Result<Vec<Person>, String> + Send + Sync>;

/// Finds people by name: a field, and the names that match under it.
pub struct PeoplePicker {
    find: Finder,
    typed: String,
    asked: String,
    typed_at: Option<Instant>,
    found: Vec<Person>,
    tx: mpsc::Sender<(String, Result<Vec<Person>, String>)>,
    rx: mpsc::Receiver<(String, Result<Vec<Person>, String>)>,
    error: Option<String>,
}

impl PeoplePicker {
    pub fn new(find: impl Fn(&str) -> Result<Vec<Person>, String> + Send + Sync + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        Self { find: Arc::new(find), typed: String::new(), asked: String::new(), typed_at: None, found: Vec::new(), tx, rx, error: None }
    }

    /// The field and the names found; gives the one pressed.
    pub fn ui(&mut self, ui: &mut Ui, t: &Tokens, id: &str, hint: &str, width: f32) -> Option<Person> {
        let ctx = ui.ctx().clone();
        while let Ok((asked, got)) = self.rx.try_recv() {
            if asked == self.typed.trim() {
                match got {
                    Ok(found) => (self.found, self.error) = (found, None),
                    Err(e) => self.error = Some(e),
                }
            }
        }
        if Field::new(&mut self.typed).hint(hint).width(width).id(Id::unique(("people", id))).show(ui).changed() {
            self.typed_at = Some(Instant::now());
        }
        if let Some(at) = self.typed_at {
            if at.elapsed() >= Duration::from_millis(250) {
                self.typed_at = None;
                let like = self.typed.trim().to_string();
                if like.is_empty() {
                    self.found.clear();
                } else if like != self.asked {
                    self.asked = like.clone();
                    let (find, tx) = (Arc::clone(&self.find), self.tx.clone());
                    let wake = ctx.clone();
                    std::thread::spawn(move || {
                        let _ = tx.send((like.clone(), find(&like)));
                        wake.request_repaint();
                    });
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(e) = &self.error {
            wrapped(ui, e, 12.0, t.danger);
        }
        let mut chosen = None;
        if !self.typed.trim().is_empty() && !self.found.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for p in &self.found {
                    if kit::chip(ui, &p.name, Chip::Plain, true).clicked() {
                        chosen = Some(p.clone());
                    }
                }
            });
        }
        if chosen.is_some() {
            (self.typed, self.asked) = (String::new(), String::new());
            self.found.clear();
        }
        chosen
    }
}

/// The roles a part of the library can be opened to, from one up.
const ROLES: [(&str, Option<Role>); 5] = [("No role", None), ("Everyone (including guests)", Some(Role::Guest)), ("Users+", Some(Role::User)), ("Moderators+", Some(Role::Moderator)), ("Admins+", Some(Role::Admin))];

/// Audience controls for a shared section: minimum role, friends, friends of friends, and excluded users.
pub fn audience_ui(ui: &mut Ui, t: &Tokens, id: &str, a: &mut Audience, picker: &mut PeoplePicker) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        let names: Vec<&str> = ROLES.iter().map(|r| r.0).collect();
        let mut at = ROLES.iter().position(|r| r.1 == a.role).unwrap_or(0);
        if kit::select(ui, &format!("share-role-{id}"), &mut at, &names, 200.0) {
            a.role = ROLES[at].1;
        }
        kit::checkbox(ui, &mut a.friends, "Friends");
        kit::checkbox(ui, &mut a.friends_of_friends, "Friends of friends");
    });
    if !a.except.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            kit::say(ui, "Excluded", 12.5, SEMIBOLD, t.muted);
            let mut gone = None;
            for (i, p) in a.except.iter().enumerate() {
                if kit::chip(ui, &format!("{} \u{d7}", p.name), Chip::Warn, true).on_hover_text("Remove exclusion").clicked() {
                    gone = Some(i);
                }
            }
            if let Some(i) = gone {
                a.except.remove(i);
            }
        });
    }
    if let Some(p) = picker.ui(ui, t, id, "Exclude user by name", 240.0)
        && !a.except.iter().any(|e| e.user_id == p.user_id)
    {
        a.except.push(p);
    }
}

// ---------------------------------------------------------------- friends

enum FriendMsg {
    Info(Result<FriendsInfo, String>),
    Done(Result<String, String>),
}

/// Friends on this booru.
pub struct FriendsCard {
    booru: Booru,
    tx: mpsc::Sender<FriendMsg>,
    rx: mpsc::Receiver<FriendMsg>,
    info: Option<Result<FriendsInfo, String>>,
    asked: Option<Instant>,
    busy: bool,
    said: Option<(String, bool)>,
    picker: PeoplePicker,
}

impl FriendsCard {
    pub fn new(booru: Booru) -> Self {
        let (tx, rx) = mpsc::channel();
        let finder = booru.clone();
        Self { picker: PeoplePicker::new(move |like| finder.people(like).map_err(|e| e.to_string())), booru, tx, rx, info: None, asked: None, busy: false, said: None }
    }

    fn run(&mut self, ctx: &Context, work: impl FnOnce(&Booru) -> FriendMsg + Send + 'static) {
        let (booru, tx, wake) = (self.booru.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&booru));
            wake.request_repaint();
        });
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                FriendMsg::Info(i) => self.info = Some(i),
                FriendMsg::Done(r) => {
                    self.busy = false;
                    self.said = Some(match r {
                        Ok(s) => (s, false),
                        Err(e) => (e, true),
                    });
                    self.read(ctx);
                }
            }
        }
        // read now and then, so a request someone sent shows
        if self.asked.is_none_or(|at| at.elapsed() >= Duration::from_secs(30)) {
            self.read(ctx);
        }
    }

    fn read(&mut self, ctx: &Context) {
        self.asked = Some(Instant::now());
        self.run(ctx, |b| FriendMsg::Info(b.friends().map_err(|e| e.to_string())));
    }

    fn ask(&mut self, ctx: &Context, user: u32, name: String) {
        self.busy = true;
        self.run(ctx, move |b| FriendMsg::Done(b.befriend(user).map(|now| if now { format!("you and {name} are friends") } else { format!("asked {name}") }).map_err(|e| e.to_string())));
    }

    fn drop_them(&mut self, ctx: &Context, user: u32, said: String) {
        self.busy = true;
        self.run(ctx, move |b| FriendMsg::Done(b.unfriend(user).map(|_| said).map_err(|e| e.to_string())));
    }

    /// The settings page's card.
    pub fn ui(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let mut act: Option<(u32, String, bool)> = None;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "friends", 14.0, BOLD, t.text);
            note(ui, "Friends are two people who both said yes. Someone sharing their game library can let their friends, and their friends' friends, see it.", t);
            let width = ui.available_width().min(420.0);
            if let Some(p) = self.picker.ui(ui, t, "friends", "find someone by name", width) {
                act = Some((p.user_id, p.name, true));
            }
            match &self.info {
                None => note(ui, "reading your friends\u{2026}", t),
                Some(Err(e)) => wrapped(ui, e, 12.5, t.danger),
                Some(Ok(info)) => {
                    if !info.incoming.is_empty() {
                        kit::say(ui, "asking you", 13.0, BOLD, t.text);
                        for r in &info.incoming {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                kit::say(ui, &r.name, 13.0, SEMIBOLD, t.text);
                                if ui.add(Button::new("accept").small().primary().enabled(!self.busy)).clicked() {
                                    act = Some((r.user_id, r.name.clone(), true));
                                }
                                if ui.add(Button::new("decline").small().enabled(!self.busy)).clicked() {
                                    act = Some((r.user_id, format!("declined {}", r.name), false));
                                }
                            });
                        }
                    }
                    if !info.outgoing.is_empty() {
                        kit::say(ui, "you asked", 13.0, BOLD, t.text);
                        for r in &info.outgoing {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                kit::say(ui, &r.name, 13.0, SEMIBOLD, t.text_soft);
                                if ui.add(Button::new("withdraw").small().enabled(!self.busy)).clicked() {
                                    act = Some((r.user_id, format!("withdrew the request to {}", r.name), false));
                                }
                            });
                        }
                    }
                    kit::say(ui, &format!("your friends ({})", info.friends.len()), 13.0, BOLD, t.text);
                    if info.friends.is_empty() {
                        note(ui, "none yet", t);
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        for f in &info.friends {
                            if kit::chip(ui, &format!("{} \u{d7}", f.name), Chip::Plain, true).on_hover_text("unfriend").clicked() {
                                act = Some((f.user_id, format!("you and {} are no longer friends", f.name), false));
                            }
                        }
                    });
                }
            }
            if let Some((said, bad)) = &self.said {
                wrapped(ui, said, 12.5, if *bad { t.danger } else { t.muted });
            }
        });
        match act {
            Some((user, name, true)) => self.ask(&ctx, user, name),
            Some((user, said, false)) => self.drop_them(&ctx, user, said),
            None => {}
        }
    }

    /// Someone's page: ask them, accept them, or say you are friends.
    pub fn person_button(&mut self, ui: &mut Ui, user: u32, name: &str) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let Some(Ok(info)) = &self.info else { return };
        let friends = info.friends.iter().any(|f| f.user_id == user);
        let asked_me = info.incoming.iter().any(|r| r.user_id == user);
        let asked = info.outgoing.iter().any(|r| r.user_id == user);
        let label = match (friends, asked_me, asked) {
            (true, _, _) => "friends \u{2713}",
            (_, true, _) => "accept friend request",
            (_, _, true) => "friend request sent",
            _ => "add friend",
        };
        let b = ui.add(Button::new(label).small().primary().enabled(!self.busy && !friends && !asked));
        if b.clicked() {
            self.ask(&ctx, user, name.to_string());
        }
    }
}

// ---------------------------------------------------------------- games

enum Picture {
    Loading,
    Ready(TextureHandle),
    Missing,
}

enum Msg {
    Access(Result<GamesAccess, String>),
    Listed(GameSearch, Result<SharedGameList, String>),
    Opened(u64, Box<Result<SharedGame, String>>),
    Picture(String, Option<egui::ColorImage>),
    /// The pages the chosen library has (for which library).
    Have(String, Result<Vec<String>, String>),
    /// (how many done, how many in all) while games are being added.
    Progress(usize, usize),
    /// Added: what to say, or what went wrong.
    Took(Result<String, String>),
}

/// The owner's game library, as shared with this account.
pub struct SharedGames {
    booru: Booru,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    access: Option<GamesAccess>,
    access_at: Option<Instant>,
    text: String,
    sort: usize,
    typed_at: Option<Instant>,
    asked: Option<GameSearch>,
    list: Option<Result<SharedGameList, String>>,
    open: Option<(u64, Option<Result<SharedGame, String>>)>,
    pictures: HashMap<String, Picture>,
    loading: HashSet<String>,
    targets: Vec<Target>,
    target: usize,
    /// The pages the chosen library has, and which library that was.
    have: HashSet<String>,
    have_for: Option<String>,
    taking: Option<(usize, usize)>,
    said: Option<(String, bool)>,
    viewing: Option<usize>,
}

impl SharedGames {
    pub fn new(booru: Booru) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            booru,
            tx,
            rx,
            access: None,
            access_at: None,
            text: String::new(),
            sort: 0,
            typed_at: None,
            asked: None,
            list: None,
            open: None,
            pictures: HashMap::new(),
            loading: HashSet::new(),
            targets: Vec::new(),
            target: 0,
            have: HashSet::new(),
            have_for: None,
            taking: None,
            said: None,
            viewing: None,
        }
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Booru, &mpsc::Sender<Msg>) -> Msg + Send + 'static) {
        let (booru, tx, wake) = (self.booru.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let m = work(&booru, &tx);
            let _ = tx.send(m);
            wake.request_repaint();
        });
    }

    /// The libraries games can be added to: the saved connections with a
    /// management address.
    pub fn set_targets(&mut self, targets: Vec<Target>) {
        if targets != self.targets {
            let was = self.targets.get(self.target).map(|t| t.address.clone());
            self.targets = targets;
            self.target = was.and_then(|a| self.targets.iter().position(|t| t.address == a)).unwrap_or(0);
            self.have_for = None;
        }
    }

    /// Whether the library is shared with this account (as last asked);
    /// asks again now and then.
    pub fn shared(&mut self, ctx: &Context) -> bool {
        self.poll(ctx);
        if self.access_at.is_none_or(|at| at.elapsed() >= ACCESS_EVERY) {
            self.access_at = Some(Instant::now());
            self.run(ctx, |b, _| Msg::Access(b.games_access().map_err(|e| e.to_string())));
        }
        self.access.as_ref().is_some_and(|a| a.library)
    }

    pub fn title(&self) -> (String, Option<String>) {
        if let Some((_, Some(Ok(g)))) = &self.open {
            return (g.title.clone(), None);
        }
        let whose = self.access.as_ref().map_or(String::new(), |a| a.owner.clone());
        let title = if whose.is_empty() { "games".to_string() } else { format!("{whose}'s games") };
        (title, self.list.as_ref().and_then(|l| l.as_ref().ok()).map(|l| crate::search::commas(l.total as u64)))
    }

    fn wanted(&self) -> GameSearch {
        let (_, sort, descending) = SORTS[self.sort];
        GameSearch { text: self.text.trim().to_string(), sort, descending, limit: Some(2000), ..GameSearch::default() }
    }

    pub fn search(&mut self, ctx: &Context) {
        let wanted = self.wanted();
        self.asked = Some(wanted.clone());
        self.open = None;
        self.run(ctx, move |b, _| Msg::Listed(wanted.clone(), b.shared_games(&wanted).map_err(|e| e.to_string())));
    }

    pub fn open(&mut self, ctx: &Context, id: u64) {
        if self.open.as_ref().is_some_and(|(at, _)| *at == id) {
            return;
        }
        self.open = Some((id, None));
        self.viewing = None;
        self.run(ctx, move |b, _| Msg::Opened(id, Box::new(b.shared_game(id).map_err(|e| e.to_string()))));
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Access(a) => {
                    if let Ok(a) = a {
                        self.access = Some(a);
                    }
                }
                Msg::Listed(asked, got) => {
                    if self.asked.as_ref() == Some(&asked) {
                        self.list = Some(got);
                        self.have_for = None;
                    }
                }
                Msg::Opened(id, got) => {
                    if let Some((at, slot)) = &mut self.open
                        && *at == id
                    {
                        *slot = Some(*got);
                    }
                }
                Msg::Picture(name, image) => {
                    self.loading.remove(&name);
                    let p = match image {
                        Some(image) => Picture::Ready(ctx.load_texture(format!("shared-game-{name}"), image, egui::TextureOptions::LINEAR)),
                        None => Picture::Missing,
                    };
                    self.pictures.insert(name, p);
                }
                Msg::Have(key, got) => {
                    if self.targets.get(self.target).is_some_and(|t| t.address == key) {
                        self.have = got.unwrap_or_default().iter().map(|u| page_key(u)).collect();
                        self.have_for = Some(key);
                    }
                }
                Msg::Progress(done, all) => self.taking = Some((done, all)),
                Msg::Took(r) => {
                    self.taking = None;
                    self.said = Some(match r {
                        Ok(s) => (s, false),
                        Err(e) => (e, true),
                    });
                    self.have_for = None;
                }
            }
        }
    }

    fn picture(&mut self, ctx: &Context, name: &str) -> Option<(egui::TextureId, egui::Vec2)> {
        // a picture the owner's server has not fetched yet stays a web
        // address: this app does not go to the site for it
        if name.is_empty() || name.contains("://") {
            return None;
        }
        match self.pictures.get(name) {
            Some(Picture::Ready(t)) => Some((t.id(), t.resolution_vec2())),
            Some(_) => None,
            None if self.loading.len() < LOADING_AT_ONCE => {
                self.pictures.insert(name.to_string(), Picture::Loading);
                self.loading.insert(name.to_string());
                let name = name.to_string();
                self.run(ctx, move |b, _| Msg::Picture(name.clone(), b.shared_game_image(&name).ok().and_then(|bytes| crate::search::decode(&bytes))));
                None
            }
            None => {
                ctx.request_repaint_after(Duration::from_millis(100));
                None
            }
        }
    }

    /// Ask the chosen library which of the listed games it has.
    fn read_have(&mut self, ctx: &Context) {
        let Some(target) = self.targets.get(self.target).cloned() else { return };
        if self.have_for.as_deref() == Some(target.address.as_str()) {
            return;
        }
        let Some(Ok(list)) = &self.list else { return };
        let urls: Vec<String> = list.games.iter().flat_map(|g| g.sources.iter().cloned()).collect();
        self.have_for = Some(target.address.clone());
        self.run(ctx, move |_, _| Msg::Have(target.address.clone(), target.client().and_then(|c| c.games_having(&urls).map_err(|e| e.to_string()))));
    }

    fn has(&self, sources: &[String]) -> bool {
        sources.iter().any(|s| self.have.contains(&page_key(s)))
    }

    /// Add these games to the chosen library, one after another.
    fn take(&mut self, ctx: &Context, ids: Vec<u64>) {
        let Some(target) = self.targets.get(self.target).cloned() else { return };
        self.taking = Some((0, ids.len()));
        self.said = None;
        self.run(ctx, move |b, tx| {
            let c = match target.client() {
                Ok(c) => c,
                Err(e) => return Msg::Took(Err(format!("{}: {e}", target.name))),
            };
            let (mut new, mut had, mut failed) = (0, 0, Vec::new());
            for (i, id) in ids.iter().enumerate() {
                let _ = tx.send(Msg::Progress(i, ids.len()));
                match take_one(b, &c, *id) {
                    Ok(true) => new += 1,
                    Ok(false) => had += 1,
                    Err(e) => failed.push(e),
                }
            }
            let place = &target.name;
            match (ids.len(), failed.first()) {
                (1, Some(e)) => Msg::Took(Err(e.clone())),
                (1, None) if new == 1 => Msg::Took(Ok(format!("added to {place}: download it from its page there"))),
                (1, None) => Msg::Took(Ok(format!("{place} had it already: it gained what it lacked"))),
                (_, first) => {
                    let mut said = format!("{new} added to {place}, {had} there already");
                    if let Some(e) = first {
                        said.push_str(&format!("; {} could not be added ({e})", failed.len()));
                    }
                    Msg::Took(if failed.is_empty() { Ok(said) } else { Err(said) })
                }
            }
        });
    }

    /// The page: the grid, or a game.
    pub fn ui(&mut self, ui: &mut Ui, inner: Rect, space: Rect, t: &Tokens) -> Option<crate::site::Page> {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        if let Some(at) = self.typed_at {
            if at.elapsed() > Duration::from_millis(300) {
                self.typed_at = None;
                if self.asked.as_ref() != Some(&self.wanted()) {
                    self.search(&ctx);
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(120));
            }
        }
        if self.taking.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.read_have(&ctx);
        let mut go = None;
        if self.open.is_some() {
            ui.scope_builder(UiBuilder::new().max_rect(space), |ui| {
                if self.game_page(ui, t) {
                    go = Some(crate::site::Page::Games);
                }
            });
            self.gallery_viewer(&ctx, t);
        } else {
            ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
                if let Some(id) = self.grid_page(ui, t) {
                    go = Some(crate::site::Page::Game(id));
                }
            });
        }
        go
    }

    fn target_row(&mut self, ui: &mut Ui, t: &Tokens) {
        if self.targets.is_empty() {
            note(ui, "To keep games in your own library, save a connection to your own Hyrust server (its management address) on the connect page.", t);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            kit::say(ui, "add to", 12.5, SEMIBOLD, t.muted);
            let names: Vec<&str> = self.targets.iter().map(|t| t.name.as_str()).collect();
            if kit::select(ui, "shared-games-target", &mut self.target, &names, 200.0) {
                self.have_for = None;
            }
        });
    }

    fn said_ui(&self, ui: &mut Ui, t: &Tokens) {
        if let Some((done, all)) = self.taking {
            kit::say(ui, &format!("adding\u{2026} {done} of {all}"), 12.5, SEMIBOLD, t.accent);
        } else if let Some((said, bad)) = &self.said {
            wrapped(ui, said, 12.5, if *bad { t.danger } else { t.muted });
        }
    }

    fn grid_page(&mut self, ui: &mut Ui, t: &Tokens) -> Option<u64> {
        let ctx = ui.ctx().clone();
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            if Field::new(&mut self.text).hint("title or developer").width(240.0).show(ui).changed() {
                self.typed_at = Some(Instant::now());
            }
            let names: Vec<&str> = SORTS.iter().map(|s| s.0).collect();
            if kit::select(ui, "shared-games-sort", &mut self.sort, &names, 170.0) {
                self.search(&ctx);
            }
        });
        self.target_row(ui, t);
        let shown: Vec<u64> = self.list.as_ref().and_then(|l| l.as_ref().ok()).map(|l| l.games.iter().map(|g| g.id).collect()).unwrap_or_default();
        if !self.targets.is_empty() && !shown.is_empty() && self.taking.is_none() {
            let label = format!("add all {} shown", crate::search::commas(shown.len() as u64));
            if ui.add(Button::new(&label)).on_hover_text("each game's page goes to your library; ones it has already only gain what they lack").clicked() {
                self.take(&ctx, shown);
            }
        }
        self.said_ui(ui, t);
        ui.add_space(10.0);
        let list = match &self.list {
            None => {
                if self.asked.is_none() {
                    self.search(&ctx);
                }
                kit::empty(ui, "reading the games\u{2026}");
                return None;
            }
            Some(Err(e)) => {
                wrapped(ui, e, 12.5, t.danger);
                return None;
            }
            Some(Ok(list)) => list.clone(),
        };
        if list.games.is_empty() {
            kit::empty(ui, if self.text.trim().is_empty() { "no games here" } else { "no game matches that" });
            return None;
        }
        let mut chosen = None;
        kit::scroll::page(ui, "shared-games-grid", |ui| {
            let full_w = ui.available_width();
            let width = (full_w - 2.0 * GRID_PAD).max(CARD_W);
            let columns = ((width + GAP) / (CARD_W + GAP)).floor().max(1.0) as usize;
            let card_w = ((width - GAP * (columns as f32 - 1.0)) / columns as f32).min(CARD_W * 1.4);
            let cover_h = card_w * 4.0 / 3.0;
            let row_h = cover_h + CAPTION_H + GAP;
            let rows = list.games.len().div_ceil(columns);
            let (area, _) = ui.allocate_exact_size(vec2(full_w, rows as f32 * row_h + GRID_PAD * 2.0), Sense::hover());
            let seen = ui.clip_rect();
            let dark = t.mode == kit::Mode::Dark;
            for (i, g) in list.games.iter().enumerate() {
                let at = pos2(area.left() + GRID_PAD + (i % columns) as f32 * (card_w + GAP), area.top() + GRID_PAD + (i / columns) as f32 * row_h);
                let rect = egui::Rect::from_min_size(at, vec2(card_w, cover_h + CAPTION_H));
                if !seen.intersects(rect.expand(cover_h)) {
                    continue;
                }
                let cover = egui::Rect::from_min_size(rect.min, vec2(card_w, cover_h));
                let picture = self.picture(&ctx, &g.cover);
                let is_fav = g.favourite == Some(true);
                let hover_id = Id::unique(("shared-game-warm", g.id));
                let prev_warm = ctx.data(|d| d.get_temp::<f32>(hover_id)).unwrap_or(0.0);
                if is_fav {
                    let glow_p = ui.painter_at(cover.expand(30.0));
                    kit::paint::shimmer_glow(&glow_p, cover, 14.0, 18.0 + 6.0 * prev_warm, 0.76 + 0.22 * prev_warm, g.id as f32, dark);
                }
                let mut resp = ui
                    .scope_builder(UiBuilder::new().max_rect(cover), |ui| kit::thumb_cell(ui, cover.size(), kit::Cell { picture, inbox: false, selected: false, banner: None, duration: None, crop: true, note: None }))
                    .inner;
                let painter = ui.painter_at(rect.expand(6.0));
                if picture.is_none() {
                    crate::nexus::paint_placeholder_cover(&painter, &ctx, t, cover.shrink(2.0), &g.title, &g.developer);
                }
                let mut pills: Vec<(String, Color32, Color32)> = Vec::new();
                if g.bad == Some(true) {
                    pills.push(("marked bad".into(), t.danger, Color32::WHITE));
                }
                if self.has(&g.sources) {
                    pills.push(("in your library".into(), t.accent, t.primary_fg));
                }
                let mut y = cover.top() + 10.0;
                for (word, fill, ink) in pills {
                    let galley = kit::text::line(&ctx, &word, 10.5, BOLD, ink, 1.2);
                    let pill = egui::Rect::from_min_size(pos2(cover.left() + 10.0, y), galley.size() + vec2(14.0, 6.0));
                    let pr = pill.height() / 2.0;
                    painter.rect_filled(pill.translate(vec2(0.0, 1.5)), pr, Color32::from_black_alpha(80));
                    painter.rect_filled(pill, pr, fill);
                    painter.galley(pill.min + vec2(7.0, 3.0), galley, ink);
                    y = pill.bottom() + 6.0;
                }
                let inner = cover.shrink(2.0);
                if let Some(r) = g.rating.filter(|r| *r > 0.0) {
                    let scrim = egui::Rect::from_min_max(pos2(inner.left(), inner.bottom() - 48.0), inner.max);
                    let bot = Color32::from_black_alpha(150);
                    kit::paint::gradient_corners(&painter, scrim, [0.0, 0.0, 12.0, 12.0], |p| {
                        let f = ((p.y - scrim.top()) / scrim.height().max(1.0)).clamp(0.0, 1.0);
                        kit::paint::lerp(Color32::TRANSPARENT, bot, f * f * (3.0 - 2.0 * f))
                    });
                    crate::nexus::paint_rating_pill(&painter, &ctx, pos2(inner.right() - 8.0, inner.bottom() - 8.0), r);
                }
                if is_fav {
                    kit::paint::shimmer_border(&painter, cover.shrink(1.0), 13.5, 1.5, 0.70 + 0.25 * prev_warm, g.id as f32, dark);
                    let c = cover.right_top() + vec2(-18.0, 18.0);
                    crate::nexus::paint_fav_badge(&painter, &ctx, c, true, 1.0, 0.0, g.id as f32, dark);
                }
                let marks = marks_line(None, g.progress.as_deref());
                let under = cover.left_bottom() + vec2(2.0, 8.0);
                crate::nexus::paint_truncated(&painter, &g.title, 13.5, SEMIBOLD, t.text, under, rect.width() - 4.0);
                let line2 = [g.developer.as_str(), g.version.as_str(), marks.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" \u{b7} ");
                if !line2.is_empty() {
                    crate::nexus::paint_truncated(&painter, &line2, 12.0, REGULAR, t.muted, under + vec2(0.0, 20.0), rect.width() - 4.0);
                }
                let caption = egui::Rect::from_min_max(cover.left_bottom(), rect.right_bottom());
                resp |= ui.interact(caption, Id::unique(("shared-game-caption", g.id)), Sense::click());
                let warm = ctx.animate_bool_with_time(hover_id.with("a"), resp.hovered(), 0.18);
                ctx.data_mut(|d| d.insert_temp(hover_id, warm));
                if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    chosen = Some(g.id);
                }
            }
            ui.add_space(40.0);
        });
        chosen
    }

    /// Gives whether to go back to the grid.
    fn game_page(&mut self, ui: &mut Ui, t: &Tokens) -> bool {
        let ctx = ui.ctx().clone();
        let Some((id, got)) = &self.open else { return true };
        let id = *id;
        let g = match got {
            None => {
                kit::empty(ui, "reading the game\u{2026}");
                return false;
            }
            Some(Err(e)) => {
                let e = e.clone();
                ui.add_space(20.0);
                wrapped(ui, &e, 13.0, t.danger);
                return ui.add(Button::new("back to the games").icon(&kit::icon::BACK)).clicked();
            }
            Some(Ok(g)) => g.clone(),
        };
        let mut back = false;
        let mut take = false;
        let edge = crate::nexus::EDGE;
        kit::scroll::page(ui, ("shared-game", id), |ui| {
            let full = ui.available_width();
            let wide = full >= 1000.0;
            let hero_h = (full * 0.30).clamp(200.0, 400.0).round();
            let (hero, _) = ui.allocate_exact_size(vec2(full, hero_h), Sense::hover());
            let cover_w = if wide { 190.0 } else { 132.0 };
            let cover_h = (cover_w * 4.0 / 3.0_f32).round();
            let cover = egui::Rect::from_min_size(pos2(hero.left() + edge, hero.bottom() - (cover_h * 0.62).round()), vec2(cover_w, cover_h));
            let below = (cover.bottom() - hero.bottom()).max(crate::nexus::PLAY_H + 10.0) + 22.0;
            ui.allocate_exact_size(vec2(full, below), Sense::hover());
            // the banner, fading into the page
            let painter = ui.painter_at(hero.union(cover).expand(24.0));
            let banner = std::iter::once(g.banner.as_str()).chain(g.screenshots.iter().map(String::as_str)).chain(std::iter::once(g.cover.as_str())).find(|n| !n.is_empty() && !n.contains("://")).map(str::to_string);
            match banner.and_then(|n| self.picture(&ctx, &n)) {
                Some(p) => crate::nexus::fill_cropped(&painter, hero, p, 0.3),
                None => kit::paint::gradient(&painter, hero, 0.0, 135.0, t.grad.0.gamma_multiply(0.55), t.card),
            }
            crate::nexus::fade(&painter, egui::Rect::from_min_size(hero.min, vec2(hero.width(), 90.0)), Color32::from_black_alpha(110), Color32::TRANSPARENT);
            crate::nexus::fade(&painter, egui::Rect::from_min_max(pos2(hero.left(), hero.top() + hero.height() * 0.35), hero.max), Color32::TRANSPARENT, t.canvas);
            let dark = t.mode == kit::Mode::Dark;
            if g.favourite == Some(true) {
                kit::paint::shimmer_glow(&painter, cover, 14.0, 20.0, 0.92, g.id as f32, dark);
            } else {
                kit::paint::shadow(&painter, cover, 14.0, t.shadow_pop);
            }
            let picture = self.picture(&ctx, &g.cover);
            kit::thumb_cell(&mut ui.new_child(UiBuilder::new().max_rect(cover)), cover.size(), kit::Cell { picture, inbox: false, selected: false, banner: None, duration: None, crop: true, note: None });
            if picture.is_none() {
                crate::nexus::paint_placeholder_cover(&painter, &ctx, t, cover.shrink(2.0), &g.title, &g.developers.join(", "));
            }
            if g.favourite == Some(true) {
                kit::paint::shimmer_border(&painter, cover.shrink(1.0), 13.5, 2.0, 0.95, g.id as f32, dark);
            }
            let left = cover.right() + 22.0;
            let room = (hero.right() - edge - left).max(100.0);
            let title = kit::text::wrapped(&ctx, &g.title, 30.0, BOLD, t.text, 1.15, room);
            let by = [g.developers.join(", "), g.engine.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{b7} ");
            let by = kit::text::line(&ctx, &by, 13.5, SEMIBOLD, t.text_soft, 1.3);
            let top = hero.bottom() - 14.0 - by.size().y - 4.0 - title.size().y;
            painter.galley(pos2(left, top + 1.5), kit::text::wrapped(&ctx, &g.title, 30.0, BOLD, Color32::from_black_alpha(140), 1.15, room), Color32::BLACK);
            painter.galley(pos2(left, top), title.clone(), t.text);
            painter.galley(pos2(left, top + title.size().y + 4.0), by, t.text_soft);
            // back, over the banner
            let bar = egui::Rect::from_min_size(hero.min + vec2(edge, 14.0), vec2(full - 2.0 * edge, 36.0));
            let mut bar_ui = ui.new_child(UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(egui::Align::Center)));
            if bar_ui.add(Button::new("games").icon(&kit::icon::BACK)).clicked() {
                back = true;
            }
            // add it, beside the cover
            let row = egui::Rect::from_min_max(pos2(cover.right() + 22.0, hero.bottom() + 6.0), pos2(hero.right() - edge, hero.bottom() + 6.0 + crate::nexus::PLAY_H));
            let mut row_ui = ui.new_child(UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)));
            {
                let ui = &mut row_ui;
                ui.spacing_mut().item_spacing.x = 26.0;
                let sources: Vec<String> = g.sources.iter().map(|s| s.url.clone()).collect();
                let have = self.has(&sources);
                let (label, enabled) = match (self.taking, self.targets.is_empty(), have) {
                    (Some(_), _, _) => ("ADDING\u{2026}", false),
                    (_, true, _) => ("NO LIBRARY TO ADD TO", false),
                    (_, _, true) => ("IN YOUR LIBRARY", true),
                    _ => ("ADD TO MY LIBRARY", true),
                };
                let pressed = crate::nexus::big_button(ui, t, label, &kit::icon::DOWNLOAD, enabled, None, !enabled);
                let pressed = pressed.on_hover_text(if have { "your library has it: press to bring over what it lacks" } else { "keep its page, links and pictures in your library; download the game itself from there" });
                if pressed.clicked() {
                    take = true;
                }
                if let Some(v) = (!g.version.is_empty()).then_some(g.version.as_str()) {
                    crate::nexus::stat(ui, t, "NEWEST", v);
                }
                if let Some(r) = g.rating.filter(|r| *r > 0.0) {
                    crate::nexus::stat(ui, t, "THEIR RATING", &format!("{r:.1} / 5"));
                }
                if let Some(p) = g.progress.as_deref().filter(|p| !p.is_empty()) {
                    crate::nexus::stat(ui, t, "THEY", PROGRESS.iter().find(|x| x.0 == p).map_or(p, |x| x.1));
                }
                if g.favourite == Some(true) {
                    crate::nexus::stat(ui, t, "THEIR", "favourite");
                }
            }
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(edge as i8, 0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 14.0;
                self.target_row(ui, t);
                self.said_ui(ui, t);
                if g.bad == Some(true) {
                    kit::card(ui, 16.0, |ui| {
                        kit::say(ui, "marked bad", 14.0, BOLD, t.danger);
                        note(ui, "Whoever shares this library marked this game as bad: maybe not one to download.", t);
                    });
                }
                let width = ui.available_width();
                let side_w = if wide { 380.0_f32.min(width * 0.36) } else { width };
                let mut main = |ui: &mut Ui| {
                    if !g.description.trim().is_empty() {
                        kit::card(ui, 16.0, |ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;
                            kit::say(ui, "Description", 14.0, BOLD, t.text);
                            wrapped(ui, &g.description, 13.0, t.text_soft);
                        });
                    }
                    self.gallery(ui, &ctx, t, &g);
                    if !g.releases.is_empty() {
                        kit::card(ui, 16.0, |ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;
                            kit::say(ui, "Releases", 14.0, BOLD, t.text);
                            for r in g.releases.iter().take(12) {
                                kit::say(ui, &r.version, 13.0, SEMIBOLD, t.text_soft);
                                if !r.notes.trim().is_empty() {
                                    note(ui, &r.notes.chars().take(600).collect::<String>(), t);
                                }
                            }
                        });
                    }
                };
                let side = |ui: &mut Ui| {
                    ui.set_max_width(side_w);
                    kit::card(ui, 16.0, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        kit::say(ui, "Sources", 14.0, BOLD, t.text);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                            for s in &g.sources {
                                let label = if s.id.is_empty() { s.site.clone() } else { format!("{} \u{b7} {}", s.site, s.id) };
                                if crate::nexus::paint_site_chip(ui, t, &s.site, &label).on_hover_text(&s.url).clicked() {
                                    ctx.open_url(egui::OpenUrl::new_tab(&s.url));
                                }
                            }
                        });
                        if !g.links.is_empty() {
                            kit::caption(ui, "Download URLs");
                            for l in &g.links {
                                if ui.add(Button::new(l).small().link()).clicked() {
                                    ctx.open_url(egui::OpenUrl::new_tab(l));
                                }
                            }
                        }
                    });
                    if !g.tags.is_empty() {
                        kit::card(ui, 16.0, |ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;
                            kit::say(ui, "Tags", 14.0, BOLD, t.text);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                                for tag in &g.tags {
                                    kit::tag_chip(ui, tag);
                                }
                            });
                        });
                    }
                };
                if wide {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 20.0;
                        ui.allocate_ui_with_layout(vec2(width - side_w - 20.0, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 14.0;
                            main(ui);
                        });
                        ui.allocate_ui_with_layout(vec2(side_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 14.0;
                            side(ui);
                        });
                    });
                } else {
                    main(ui);
                    side(ui);
                }
                ui.add_space(48.0);
            });
        });
        if take && self.taking.is_none() {
            self.take(&ctx, vec![id]);
        }
        if back {
            self.open = None;
        }
        back
    }

    fn gallery(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, g: &SharedGame) {
        let shots: Vec<String> = g.screenshots.iter().filter(|s| !s.contains("://")).cloned().collect();
        if shots.is_empty() {
            return;
        }
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            kit::say(ui, "Gallery", 14.0, BOLD, t.text);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                for (i, name) in shots.iter().enumerate() {
                    let size = vec2(200.0, 112.0);
                    let picture = self.picture(ctx, name);
                    let r = kit::thumb_cell(ui, size, kit::Cell { picture, inbox: false, selected: false, banner: None, duration: None, crop: true, note: None });
                    if r.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if r.clicked() {
                        self.viewing = Some(i);
                    }
                }
            });
        });
    }

    fn gallery_viewer(&mut self, ctx: &Context, t: &Tokens) {
        let Some(at) = self.viewing else { return };
        let Some((_, Some(Ok(g)))) = &self.open else { return };
        let shots: Vec<String> = g.screenshots.iter().filter(|s| !s.contains("://")).cloned().collect();
        let Some(name) = shots.get(at).cloned() else {
            self.viewing = None;
            return;
        };
        let title = g.title.clone();
        let picture = self.picture(ctx, &name);
        self.viewing = crate::nexus::paint_gallery_lightbox(ctx, t, Id::unique("shared-game-viewer"), &title, picture, at, shots.len());
    }
}

/// The owner's marks, as words for the caption.
fn marks_line(rating: Option<f32>, progress: Option<&str>) -> String {
    let mut out = Vec::new();
    if let Some(r) = rating.filter(|r| *r > 0.0) {
        out.push(format!("\u{2605} {r:.1}"));
    }
    if let Some(p) = progress.filter(|p| !p.is_empty() && *p != "not-started") {
        out.push(PROGRESS.iter().find(|x| x.0 == p).map_or(p, |x| x.1).to_string());
    }
    out.join(" \u{b7} ")
}

/// Bring one game over: its page, then the pictures the owner's server
/// keeps (for a game new here, or one lacking them). Gives whether it is new.
fn take_one(booru: &Booru, to: &Client, id: u64) -> Result<bool, String> {
    let g = booru.shared_game(id).map_err(|e| e.to_string())?;
    let taken = to.take_game(&g).map_err(|e| format!("{}: {e}", g.title))?;
    let kept = |name: &str| !name.is_empty() && !name.contains("://");
    let mine = &taken.game;
    if kept(&g.cover) && (mine.cover.is_empty() || mine.cover.contains("://"))
        && let Ok(bytes) = booru.shared_game_image(&g.cover)
    {
        let _ = to.set_game_cover(mine.id, bytes);
    }
    if kept(&g.banner) && (mine.banner.is_empty() || mine.banner.contains("://"))
        && let Ok(bytes) = booru.shared_game_image(&g.banner)
    {
        let _ = to.set_game_banner(mine.id, bytes);
    }
    if mine.screenshots.iter().all(|s| s.contains("://")) {
        for name in g.screenshots.iter().filter(|s| kept(s)).take(60) {
            if let Ok(bytes) = booru.shared_game_image(name) {
                let _ = to.add_game_screenshot(mine.id, bytes);
            }
        }
    }
    Ok(taken.new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_match_however_they_are_spelled_and_marks_read() {
        assert_eq!(page_key(" HTTPS://f95zone.to/threads/x.1/ "), page_key("https://f95zone.to/threads/x.1"));
        assert_eq!(marks_line(Some(4.0), Some("finished")), "\u{2605} 4.0 \u{b7} finished");
        assert_eq!(marks_line(None, Some("not-started")), "");
    }
}
