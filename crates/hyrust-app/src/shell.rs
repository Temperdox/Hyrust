//! The app itself: one window showing either the management view or the
//! booru, each behind its own connection page, and a server hosted from
//! here for whoever wants their own.
//!
//! Everything that talks to a server runs on another thread and answers
//! with a [`Msg`]; the interface never waits.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Context, Id, Layout, Rect, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{Change, ChangedField, InboxScope, JobInfo, LibraryStats, PageBody, PageInfo, PageQuery, SearchRequest};
use hyrust_client::booru::Booru;
use hyrust_client::{Client, ClientError, Me, ServerEvent};

use crate::config::{self, Config, Connection, View};
use crate::daemon::Daemon;
use crate::kit::connect;
use crate::kit::page::State;
use crate::kit::text::{BODY, BOLD, REGULAR, SEMIBOLD, SMALL};
use crate::kit::tokens::Tokens;
use crate::kit::{self, Button, Field, icon, text, tokens};
use crate::control::ControlPage;
use crate::dialogs::Account;
use crate::downloader::DownloaderPage;
use crate::downloads;
use crate::live::Live;
use crate::pulse::{self, Pulse};
use crate::stream::Scope;
use crate::duplicates::DuplicatesPage;
use crate::files_settings::FilesSettings;
use crate::search::{SearchPage, Shown, commas, shown_of};
use crate::quality::{self, QualityBar};
use crate::subs::SubscriptionsPage;

/// The height a connection page is centred as: the switch and the
/// tallest card (the management view's, signing in with an account).
const DOOR_H: f32 = 500.0;

/// The lit squares behind the booru's connection page: a pastel blue.
const BOORU_SQUARES: egui::Color32 = egui::Color32::from_rgb(0x78, 0xa6, 0xf5);

/// What a background thread answers with.
enum Msg {
    Hyrust(Result<Box<HyrustSession>, String>),
    /// The Hyrust view's account picture, for the server it was asked of.
    Picture(String, Option<egui::ColorImage>),
    Booru(Result<Box<BooruIn>, String>),
    /// A connected server's other address tried (`switch`): the view, the
    /// address if it answered, and the one it was tried instead of.
    Switch(View, Option<String>, String),
    Hosted(Result<Daemon, String>),
    /// The library's counts, asked for again after files were changed.
    Stats(Option<LibraryStats>),
    /// The server's jobs, for the downloads pill.
    Jobs(Vec<JobInfo>),
    /// For the subscriptions button's menu: how many subscriptions run,
    /// and how many "pause all" paused.
    SubsCounts(usize, usize),
    /// "pause all" or "resume as it was" is done: what to say.
    SubsSaid(String),
    /// The server's pages, asked for again after another client changed one.
    Pages(Vec<PageInfo>),
    /// Signing out asked something of the server (end a session, revoke
    /// a key) and it did not happen: why, for that view's connection page.
    NotEnded(View, String),
    /// A forgotten password was set anew: the new recovery code, or why not.
    Recovered(View, Result<String, String>),
    /// "archive all" or "empty the trash" is done: what to say, or why not.
    Swept(Result<String, String>),
    Stopped,
}

/// What the management view's connection shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Face {
    Files,
    /// Nexus, the game library.
    Nexus,
    /// Vellum, the stories.
    Vellum,
    /// Control, the server's own pages.
    Control,
}

/// What a press asks for; done after the frame is drawn.
enum Action {
    Switch(View),
    /// What the management view's connection shows: the file pages,
    /// Nexus or Vellum.
    Face(Face),
    /// Change the view's connection to another saved one (the top bar's
    /// connections box), by its place among the saved.
    Connection(usize),
    /// Set a new password with a recovery code, from that view's page.
    Recover(View),
    ConnectHyrust,
    /// Connect a saved connection with the credentials typed under its row.
    FixSaved,
    ConnectBooru { guest: bool },
    /// Make an account on the booru, then sign in with it.
    SignUpBooru,
    Saved(usize),
    Forget(usize),
    Host,
    StopHost,
    /// Stop the hosted server and start it again with the settings now.
    RestartHost,
    /// Open or close the Server page.
    ServerPage(bool),
    /// The Experiments page, open or closed.
    ExperimentsPage(bool),
    /// Leave a view: only back to its connections (`false`), or signing
    /// out as well (`true`).
    Leave(View, bool),
    /// Connect a saved connection, by its place, in that view (a server
    /// that came back online).
    Reconnect(usize, View),
    /// Ask a server that stopped answering again now.
    AskAgain(View, String),
    /// Sign out of a view, the warning having been answered. `revoke`:
    /// have the server revoke the access key as well.
    SignOut { view: View, revoke: bool },
}

/// A forgotten password, on a connection page: the recovery code and the
/// new password (the name and the server are the page's own fields).
#[derive(Default)]
struct Recover {
    code: String,
    password: String,
    busy: bool,
    error: Option<String>,
    /// Done: the recovery code that replaces the one used, shown once.
    new_code: Option<String>,
}

/// What was pressed in the recovery form.
enum RecoverPress {
    Nothing,
    Go,
    Back,
}

/// The management view's connection form.
struct HyrustDoor {
    recover: Option<Recover>,
    /// The form to connect to another server is showing, in place of the
    /// list of saved connections.
    adding: bool,
    /// 0: an account, 1: an access key.
    mode: usize,
    server: String,
    name: String,
    password: String,
    key: String,
    busy: bool,
    error: Option<String>,
    /// The saved connection being connected to, by its place.
    trying: Option<usize>,
    /// A saved connection the server would not let in without a key: its
    /// row takes one (or an account) again.
    fix: Option<Fix>,
}

/// The credentials asked for again under a saved connection's row.
#[derive(Default)]
struct Fix {
    at: usize,
    /// 0: an access key, 1: an account.
    mode: usize,
    key: String,
    name: String,
    password: String,
    error: Option<String>,
}

/// What a press in a saved row's credential form asks for.
enum FixPress {
    Nothing,
    Connect,
    Cancel,
}

struct HyrustSession {
    client: Client,
    /// The pages the server keeps, as they were when connecting; the tabs
    /// are made from them when the view is first drawn.
    listed: Option<Vec<PageInfo>>,
    /// The open pages, in tab order, and which one shows.
    tabs: Vec<Tab>,
    active: usize,
    connection: Connection,
    version: String,
    who: String,
    role: String,
    /// Signed in to an account (a session on the server), not by a key.
    session: bool,
    /// The account's picture, as the booru keeps it: asked once.
    picture: Option<egui::TextureHandle>,
    picture_asked: bool,
    stats: Option<LibraryStats>,
    /// The rail button whose menu was last opened (the inbox's or the
    /// trash's), and the one whose question is being asked.
    rail_menu: Option<Shown>,
    rail_ask: Option<Shown>,
    /// "archive all" or "empty the trash" is running.
    sweeping: bool,
    /// The account dialog, while it is open.
    account: Option<Account>,
    /// The server's events, read since the view was first drawn.
    live: Option<Live>,
    /// How long the server takes to answer and when it was running,
    /// asked for since the view was first drawn.
    pulse: Option<Pulse>,
    /// The server's jobs, for the downloads pill: asked for again when
    /// an event says one changed, and now and then in case one was missed.
    jobs: Arc<Vec<JobInfo>>,
    jobs_asked: Option<Instant>,
    /// What events said has changed and has not been asked for yet, each
    /// with when it was first said: a burst of events is one asking.
    stale_jobs: Option<Instant>,
    stale_stats: Option<Instant>,
    stale_pages: Option<Instant>,
    /// Nexus's games changed on the server since its page last looked.
    games_changed: bool,
    /// Vellum's stories changed on the server since its page last looked.
    stories_changed: bool,
    /// Hyrust's own settings page, made when first opened and kept, so
    /// tag rules half written are there when it is opened again.
    settings: Option<FilesSettings>,
    /// Since when the server has not been heard from (`LOST_AFTER`).
    down_since: Option<Instant>,
    /// The address the client uses when it is not the connection's own:
    /// its home network one, the usual one having not answered.
    via: String,
    /// When the other address was last tried (`switch`).
    tried_other: Option<Instant>,
    /// Its home network address is being tried now.
    trying_home: bool,
    /// Down past its first hour: its own asking (the pulse, the events)
    /// stops, and `recon` asks it in its windows instead.
    resting: bool,
    /// The downloads panel is open.
    downloads_open: bool,
    /// The subscriptions button's menu was asked for at this place; with
    /// how many subscriptions run and how many "pause all" paused once
    /// the server has said.
    subs_menu: Option<(egui::Pos2, Option<(usize, usize)>)>,
    /// What was last done from the rail, said in the status bar for a while.
    note: Option<(String, Instant)>,
    /// The bell's notices and the toasts; and whether the inbox reminder
    /// was weighed this visit.
    notices: Option<crate::notices::Notices>,
    reminded: bool,
    /// Whether the tabs are kept in the library, for the footer's pill.
    sync: Sync,
}

/// A server that came back while its view was elsewhere.
struct BackNote {
    text: String,
    /// The saved connection, and its view, to connect to.
    connect: Option<(usize, View)>,
    at: Instant,
}

/// The footer's "pages synced" pill (`SyncState`).
#[derive(Clone, Copy, PartialEq)]
enum Sync {
    Synced,
    ReadOnly,
    Local,
}

impl Sync {
    fn pill(self) -> (&'static str, State, &'static str) {
        match self {
            Sync::Synced => ("pages synced", State::Good, "pages and arrangements are stored in the library"),
            Sync::ReadOnly => ("pages not synced", State::Dead, "this key cannot manage pages; changes stay in this app"),
            Sync::Local => ("pages not synced", State::Dead, "pages are kept in this app only"),
        }
    }
}

/// One of the management view's pages: a search the server keeps, so
/// the web app and this one show the same tabs (`/pages`).
struct Tab {
    /// What the server knows it by.
    id: String,
    /// "search", "downloader", "subscriptions", "duplicates", "quality" or
    /// "settings": the kinds of page this app has.
    kind: &'static str,
    name: String,
    /// The search it opens with; the page's own once it is open.
    query: PageQuery,
    /// Made when the tab is first shown: a search page's, or a
    /// downloader page's.
    page: Option<SearchPage>,
    downloader: Option<DownloaderPage>,
    subs: Option<SubscriptionsPage>,
    duplicates: Option<DuplicatesPage>,
    /// The scan's bar over a low quality page's files.
    quality: Option<QualityBar>,
    /// The search as the server last had it, and when the page's was
    /// first seen to differ: the server is told a moment after a change.
    saved: PageQuery,
    changed: Option<Instant>,
}

pub(crate) fn client_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        format!("hyrust-app-{}-{now:x}", std::process::id())
    })
}

impl Tab {
    fn new(name: &str, query: PageQuery) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        // as the web app names its own: the time, then a count
        Self { id: format!("{now:x}-a{}", NEXT.fetch_add(1, Ordering::Relaxed)), kind: "search", name: name.to_string(), query: query.clone(), page: None, downloader: None, subs: None, quality: None, duplicates: None, saved: query, changed: None }
    }

    /// A new page of a kind that has no search: the downloader, the
    /// subscriptions.
    fn of_kind(kind: &'static str) -> Self {
        match kind {
            // `newQualityPage`: every file the scan found wanting
            "quality" => Self { kind, ..Self::new("low quality", PageQuery { scope: Some(InboxScope::All), terms: vec![quality::TERM.to_string()], ..PageQuery::default() }) },
            _ => Self { kind, ..Self::new(kind, PageQuery::default()) },
        }
    }

    /// What the rail would call this page, if it is one of its four.
    fn shown(&self) -> Option<Shown> {
        match &self.page {
            _ if self.kind != "search" => None,
            Some(page) => page.shown(),
            None => shown_of(&self.query, &self.name),
        }
    }

    fn body(&self, position: usize, query: PageQuery) -> PageBody {
        PageBody { position: position as u32, kind: self.kind.to_string(), name: self.name.clone(), query }
    }
}

/// What was pressed in the frame's bars.
#[derive(Default)]
struct Pressed {
    /// A rail button, with where the pointer was if it was a right-click.
    rail: Option<(usize, Option<egui::Pos2>)>,
    tab: Option<TabPress>,
    /// The user card, with where its menu opens; and its cog.
    account: Option<egui::Pos2>,
    cog: bool,
    /// What was pressed in the downloads pill and its panel.
    downloads: Vec<downloads::Press>,
    /// Where the bell is, and whether it was pressed.
    bell: Option<(Rect, bool)>,
}

/// What the status bar's downloads pill shows.
struct DownloadsBar {
    /// The last picture in, to fill the pill.
    picture: Option<(egui::TextureId, egui::Vec2, f32)>,
    cards: Vec<downloads::Card>,
    acknowledged: downloads::Acknowledged,
    open: bool,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The page that shows what a job brought in.
fn job_query(job: u64) -> PageQuery {
    PageQuery { terms: vec![format!("system:job={job}")], ..Shown::Files.query() }
}

/// Another client changed the server's pages: take its new ones, and
/// its names and searches for the ones here. A page here that the list
/// lacks is left (it may be one just made, not yet stored); pages
/// deleted elsewhere are taken away when their event comes.
fn merge_pages(s: &mut HyrustSession, mut pages: Vec<PageInfo>) {
    pages.sort_by_key(|p| p.position);
    for p in pages {
        let kind = match p.kind.as_str() {
            "search" => "search",
            "downloader" => "downloader",
            "subscriptions" => "subscriptions",
            "duplicates" => "duplicates",
            "quality" => "quality",
            "settings" => "settings",
            _ => continue,
        };
        match s.tabs.iter_mut().find(|t| t.id == p.id) {
            Some(tab) => {
                tab.name = p.name;
                // a search changed elsewhere, and not being changed here: show the new one
                if kind == "search" && p.query != tab.saved && tab.changed.is_none() {
                    (tab.query, tab.saved, tab.page) = (p.query.clone(), p.query, None);
                }
            }
            None => s.tabs.push(Tab { id: p.id, kind, name: p.name, query: p.query.clone(), page: None, downloader: None, subs: None, quality: None, duplicates: None, saved: p.query, changed: None }),
        }
    }
}

/// True once `since` was set at least `wait` ago, clearing it; until
/// then the frame is asked for again in time.
fn due(since: &mut Option<Instant>, wait: Duration, ctx: &Context) -> bool {
    match *since {
        Some(at) if at.elapsed() >= wait => {
            *since = None;
            true
        }
        Some(at) => {
            ctx.request_repaint_after(wait.saturating_sub(at.elapsed()));
            false
        }
        None => false,
    }
}

enum TabPress {
    Open(usize),
    Close(usize),
    New,
    /// From a tab's menu: close every tab before it, after it, or but it.
    CloseLeft(usize),
    CloseRight(usize),
    CloseOthers(usize),
    /// A second tab like this one, beside it.
    Duplicate(usize),
    /// A tag of a page's tag list, searched in a page of its own beside it.
    Tag(usize, String),
}

/// The booru's connection form.
struct BooruDoor {
    recover: Option<Recover>,
    adding: bool,
    /// The sign-up tab (the web login page's `#f-up`): the password again,
    /// and an invite code.
    signing_up: bool,
    again: String,
    invite: String,
    server: String,
    name: String,
    password: String,
    busy: bool,
    error: Option<String>,
}

/// A booru connection as the connecting thread hands it over.
struct BooruIn {
    booru: Booru,
    connection: Connection,
    me: Me,
    via: String,
}

struct BooruSession {
    /// The booru's pages.
    site: crate::site::Site,
    booru: Booru,
    connection: Connection,
    me: Me,
    /// How long the booru takes to answer, asked since the view was first drawn.
    pulse: Option<Pulse>,
    /// The booru's tabs, kept in this app: each a page and its search. The
    /// one shown is the site's own state; the others wait as they were.
    tabs: Vec<BooruTab>,
    active: usize,
    /// Since when the booru has not answered (`LOST_AFTER`).
    down_since: Option<Instant>,
    /// As [`HyrustSession::via`].
    via: String,
    tried_other: Option<Instant>,
    trying_home: bool,
    resting: bool,
}

#[derive(Clone)]
struct BooruTab {
    page: crate::site::Page,
    query: String,
    /// Its title when it was last shown.
    title: String,
}

/// A booru page's icon, in its tab.
fn booru_icon(page: crate::site::Page) -> &'static icon::Icon {
    use crate::site::Page;
    match page {
        Page::Home => &icon::HOME,
        Page::Favourites => &icon::HEART,
        Page::Collections | Page::Collection(_) => &icon::ARCHIVE_BOX,
        Page::Slideshow => &icon::SLIDESHOW,
        Page::Settings => &icon::COG,
        Page::User(_) => &icon::USERS,
        Page::Games | Page::Game(_) => &icon::GAMEPAD,
        _ => &icon::GRID,
    }
}

/// The server hosted from this app.
struct Hosting {
    library: String,
    daemon: Option<Daemon>,
    starting: bool,
    stopping: bool,
    error: Option<String>,
    /// In the tray while the server runs: the window's way back.
    tray: Option<crate::tray::Tray>,
    /// The window was closed to the tray: nothing is drawn till it opens.
    hidden: bool,
    /// Started in the tray: the window is still to be hidden.
    tuck: bool,
    /// The app quits once the server has stopped.
    quitting: bool,
    /// When the running server started, and the settings it started with.
    since: Option<Instant>,
    applied: Option<config::Host>,
    /// The first press of "Host a server": asking whether it should start
    /// by itself from now on, before it starts.
    ask: Option<HostAsk>,
}

/// The answers in the one-time "start it by itself?" dialog, as ticked.
struct HostAsk {
    on_start: bool,
    login: crate::startup::Startup,
}

pub struct Shell {
    /// The Server page is open (in place of the view's page, or of the
    /// connect page).
    server_open: bool,
    /// The Experiments page shows in the view's page's place (the beaker).
    experiments_open: bool,
    experiments: crate::experiments::ExperimentsPage,
    /// Whether the Server and Experiments pages were open in each view
    /// (Hyrust, Booru) when it was left.
    open_in: [(bool, bool); 2],
    server: crate::server::ServerPage,
    data: PathBuf,
    config: Config,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    /// Goes up whenever the booru connection changes, so answers to an
    /// older one are dropped.
    serial: Arc<AtomicU64>,
    hyrust: HyrustDoor,
    hyrust_in: Option<HyrustSession>,
    /// Signing out of this view is being asked about. It always is: it
    /// takes the connection off the saved list, and it must not happen
    /// by a slip (the owner, 2026-12-08).
    ask_out: Option<View>,
    /// The settings have changed since they were last written, and when
    /// that was: they are written a moment after a change, not on every
    /// one, and as the window closes.
    unsaved: bool,
    written: Instant,
    booru: BooruDoor,
    booru_in: Option<BooruSession>,
    host: Hosting,
    /// The colours of the management view and of the booru.
    /// The management view's, the booru's and Nexus's colours.
    looks: (Tokens, Tokens, Tokens, Tokens),
    control_look: Tokens,
    /// The pictures behind the management view, for the server named.
    backdrop: Option<(String, crate::backdrop::Show)>,
    /// The picture in the downloads pill.
    pill_picture: downloads::Picture,
    /// The library's gate (the welcome, a change of library under way,
    /// files gone missing), for the server named.
    setup: Option<(String, crate::library::Library)>,
    /// Nexus, the game library, on the server named.
    nexus: Option<(String, crate::nexus::NexusPage)>,
    /// Vellum, the stories, on the server named.
    vellum: Option<(String, crate::vellum::VellumPage)>,
    /// Control, the server's own pages, on the server named.
    control: Option<(String, ControlPage)>,
    /// The page of Control something asked for, until it is drawn.
    control_wanted: Option<usize>,
    /// What was pressed in a notice in another view, for Hyrust to open.
    notice_wanted: Option<crate::notices::Press>,
    /// A story (true) or game the booru asked to open, waiting for Vellum
    /// or Nexus to be there.
    item_wanted: Option<(bool, u64)>,
    /// Whether the saved connections answer, for the connection pages.
    reach: crate::reach::Reach,
    /// Servers that stopped answering, asked until they come back.
    recon: crate::recon::Recon,
    /// "… is back online", with the saved connection to connect to.
    back_notes: Vec<BackNote>,
    /// Where the open view's page was drawn last frame, for the overlay.
    page_area: Rect,
    /// Where the connection card was drawn (for comparing it with the web
    /// page's).
    pub card: Option<Rect>,
}

impl Shell {
    pub fn new(data: PathBuf, view: Option<View>, look: Tokens, ctx: &Context, in_tray: bool) -> Self {
        let mut config = Config::load(&data);
        if let Some(v) = view {
            config.view = v;
        }
        let (tx, rx) = mpsc::channel();
        let library = config.host.library.display().to_string();
        let mut shell = Self {
            data,
            config,
            tx,
            rx,
            serial: Arc::new(AtomicU64::new(0)),
            hyrust: HyrustDoor { recover: None, adding: false, mode: 1, server: String::new(), name: String::new(), password: String::new(), key: String::new(), busy: false, error: None, trying: None, fix: None },
            hyrust_in: None,
            ask_out: None,
            unsaved: false,
            written: Instant::now(),
            booru: BooruDoor { recover: None, adding: false, signing_up: false, again: String::new(), invite: String::new(), server: String::new(), name: String::new(), password: String::new(), busy: false, error: None },
            booru_in: None,
            host: Hosting { library, daemon: None, starting: false, stopping: false, error: None, tray: None, hidden: false, tuck: false, quitting: false, since: None, applied: None, ask: None },
            server_open: false,
            experiments_open: false,
            experiments: crate::experiments::ExperimentsPage::default(),
            open_in: [(false, false); 2],
            server: crate::server::ServerPage::default(),
            control_look: Tokens::control(look.mode),
            looks: (look.clone(), Tokens::booru(look.mode), Tokens::nexus(look.mode), Tokens::vellum(look.mode)),
            card: None,
            backdrop: None,
            pill_picture: downloads::Picture::default(),
            setup: None,
            nexus: None,
            vellum: None,
            control: None,
            control_wanted: None,
            notice_wanted: None,
            item_wanted: None,
            reach: crate::reach::Reach::default(),
            recon: crate::recon::Recon::default(),
            back_notes: Vec::new(),
            page_area: Rect::NOTHING,
        };
        shell.look().apply(ctx);
        for scope in Scope::ALL {
            scope.set(shell.config.stream_of(scope).clone());
        }
        crate::search::FOLDED.store(shell.config.search_folded, Ordering::Relaxed);
        ADMIN_OPEN.store(shell.config.rail_admin_open, Ordering::Relaxed);
        crate::slideshow::set(shell.config.slideshow.clone());
        crate::site::set_layout(shell.config.booru_layout.clone());
        crate::vellum::AUTHORS_HERO.store(shell.config.vellum_authors_hero, Ordering::Relaxed);
        crate::backdrop::set(shell.config.backdrop.clone());
        #[cfg(feature = "video")]
        crate::video::set_volume(shell.config.volume);
        if shell.config.host.on_start {
            // ticked by the user, so already answered: never asked at launch
            shell.config.host.start_asked = true;
            // a hosted server is connected to as it comes up
            shell.act(Action::Host, ctx);
            // started in the tray (`--tray`): the window opens from it
            (shell.host.hidden, shell.host.tuck) = (in_tray, in_tray);
        }
        shell
    }

    /// Which saved connection `view` is connected to.
    fn connected(&self, view: View) -> Option<usize> {
        let c = match view {
            View::Hyrust => &self.hyrust_in.as_ref()?.connection,
            View::Booru => &self.booru_in.as_ref()?.connection,
        };
        self.config.find(c)
    }

    /// The top bar's connections box: every saved connection, by its name
    /// and the address it has in `view`, the one in use (`current`, the
    /// view's session's, taken out of `self` while it is drawn) marked.
    fn places(&self, view: View, current: &Connection) -> Vec<(usize, String, String, bool)> {
        let here = self.config.find(current);
        self.config
            .connections
            .iter()
            .enumerate()
            .filter_map(|(at, c)| {
                let address = match view {
                    View::Hyrust => c.hyrust_address(),
                    View::Booru => c.booru_address(),
                }?;
                Some((at, c.name.clone(), address, Some(at) == here))
            })
            .collect()
    }

    /// The connections saved for `view`, the last used first: its place
    /// among all the saved ones, its name, its address, and whether it
    /// was the last used.
    fn saved(&self, view: View) -> Vec<(usize, String, String, bool)> {
        let last = match view {
            View::Hyrust => &self.config.last_hyrust,
            View::Booru => &self.config.last_booru,
        };
        let mut out: Vec<_> = self
            .config
            .connections
            .iter()
            .enumerate()
            .filter_map(|(at, c)| {
                // a server saved from the other view is offered here too,
                // at the address worked out for this one, when there is
                // something to sign in with
                let (own, address) = match view {
                    View::Hyrust => (&c.hyrust, c.hyrust_address()),
                    View::Booru => (&c.booru, c.booru_address()),
                };
                let address = address.filter(|_| !own.is_empty() || !c.credential.is_empty())?;
                let is_last = &address == last;
                Some((at, c.name.clone(), address, is_last))
            })
            .collect();
        out.sort_by_key(|c| !c.3);
        out
    }

    /// Signing out of a view, which is more than disconnecting (the owner,
    /// 2026-12-08: "Disconnecting will just send the user to the page to
    /// select or add a new connection. Sign out terminates saved session
    /// token and logs them out"). The connection is taken off the saved
    /// list with what was kept for it, and a session is ended on the
    /// server (`end`). An access key is only forgotten here: it is the
    /// server's to revoke.
    fn signed_out(&mut self, view: View, tell: bool, address: &str, ctx: &Context, end: impl FnOnce() -> Result<(), String> + Send + 'static) {
        let at = self.config.connections.iter().position(|c| match view {
            View::Hyrust => c.hyrust == address,
            View::Booru => c.booru == address,
        });
        if let Some(at) = at {
            self.config.forget(at, &self.data);
        }
        // the server is told when there is something of its own to end: a
        // session, or an access key the owner chose to revoke
        if tell {
            self.spawn(ctx, move || match end() {
                Ok(()) => Msg::Stats(None),
                Err(why) => Msg::NotEnded(view, why),
            });
        }
        self.save();
    }

    /// Asked once, the first time "Host a server" is pressed: should the
    /// server start by itself when the app opens, and should Hyrust start
    /// at sign-in? Each shows as it is now, which for someone new is off
    /// (the owner, 2026-12-13: nothing starts by itself unless the user
    /// chose it). "Start the server"
    /// keeps the answers and hosts; Cancel or Escape hosts nothing and
    /// asks again next time.
    fn ask_host(&mut self, ctx: &Context, acts: &mut Vec<Action>) {
        let Some(mut ask) = self.host.ask.take() else { return };
        let id = Id::unique("host-ask");
        let ((go, cancel), dismissed) = kit::dialog(ctx, id, 520.0, "Start the server by itself?", |ui| {
            kit::paragraph(ui, "Hyrust can start this server for you, so it is running without pressing \u{201c}Host a server\u{201d} each time. Leave both unticked to start it only when you press the button.");
            kit::checkbox(ui, &mut ask.on_start, "Start the server when the app opens");
            if crate::startup::HAS_STARTUP {
                // starting at sign-in starts the app, and it the server
                if kit::checkbox(ui, &mut ask.login.on, "Start Hyrust and the server when I sign in to Windows").changed() && ask.login.on {
                    ask.on_start = true;
                }
                if ask.login.on && crate::tray::HAS_TRAY {
                    ui.horizontal(|ui| {
                        ui.add_space(26.0);
                        kit::checkbox(ui, &mut ask.login.tray, "in the tray, with the window hidden");
                    });
                }
            }
            let t = tokens(ui.ctx());
            let g = text::wrapped(
                ui.ctx(),
                "You can change these later on the Server page (\u{201c}Server settings\u{201d} under Host your own), in \u{201c}When the app opens and closes\u{201d}.",
                SMALL,
                REGULAR,
                t.muted,
                1.45,
                ui.available_width(),
            );
            let (rect, _) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
            ui.painter().galley(rect.min, g, t.muted);
            ui.horizontal(|ui| (ui.add(Button::new("Start the server").primary()).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
        });
        let go = go || kit::dialog_enter(ctx, id);
        if go {
            // signing in starts the app; the server then needs on_start
            if ask.login.on {
                ask.on_start = true;
            }
            if ask.login != crate::startup::state() {
                let own = (self.data != config::usual_data_dir()).then_some(self.data.as_path());
                if let Err(e) = crate::startup::set(ask.login, own) {
                    self.host.error = Some(e);
                }
            }
            self.config.host.on_start = ask.on_start;
            self.config.host.start_asked = true;
            self.save();
            acts.push(Action::Host);
        } else if !(cancel || dismissed) {
            self.host.ask = Some(ask);
        }
    }

    /// The warning before signing out, which is always asked: what it
    /// will do, by how the view is connected. An account's session is
    /// ended on the server. An access key can be revoked there too, or
    /// only forgotten here: revoking is offered and not done unasked,
    /// because a key is often shared and a revoked one stops working for
    /// everything that uses it.
    fn ask_about_leaving(&mut self, ctx: &Context, acts: &mut Vec<Action>) {
        let Some(view) = self.ask_out else { return };
        // how this view is connected: with an access key, an account's session, or neither
        let (name, key, session) = match view {
            View::Hyrust => match &self.hyrust_in {
                Some(s) => (s.connection.name.clone(), !s.session && !s.connection.credential.is_empty(), s.session),
                None => (String::new(), false, false),
            },
            View::Booru => match &self.booru_in {
                Some(s) => (s.connection.name.clone(), false, s.me.kind == "session"),
                None => (String::new(), false, false),
            },
        };
        let open = match view {
            View::Hyrust => self.hyrust_in.is_some(),
            View::Booru => self.booru_in.is_some(),
        };
        if !open {
            self.ask_out = None;
            return;
        }
        let head = format!("Sign out of {name}?");
        let ((revoke, plain, cancel), dismissed) = kit::dialog(ctx, Id::unique("hyrust-sign-out"), 560.0, &head, |ui| {
            if key {
                kit::paragraph(ui, "Signing out takes this connection off the saved list and forgets its access key in this app. The server can be told to revoke the key as well: it then stops working everywhere, at once and for good, for other devices, agents and scripts that use the same key too.");
                kit::paragraph(ui, "If it is the server's only key and the server has no accounts, a new key has to be made on the server's own computer before anything can connect again.");
                kit::paragraph(ui, "To leave without any of this, use disconnect.");
                ui.horizontal_wrapped(|ui| (ui.add(Button::new("Revoke the key and sign out").danger()).clicked(), ui.add(Button::new("Sign out, keep the key valid").danger()).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
            } else {
                kit::paragraph(ui, if session { "This ends your session on the server and takes this connection off the saved list. Your password will be needed to sign in again." } else { "This takes the connection off the saved list. Its address will have to be typed again to come back." });
                kit::paragraph(ui, "To leave and come back with one press, use disconnect.");
                ui.horizontal(|ui| (false, ui.add(Button::new("Sign out").danger()).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
            }
        });
        if revoke || plain {
            acts.push(Action::SignOut { view, revoke });
        }
        if revoke || plain || cancel || dismissed {
            self.ask_out = None;
        }
    }

    /// The colours of the view that is open.
    /// What the management view's connection shows.
    fn face(&self) -> Face {
        if self.config.control {
            Face::Control
        } else if self.config.vellum {
            Face::Vellum
        } else if self.config.nexus {
            Face::Nexus
        } else {
            Face::Files
        }
    }

    fn look(&self) -> Tokens {
        match self.config.view {
            View::Hyrust if self.config.control => self.control_look.clone(),
            View::Hyrust if self.config.vellum => self.looks.3.clone(),
            View::Hyrust if self.config.nexus => self.looks.2.clone(),
            View::Hyrust => self.looks.0.clone(),
            View::Booru => self.looks.1.clone(),
        }
    }

    fn save(&mut self) {
        if let Err(e) = self.config.save(&self.data) {
            eprintln!("{e:#}");
        }
    }

    fn spawn(&self, ctx: &Context, work: impl FnOnce() -> Msg + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        self.poll(ui.ctx());
        // stream mode is the open view's own
        crate::stream::show(self.config.stream_scope());
        self.lost(ui.ctx());
        self.closing(ui.ctx());
        if self.host.hidden {
            // started in the tray: eframe shows the window after its first
            // frame whatever it was built with, so it is hidden from here
            if std::mem::take(&mut self.host.tuck) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
            // closed to the tray: the server runs on, the window draws nothing
            if let Some(s) = self.booru_in.as_mut() {
                s.site.hidden();
            }
            return;
        }
        let mut acts = Vec::new();
        // a game or story from the booru: its own app, where it opens
        if let Some((story, id)) = crate::site::take_open_item() {
            self.item_wanted = Some((story, id));
            acts.push(Action::Switch(View::Hyrust));
            acts.push(Action::Face(if story { Face::Vellum } else { Face::Nexus }));
        }
        // the booru out of sight plays nothing: whether the management view
        // shows its pages or its connect page
        if self.config.view == View::Hyrust
            && let Some(s) = self.booru_in.as_mut()
        {
            s.site.hidden();
        }
        let connected = match self.config.view {
            View::Hyrust => self.hyrust_in.is_some(),
            View::Booru => self.booru_in.is_some(),
        };
        match self.config.view {
            _ if self.server_open && !connected => self.server_door(ui, &mut acts),
            View::Hyrust if self.hyrust_in.is_some() && self.config.control => self.control_page(ui, &mut acts),
            View::Hyrust if self.hyrust_in.is_some() && self.config.vellum => self.vellum_page(ui, &mut acts),
            View::Hyrust if self.hyrust_in.is_some() && self.config.nexus => self.nexus_page(ui, &mut acts),
            View::Hyrust if self.hyrust_in.is_some() => self.hyrust_page(ui, &mut acts),
            View::Hyrust => self.hyrust_door(ui, &mut acts),
            View::Booru if self.booru_in.is_some() => self.booru_page(ui, &mut acts),
            View::Booru => self.booru_door(ui, &mut acts),
        }
        self.down_cover(ui.ctx(), connected, &mut acts);
        self.back_toasts(ui.ctx(), &mut acts);
        self.ask_about_leaving(ui.ctx(), &mut acts);
        self.ask_host(ui.ctx(), &mut acts);
        for a in acts {
            self.act(a, ui.ctx());
        }
        self.remember(ui.ctx());
    }

    /// A connected server that stops answering stays open, under an
    /// overlay saying so and why (the owner, 2026-12-15): after
    /// [`SWITCH_AFTER`] its home network address is tried (`switch`), and
    /// `recon` asks the usual one on its schedule. When it answers, the
    /// overlay goes; one that comes back after its view was left is told of.
    fn lost(&mut self, ctx: &Context) {
        self.switch(ctx);
        for (view, address, name) in self.recon.take_back() {
            self.came_back(view, &address, &name, ctx);
        }
        let recon = self.recon.clone();
        let rest = |phase: Option<crate::recon::Phase>| matches!(phase, Some(crate::recon::Phase::Waiting(_)));
        if let Some(s) = self.hyrust_in.as_mut() {
            let up = !s.resting && s.live.as_ref().is_none_or(Live::up) && s.pulse.as_ref().is_none_or(Pulse::up);
            if up {
                if s.down_since.take().is_some() {
                    recon.forget(View::Hyrust, &s.connection.hyrust);
                }
            } else {
                let since = *s.down_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= SWITCH_AFTER {
                    recon.watch(View::Hyrust, &s.connection.hyrust, &s.connection.name, &s.connection.credential, ctx);
                    if !s.resting && rest(recon.status(View::Hyrust, &s.connection.hyrust).map(|st| st.phase)) {
                        (s.resting, s.pulse, s.live) = (true, None, None);
                    }
                }
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        }
        if let Some(s) = self.booru_in.as_mut() {
            let up = !s.resting && s.pulse.as_ref().is_none_or(Pulse::up);
            if up {
                if s.down_since.take().is_some() {
                    recon.forget(View::Booru, &s.connection.booru);
                }
            } else {
                let since = *s.down_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= SWITCH_AFTER {
                    recon.watch(View::Booru, &s.connection.booru, &s.connection.name, &s.connection.credential, ctx);
                    if !s.resting && rest(recon.status(View::Booru, &s.connection.booru).map(|st| st.phase)) {
                        (s.resting, s.pulse) = (true, None);
                    }
                }
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        }
    }

    /// The open view's server not answering: a card over its page, saying
    /// why as far as this computer can tell, what is being done, and that
    /// other connections can be used meanwhile. The page under it waits.
    fn down_cover(&mut self, ctx: &Context, connected: bool, acts: &mut Vec<Action>) {
        use crate::recon::{Diagnosis, Phase};
        if !connected || self.server_open || self.page_area == Rect::NOTHING {
            return;
        }
        let view = self.config.view;
        let (name, address, down, via, home, trying_home) = match view {
            View::Hyrust => match &self.hyrust_in {
                Some(s) => (s.connection.name.clone(), s.connection.hyrust.clone(), s.down_since, s.via.clone(), s.connection.local.clone(), s.trying_home),
                None => return,
            },
            View::Booru => match &self.booru_in {
                Some(s) => (s.connection.name.clone(), s.connection.booru.clone(), s.down_since, s.via.clone(), s.connection.local_booru.clone(), s.trying_home),
                None => return,
            },
        };
        // a moment's silence is not shown: the pulse misses one now and then
        let Some(since) = down.filter(|d| d.elapsed() >= COVER_AFTER) else { return };
        let shown = if via.is_empty() { address.clone() } else { via.clone() };
        let status = self.recon.status(view, &address);
        let diagnosis = status.as_ref().map_or(Diagnosis::Checking, |st| st.diagnosis);
        let head = format!("Disconnected from {name}");
        let t = tokens(ctx);
        let (browse, again) = kit::cover(ctx, Id::unique("down-cover"), self.page_area, 520.0, &head, |ui| {
            kit::paragraph(ui, &format!("{} has not answered for {}.", config::host_of(&shown), crate::recon::wait_said(since.elapsed()).trim_start_matches("in ")));
            let why = match diagnosis {
                Diagnosis::Checking => "Finding out why…".to_string(),
                Diagnosis::NoNetwork => "This computer is not connected to any network. Check its Wi-Fi or network cable.".to_string(),
                Diagnosis::NoInternet => "This computer's internet is down: its network does not reach the internet.".to_string(),
                Diagnosis::NameUnknown => format!("The internet works, but {} cannot be found from this computer. If it is a Tailscale address, check that Tailscale is running here.", config::host_of(&address)),
                Diagnosis::HostDown => "The internet works from this computer: the server, or the network it is on, has dropped the connection.".to_string(),
            };
            kit::paragraph(ui, &why);
            if trying_home {
                kit::paragraph(ui, &format!("Trying to connect over the home network, {}…", config::host_of(&home)));
            } else if !via.is_empty() {
                kit::paragraph(ui, &format!("The home network address, {}, does not answer either.", config::host_of(&via)));
            }
            let when = match status.as_ref().map(|st| st.phase) {
                None | Some(Phase::Active) => format!("It is asked again every {} s for its first hour.", crate::recon::ACTIVE_EVERY.as_secs()),
                Some(Phase::Window) => "It is being asked again now, for this hour.".to_string(),
                Some(Phase::Waiting(d)) => format!("It is asked again three times a day for an hour; next {}.", crate::recon::wait_said(d)),
            };
            if matches!(diagnosis, Diagnosis::HostDown | Diagnosis::NameUnknown | Diagnosis::Checking) {
                kit::paragraph(ui, &format!("{when} You can browse other connections meanwhile: you will be told when {name} is back online."));
            } else {
                kit::paragraph(ui, &format!("{when} It reconnects by itself once the connection is back."));
            }
            kit::say(ui, &format!("Tries so far: {}", status.as_ref().map_or(0, |st| st.tries)), kit::text::SMALL, kit::text::REGULAR, t.text_soft);
            ui.horizontal(|ui| (ui.add(Button::new("Browse other connections")).clicked(), ui.add(Button::new("Try now")).clicked())).inner
        });
        if browse {
            acts.push(Action::Leave(view, false));
        }
        if again {
            acts.push(Action::AskAgain(view, address));
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    /// "… is back online" in the corner, with Connect, for servers that
    /// came back while their view was elsewhere. Each goes after a minute.
    fn back_toasts(&mut self, ctx: &Context, acts: &mut Vec<Action>) {
        self.back_notes.retain(|n| n.at.elapsed() < BACK_NOTE_FOR);
        if self.back_notes.is_empty() {
            return;
        }
        let t = tokens(ctx);
        let screen = ctx.content_rect();
        let mut close = None;
        for (i, note) in self.back_notes.iter().enumerate() {
            let at = egui::pos2(screen.right() - 20.0, screen.bottom() - 60.0 - i as f32 * 64.0);
            egui::Area::new(Id::unique(("back-note", i))).order(egui::Order::Foreground).pivot(egui::Align2::RIGHT_BOTTOM).fixed_pos(at).show(ctx, |ui| {
                egui::Frame::NONE.fill(t.card).stroke(egui::Stroke::new(1.0, t.accent)).corner_radius(kit::paint::corner(kit::tokens::RADIUS)).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        kit::say(ui, &note.text, kit::text::BODY, kit::text::SEMIBOLD, t.text);
                        if let Some((at, view)) = note.connect
                            && ui.add(Button::new("Connect")).clicked()
                        {
                            acts.push(Action::Reconnect(at, view));
                        }
                        if ui.add(Button::new("Dismiss")).clicked() {
                            close = Some(i);
                        }
                    });
                });
            });
        }
        if let Some(i) = close {
            self.back_notes.remove(i);
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    /// A server watched by `recon` answered: an open view of it carries on
    /// (its asking started again); otherwise the owner is told, with a
    /// button to connect.
    fn came_back(&mut self, view: View, address: &str, name: &str, ctx: &Context) {
        match view {
            View::Hyrust => {
                if let Some(s) = self.hyrust_in.as_mut().filter(|s| s.connection.hyrust == address) {
                    // on the home address when that went too: back on the usual one
                    if !s.via.is_empty() && s.client.switch_to(address).is_ok() {
                        s.via.clear();
                    }
                    if s.down_since.is_some() || s.resting {
                        s.note = Some((format!("{name} answers again"), Instant::now()));
                    }
                    (s.resting, s.down_since, s.pulse, s.live) = (false, None, None, None);
                    ctx.request_repaint();
                    return;
                }
            }
            View::Booru => {
                if let Some(s) = self.booru_in.as_mut().filter(|s| s.connection.booru == address) {
                    if !s.via.is_empty() && s.booru.switch_to(address).is_ok() {
                        s.via.clear();
                    }
                    (s.resting, s.down_since, s.pulse) = (false, None, None);
                    ctx.request_repaint();
                    return;
                }
            }
        }
        let at = self.config.connections.iter().position(|c| match view {
            View::Hyrust => c.hyrust_address().as_deref() == Some(address),
            View::Booru => c.booru_address().as_deref() == Some(address),
        });
        self.back_notes.retain(|n| n.connect != at.map(|i| (i, view)));
        self.back_notes.push(BackNote { text: format!("{name} is back online"), connect: at.map(|i| (i, view)), at: Instant::now() });
        ctx.request_repaint();
    }

    /// The owner's way round a route that fails: a connected server not
    /// heard from for [`SWITCH_AFTER`] is tried at its other address (its
    /// home network one, or back at the usual one), and the session moves
    /// there if it answers, before [`LOST_AFTER`] gives it up. On the home
    /// network address, the usual one is tried now and then, and taken
    /// back as soon as it answers.
    fn switch(&mut self, ctx: &Context) {
        let due = |down: Option<Instant>, via: &str, tried: Option<Instant>| {
            let wait = tried.is_none_or(|t| t.elapsed() >= RETRY_OTHER);
            let lost = down.is_some_and(|d| d.elapsed() >= SWITCH_AFTER);
            let home = !via.is_empty() && tried.is_none_or(|t| t.elapsed() >= BACK_AFTER);
            wait && (lost || home)
        };
        let mut tries = Vec::new();
        if let Some(s) = self.hyrust_in.as_mut().filter(|s| !s.resting) {
            let other = if s.via.is_empty() { s.connection.local.clone() } else { s.connection.hyrust.clone() };
            if !other.is_empty() && due(s.down_since, &s.via, s.tried_other) {
                s.tried_other = Some(Instant::now());
                s.trying_home = s.via.is_empty();
                let from = s.client.server();
                // the home address proves it is this server before the credential goes there
                let prove = s.via.is_empty().then(|| (s.connection.local.clone(), s.connection.proof_key.clone()));
                tries.push((View::Hyrust, other, from, s.connection.credential.clone(), prove));
            }
        }
        if let Some(s) = self.booru_in.as_mut().filter(|s| !s.resting) {
            let other = if s.via.is_empty() { s.connection.local_booru.clone() } else { s.connection.booru.clone() };
            if !other.is_empty() && due(s.down_since, &s.via, s.tried_other) {
                s.tried_other = Some(Instant::now());
                s.trying_home = s.via.is_empty();
                let from = s.booru.server();
                let prove = s.via.is_empty().then(|| (s.connection.local.clone(), s.connection.proof_key.clone()));
                tries.push((View::Booru, other, from, s.connection.credential.clone(), prove));
            }
        }
        for (view, other, from, credential, prove) in tries {
            self.spawn(ctx, move || {
                if let Some((home, key)) = prove
                    && (home.is_empty() || !Client::proves(&home, &key, LOCAL_WAIT))
                {
                    return Msg::Switch(view, None, from);
                }
                let answers = match view {
                    View::Hyrust => Client::new(&other, Some(&credential)).ok().is_some_and(|c| c.within(LOCAL_WAIT).verify().is_ok()),
                    View::Booru => Booru::new(&other, Some(&credential)).ok().is_some_and(|b| b.within(LOCAL_WAIT).me().is_ok()),
                };
                Msg::Switch(view, answers.then_some(other), from)
            });
        }
        if self.hyrust_in.as_ref().is_some_and(|s| !s.via.is_empty()) || self.booru_in.as_ref().is_some_and(|s| !s.via.is_empty()) {
            ctx.request_repaint_after(RETRY_OTHER);
        }
    }

    /// The other address answered: the session's requests go there now,
    /// unless it moved meanwhile.
    fn switched(&mut self, view: View, to: &str, from: &str, ctx: &Context) {
        match view {
            View::Hyrust => {
                if let Some(s) = self.hyrust_in.as_mut().filter(|s| s.client.server() == from)
                    && s.client.switch_to(to).is_ok()
                {
                    let home = to != s.connection.hyrust;
                    s.via = if home { to.to_string() } else { String::new() };
                    s.trying_home = false;
                    // the events' stream may hang on the old route: opened again
                    s.live = None;
                    s.down_since = None;
                    s.tried_other = Some(Instant::now());
                    s.note = Some((
                        if home {
                            format!("{} stopped answering: carrying on over the home network, {}", config::host_of(&s.connection.hyrust), config::host_of(to))
                        } else {
                            format!("{} answers again: back on it", config::host_of(to))
                        },
                        Instant::now(),
                    ));
                }
            }
            View::Booru => {
                if let Some(s) = self.booru_in.as_mut().filter(|s| s.booru.server() == from)
                    && s.booru.switch_to(to).is_ok()
                {
                    let home = to != s.connection.booru;
                    s.via = if home { to.to_string() } else { String::new() };
                    s.trying_home = false;
                    s.down_since = None;
                    s.tried_other = Some(Instant::now());
                }
            }
        }
        ctx.request_repaint();
    }

    /// The window's close button and the tray's menu. With a server hosted
    /// here, closing hides the window to the tray and the server runs on,
    /// or (with "stop the server when the window closes", or no tray on
    /// this platform) stops the server safely and then closes. Nothing
    /// hosted: it closes as always.
    fn closing(&mut self, ctx: &Context) {
        for pick in crate::tray::take() {
            self.show_window(ctx);
            if pick == crate::tray::Pick::Quit {
                self.quit_hosting(ctx);
            }
        }
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let hosting = self.host.daemon.is_some() || self.host.stopping || self.host.starting;
        if !hosting {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        if self.host.stopping || self.host.starting || self.config.host.stop_on_close || self.host.tray.is_none() {
            self.quit_hosting(ctx);
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.host.hidden = true;
        }
    }

    /// Leave the views connected to the hosted server, as it goes away:
    /// at the addresses it runs at, which settings changed since may not be.
    fn drop_local_sessions(&mut self) {
        let here = self.host.applied.as_ref().unwrap_or(&self.config.host).connection("");
        if self.hyrust_in.as_ref().is_some_and(|s| s.connection.hyrust == here.hyrust) {
            self.hyrust_in = None;
        }
        if self.booru_in.as_ref().is_some_and(|s| s.connection.booru == here.booru) {
            self.leave_booru();
        }
    }

    /// The Server page in `space`: from the rail (`door` false) or on the
    /// connect page, with a way back (`door` true).
    fn server_page(&mut self, ui: &mut Ui, space: Rect, door: bool, acts: &mut Vec<Action>) {
        let daemon = self.host.daemon.as_ref();
        let facts = crate::server::Facts {
            running: daemon.is_some(),
            starting: self.host.starting,
            stopping: self.host.stopping,
            up: daemon.and_then(Daemon::up),
            since: self.host.since,
            error: self.host.error.as_deref(),
            data: &self.data,
            applied: self.host.applied.as_ref(),
            fingerprint: daemon.and_then(Daemon::fingerprint),
            door,
        };
        let (press, changed) = self.server.ui(ui, space, &mut self.config.host, &mut self.host.library, &facts);
        if changed {
            self.save();
        }
        acts.extend(press.map(|p| match p {
            crate::server::Press::Start => Action::Host,
            crate::server::Press::Stop => Action::StopHost,
            crate::server::Press::Restart => Action::RestartHost,
            crate::server::Press::Back => Action::ServerPage(false),
        }));
    }

    /// What the status bar says while the Server page is open.
    fn server_status(&self) -> String {
        let daemon = self.host.daemon.as_ref();
        crate::server::ServerPage::status(&crate::server::Facts {
            running: daemon.is_some(),
            starting: self.host.starting,
            stopping: self.host.stopping,
            up: None,
            since: self.host.since,
            error: None,
            data: &self.data,
            applied: None,
            fingerprint: None,
            door: false,
        })
    }

    /// The Server page in place of the connect page.
    fn server_door(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let t = tokens(ui.ctx());
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |ui| {
            let all = ui.max_rect();
            let w = all.width().min(1240.0);
            let space = Rect::from_min_size(pos2(all.center().x - w / 2.0, all.top() + 12.0), vec2(w, all.height() - 12.0));
            self.server_page(ui, space, true, acts);
        });
    }

    fn show_window(&mut self, ctx: &Context) {
        if self.host.hidden {
            (self.host.hidden, self.host.tuck) = (false, false);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    /// End the app: as the tray's "Stop the server and quit" does.
    pub fn quit(&mut self, ctx: &Context) {
        self.quit_hosting(ctx);
    }

    /// Stop the hosted server safely, then close the app. One starting
    /// is stopped once it is up (`Msg::Hosted`).
    fn quit_hosting(&mut self, ctx: &Context) {
        self.host.quitting = true;
        if self.host.daemon.is_some() {
            self.act(Action::StopHost, ctx);
        } else if !self.host.stopping && !self.host.starting {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Keep what the app should come back to: the page that is open and
    /// how it is set, the volume, the window's size. Noticed every frame,
    /// written a moment after it last changed and as the window closes.
    /// Take what the server's events say and ask again for what they
    /// say has changed: the counts, the jobs, the pages. The downloader's
    /// and the subscriptions' pages are told to ask for theirs.
    fn hear(&mut self, s: &mut HyrustSession, ctx: &Context) {
        // down past its first hour: `recon` asks it in its windows
        if s.resting {
            return;
        }
        let client = s.client.clone();
        // what stream mode's lists catch on this server: files, games, stories
        crate::stream::tick(&client, &s.connection.hyrust, ctx);
        // a route that stops carrying anything (the internet gone) is noticed
        // in seconds, not when a request's ten minutes run out
        let (pinged, asked) = (client.within(PING_WAIT), client.clone());
        s.pulse.get_or_insert_with(|| Pulse::start(ctx, move || pinged.version().is_ok(), move || asked.uptime().ok()));
        let live = s.live.get_or_insert_with(|| Live::start(client, ctx));
        let now = Instant::now();
        for event in live.drain() {
            let change = match event {
                ServerEvent::Hello | ServerEvent::Alive => continue,
                // something was missed: look at everything again
                ServerEvent::Resync => {
                    (s.stale_jobs, s.stale_stats, s.stale_pages) = (s.stale_jobs.or(Some(now)), s.stale_stats.or(Some(now)), s.stale_pages.or(Some(now)));
                    if let Some(notices) = &mut s.notices {
                        notices.nudge();
                    }
                    for tab in &mut s.tabs {
                        if let Some(page) = &mut tab.page {
                            page.nudge();
                        }
                    }
                    for tab in &mut s.tabs {
                        if let Some(subs) = &mut tab.subs {
                            subs.nudge();
                        }
                    }
                    continue;
                }
                ServerEvent::Change(event) => {
                    // this app's own writes to the pages are not news to it
                    if event.client.as_deref() == Some(client_id()) {
                        continue;
                    }
                    event.change
                }
            };
            // what the search pages show: files, their tags, inbox, place and
            // order, and the rules that hide or rename tags
            if matches!(
                change,
                Change::FilesAdded { .. }
                    | Change::FilesPurged { .. }
                    | Change::FilesChanged { field: ChangedField::Tags | ChangedField::Inbox | ChangedField::Domain | ChangedField::Times, .. }
                    | Change::ContentRulesChanged
                    | Change::TagRulesChanged { .. }
                    | Change::IndexRebuilt
            ) {
                for tab in &mut s.tabs {
                    if let Some(page) = &mut tab.page {
                        page.nudge();
                    }
                }
            }
            if matches!(change, Change::Notice { .. } | Change::NoticesChanged)
                && let Some(notices) = &mut s.notices
            {
                notices.nudge();
            }
            match change {
                Change::FilesAdded { .. } | Change::FilesPurged { .. } | Change::FilesChanged { field: ChangedField::Inbox | ChangedField::Domain | ChangedField::Tags, .. } => s.stale_stats = s.stale_stats.or(Some(now)),
                Change::ImportsChanged => {
                    s.stale_stats = s.stale_stats.or(Some(now));
                    if let Some(settings) = &s.settings {
                        settings.nudge(ctx);
                    }
                }
                Change::JobChanged { .. } => s.stale_jobs = s.stale_jobs.or(Some(now)),
                Change::PageChanged { .. } => s.stale_pages = s.stale_pages.or(Some(now)),
                Change::GamesChanged { .. } | Change::NexusTasksChanged => s.games_changed = true,
                // hidden tags change what both libraries show
                Change::ContentRulesChanged => (s.games_changed, s.stories_changed) = (true, true),
                Change::StoriesChanged { .. } => s.stories_changed = true,
                Change::PageDeleted { id } => {
                    // closed elsewhere; the last tab is kept, a view needs one
                    if s.tabs.len() > 1
                        && let Some(at) = s.tabs.iter().position(|t| t.id == id)
                    {
                        s.tabs.remove(at);
                        if s.active > at || s.active >= s.tabs.len() {
                            s.active = s.active.saturating_sub(1);
                        }
                    }
                }
                Change::SubscriptionChanged { .. } => {
                    for tab in &mut s.tabs {
                        if let Some(subs) = &mut tab.subs {
                            subs.nudge();
                        }
                    }
                }
                _ => {}
            }
        }
        const BURST: Duration = Duration::from_millis(400);
        if due(&mut s.stale_stats, BURST, ctx) {
            let client = s.client.clone();
            self.spawn(ctx, move || Msg::Stats(client.stats().ok()));
            if let Some((_, control)) = &mut self.control {
                control.nudge();
            }
        }
        if due(&mut s.stale_pages, BURST, ctx) {
            let client = s.client.clone();
            self.spawn(ctx, move || Msg::Pages(client.pages().unwrap_or_default()));
        }
        // the jobs: when an event says so, and now and then besides (3 s
        // while one runs, a minute otherwise) in case the stream is down
        let every = if s.jobs.iter().any(|j| !j.state.is_final()) { Duration::from_secs(3) } else { Duration::from_secs(60) };
        if due(&mut s.stale_jobs, BURST, ctx) || s.jobs_asked.is_none_or(|at| at.elapsed() >= every) {
            s.jobs_asked = Some(now);
            for tab in &mut s.tabs {
                if let Some(d) = &mut tab.downloader {
                    d.nudge();
                }
            }
            let client = s.client.clone();
            self.spawn(ctx, move || Msg::Jobs(client.jobs().unwrap_or_default()));
        }
        ctx.request_repaint_after(every);
    }

    /// What the title says of a connection: "Local Host" for the server
    /// this app is hosting, however its address was typed (`localhost`,
    /// 127.0.0.1, the computer's own IP), and otherwise the connection's
    /// name.
    fn title_of(&self, name: &str, address: &str, port: u16) -> String {
        if self.host.daemon.is_some() && config::port_of(address) == Some(port) && config::is_this_computer(address) {
            "Local Host".to_string()
        } else {
            name.to_string()
        }
    }

    fn remember(&mut self, ctx: &Context) {
        let mut next = self.config.clone();
        if let Some(s) = &self.hyrust_in
            && let Some(tab) = s.tabs.get(s.active)
        {
            next.page = crate::search::PageState { server: s.connection.hyrust.clone(), tab: tab.id.clone(), viewing: tab.page.as_ref().and_then(SearchPage::viewing) };
        }
        if let Some(s) = &self.booru_in {
            next.booru_query = s.site.query().trim().to_string();
        }
        // the duplicates page as it is set: the one in front, or any that is open
        if let Some(s) = &self.hyrust_in
            && let Some(page) = s.tabs.get(s.active).into_iter().chain(&s.tabs).find_map(|tab| tab.duplicates.as_ref())
        {
            next.duplicates = page.kept();
        }
        for scope in Scope::ALL {
            *next.stream_of(scope) = scope.mode();
        }
        next.search_folded = crate::search::FOLDED.load(Ordering::Relaxed);
        next.rail_admin_open = ADMIN_OPEN.load(Ordering::Relaxed);
        next.slideshow = crate::slideshow::get();
        next.booru_layout = crate::site::layout();
        next.vellum_authors_hero = crate::vellum::AUTHORS_HERO.load(Ordering::Relaxed);
        next.backdrop = crate::backdrop::get();
        #[cfg(feature = "video")]
        {
            next.volume = crate::video::volume();
        }
        let (size, maximized, closing) = ctx.input(|i| {
            let v = i.viewport();
            (v.inner_rect.map(|r| [r.width().round(), r.height().round()]), v.maximized.unwrap_or(false), v.close_requested())
        });
        next.maximized = maximized;
        // the size it has when not filling the screen is the one to come back to
        if !maximized && let Some(size) = size.filter(|s| s[0] >= 360.0 && s[1] >= 420.0) {
            next.window = Some(size);
        }
        if next != self.config {
            self.config = next;
            (self.unsaved, self.written) = (true, Instant::now());
        }
        if self.unsaved && (closing || self.written.elapsed() > Duration::from_secs(1)) {
            self.unsaved = false;
            self.save();
        } else if self.unsaved {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    // ------------------------------------------------------------ answers

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Picture(server, image) => {
                    if let Some(s) = self.hyrust_in.as_mut().filter(|s| s.connection.hyrust == server) {
                        s.picture = image.map(|i| ctx.load_texture("hyrust-me", i, egui::TextureOptions::LINEAR));
                    }
                }
                Msg::Hyrust(Ok(s)) => {
                    crate::bench::mark("connected");
                    (self.hyrust.busy, self.hyrust.adding, self.hyrust.trying, self.hyrust.fix) = (false, false, None, None);
                    self.hyrust.password.clear();
                    self.hyrust.server = s.connection.hyrust.clone();
                    if self.booru.server.is_empty() {
                        self.booru.server = s.connection.booru_address().unwrap_or_default();
                    }
                    self.config.keep(s.connection.clone());
                    self.config.last_hyrust = s.connection.hyrust.clone();
                    self.save();
                    self.hyrust_in = Some(*s);
                }
                Msg::Hyrust(Err(e)) => {
                    let d = &mut self.hyrust;
                    d.busy = false;
                    let refused = e.starts_with("401") || e.starts_with("403");
                    match (d.trying.take(), &mut d.fix) {
                        // the row's own form tried: its answer goes under it
                        (_, Some(fix)) => fix.error = Some(e),
                        // a saved connection refused for want of a key: its row asks for one
                        (Some(at), None) if refused => {
                            let has_key = self.config.connections.get(at).is_some_and(|c| !c.credential.is_empty());
                            d.fix = Some(Fix { at, error: Some(if has_key { e } else { "No access key is saved for this connection. Enter it again, or sign in with an account.".to_string() }), ..Fix::default() });
                        }
                        _ => d.error = Some(e),
                    }
                }
                Msg::Booru(Ok(b)) => {
                    crate::bench::mark("connected");
                    let b = *b;
                    (self.booru.busy, self.booru.adding) = (false, false);
                    self.booru.password.clear();
                    self.booru.server = b.connection.booru.clone();
                    if self.hyrust.server.is_empty() {
                        self.hyrust.server = b.connection.hyrust_address().unwrap_or_default();
                    }
                    self.config.keep(b.connection.clone());
                    self.config.last_booru = b.connection.booru.clone();
                    self.save();
                    let site = crate::site::Site::new(b.booru.clone(), b.me.kind != "guest", self.config.booru_query.clone(), ctx);
                    self.booru_in = Some(BooruSession {
                        site,
                        booru: b.booru,
                        connection: b.connection,
                        me: b.me,
                        pulse: None,
                        tabs: vec![BooruTab { page: crate::site::Page::Posts, query: self.config.booru_query.clone(), title: "posts".to_string() }],
                        active: 0,
                        down_since: None,
                        via: b.via,
                        tried_other: None,
                        trying_home: false,
                        resting: false,
                    });
                    // what it was searching for last time
                }
                Msg::Switch(view, Some(to), from) => self.switched(view, &to, &from, ctx),
                Msg::Switch(View::Hyrust, None, _) => {
                    if let Some(s) = self.hyrust_in.as_mut() {
                        s.trying_home = false;
                    }
                }
                Msg::Switch(View::Booru, None, _) => {
                    if let Some(s) = self.booru_in.as_mut() {
                        s.trying_home = false;
                    }
                }
                Msg::Booru(Err(e)) => {
                    self.booru.busy = false;
                    self.booru.error = Some(e);
                }
                Msg::Hosted(Ok(daemon)) => {
                    self.host.starting = false;
                    let here = self.config.host.connection(daemon.key().as_deref().unwrap_or(""));
                    // a self-signed certificate is trusted by its fingerprint,
                    // for this server's two addresses only
                    if let Some(fp) = daemon.fingerprint() {
                        hyrust_client::trust(&here.hyrust, Some(&fp));
                        hyrust_client::trust(&here.booru, Some(&fp));
                    }
                    self.host.daemon = Some(daemon);
                    (self.host.since, self.host.applied) = (Some(Instant::now()), Some(self.config.host.clone()));
                    if self.host.quitting {
                        // closed while it started: stop it now, then quit
                        self.act(Action::StopHost, ctx);
                        continue;
                    }
                    if self.host.tray.is_none() {
                        self.host.tray = crate::tray::Tray::new(ctx, &format!("Hyrust: hosting a server at {}", here.hyrust)).inspect_err(|e| eprintln!("tray: {e:#}")).ok();
                    }
                    // started hidden but no tray to open it from: the window
                    if self.host.hidden && self.host.tray.is_none() {
                        self.show_window(ctx);
                    }
                    let at = self.config.keep(here);
                    self.save();
                    // straight in, on both sides
                    self.connect_saved(at, View::Hyrust, ctx);
                    self.connect_saved(at, View::Booru, ctx);
                }
                Msg::Hosted(Err(e)) => {
                    self.host.starting = false;
                    self.host.error = Some(e);
                    // started in the tray and the server did not start: say so
                    if self.host.hidden && !self.host.quitting {
                        self.show_window(ctx);
                    }
                    if self.host.quitting {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                Msg::Stopped => {
                    self.host.stopping = false;
                    self.host.tray = None;
                    (self.host.since, self.host.applied) = (None, None);
                    if self.host.quitting {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                Msg::NotEnded(view, why) => match view {
                    View::Hyrust => self.hyrust.error = Some(why),
                    View::Booru => self.booru.error = Some(why),
                },
                Msg::Recovered(view, result) => {
                    let form = match view {
                        View::Hyrust => &mut self.hyrust.recover,
                        View::Booru => &mut self.booru.recover,
                    };
                    if let Some(r) = form {
                        r.busy = false;
                        match result {
                            Ok(code) => r.new_code = Some(code),
                            Err(e) => r.error = Some(e),
                        }
                    }
                }
                Msg::Stats(stats) => {
                    if let (Some(s), Some(stats)) = (&mut self.hyrust_in, stats) {
                        s.stats = Some(stats);
                    }
                }
                Msg::Jobs(jobs) => {
                    if let Some(s) = &mut self.hyrust_in {
                        s.jobs = Arc::new(jobs);
                    }
                    // the first time: what finished before now is not news
                    if self.config.downloads.since == 0 {
                        self.config.downloads.since = now_ms();
                        (self.unsaved, self.written) = (true, Instant::now());
                    }
                }
                Msg::SubsCounts(running, together) => {
                    if let Some(s) = &mut self.hyrust_in
                        && let Some((place, counts @ None)) = &mut s.subs_menu
                    {
                        *counts = Some((running, together));
                        kit::open_menu(ctx, Id::unique("hyrust-subs-menu"), *place);
                    }
                }
                Msg::SubsSaid(said) => {
                    if let Some(s) = &mut self.hyrust_in {
                        s.note = Some((said, Instant::now()));
                        for tab in &mut s.tabs {
                            if let Some(subs) = &mut tab.subs {
                                subs.nudge();
                            }
                        }
                    }
                }
                Msg::Pages(pages) => {
                    if let Some(s) = &mut self.hyrust_in {
                        merge_pages(s, pages);
                    }
                }
                Msg::Swept(result) => {
                    if let Some(s) = &mut self.hyrust_in {
                        s.sweeping = false;
                        if let Some(page) = s.tabs.get_mut(s.active).and_then(|t| t.page.as_mut()) {
                            page.reload(ctx);
                            page.say(result.unwrap_or_else(|e| e));
                        }
                        let client = s.client.clone();
                        self.spawn(ctx, move || Msg::Stats(client.stats().ok()));
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ actions

    fn connect_saved(&mut self, at: usize, view: View, ctx: &Context) {
        let Some(c) = self.config.connections.get(at).cloned() else { return };
        match (view, c.hyrust_address(), c.booru_address()) {
            (View::Hyrust, Some(server), _) => {
                (self.hyrust.busy, self.hyrust.error, self.hyrust.trying) = (true, None, Some(at));
                self.hyrust.server = server.clone();
                self.spawn(ctx, move || {
                    // only known by its booru: ask the booru where its management API is
                    let server = match (c.hyrust.is_empty(), c.booru.is_empty()) {
                        (true, false) => crate::find::hyrust_beside(&c.booru).unwrap_or(server),
                        _ => server,
                    };
                    // only the saved address: never another server found on the way
                    // (the owner, 2026-12-12); the page says when it is offline
                    let first = connect_hyrust(server.clone(), None, c.credential.clone(), Some(c.name.clone()));
                    Msg::Hyrust(match first {
                        // not answering where it usually is: the owner's way in at home
                        Err(e) if !c.local.is_empty() && !refused(&e) && Client::proves(&c.local, &c.proof_key, LOCAL_WAIT) => match connect_hyrust(c.local.clone(), None, c.credential.clone(), Some(c.name.clone())) {
                            Ok(mut s) => {
                                s.via = c.local.clone();
                                s.note = Some((format!("{} did not answer: connected on the home network, {}", config::host_of(&server), config::host_of(&c.local)), Instant::now()));
                                // still the same connection, kept as it is saved
                                s.connection = Connection { credential: s.connection.credential, ..c };
                                Ok(s)
                            }
                            Err(_) => Err(e),
                        },
                        other => other,
                    }
                    .map(Box::new))
                });
            }
            (View::Booru, _, Some(server)) => {
                (self.booru.busy, self.booru.error) = (true, None);
                self.booru.server = server.clone();
                self.spawn(ctx, move || {
                    // only worked out beside the management API (or saved so by
                    // an earlier version, which guessed the booru's port on the
                    // management API's name: wrong behind Tailscale): ask the
                    // same server where its booru is
                    let guessed = !c.hyrust.is_empty() && (c.booru.is_empty() || c.booru.trim_end_matches('/') == config::beside(&c.hyrust, config::BOORU_PORT));
                    let server = if guessed { crate::find::booru_beside(&c.hyrust).unwrap_or(server) } else { server };
                    let first = connect_booru(server, None, c.credential.clone(), Some(c.name.clone()));
                    Msg::Booru(match first {
                        Err(e) if !c.local_booru.is_empty() && !refused(&e) && Client::proves(&c.local, &c.proof_key, LOCAL_WAIT) => match connect_booru(c.local_booru.clone(), None, c.credential.clone(), Some(c.name.clone())) {
                            Ok(mut b) => {
                                b.via = c.local_booru.clone();
                                b.connection = Connection { credential: b.connection.credential, ..c };
                                Ok(b)
                            }
                            Err(_) => Err(e),
                        },
                        other => other,
                    }
                    .map(Box::new))
                });
            }
            _ => {}
        }
    }

    fn act(&mut self, action: Action, ctx: &Context) {
        match action {
            Action::Connection(at) => {
                // the view leaves its connection for the one chosen
                match self.config.view {
                    View::Hyrust => self.hyrust_in = None,
                    View::Booru => self.leave_booru(),
                }
                self.connect_saved(at, self.config.view, ctx);
            }
            Action::Switch(view) => {
                // the picture may have been changed on the booru meanwhile
                if view == View::Hyrust
                    && let Some(s) = self.hyrust_in.as_mut()
                {
                    s.picture_asked = false;
                }
                // the other face of the connection in use, with the same key
                // or account (a session signs in to both): unless that view
                // is already on it, or still connecting
                if view != self.config.view
                    && let Some(at) = self.connected(self.config.view)
                    && self.connected(view) != Some(at)
                    && !(match view { View::Hyrust => self.hyrust.busy, View::Booru => self.booru.busy })
                {
                    match view {
                        View::Hyrust => self.hyrust_in = None,
                        View::Booru => self.leave_booru(),
                    }
                    self.connect_saved(at, view, ctx);
                }
                // the Server and Experiments pages belong to the view they
                // were opened in: each view comes back to its own
                if view != self.config.view {
                    let slot = |v: View| usize::from(v == View::Booru);
                    self.open_in[slot(self.config.view)] = (self.server_open, self.experiments_open);
                    (self.server_open, self.experiments_open) = self.open_in[slot(view)];
                }
                self.config.view = view;
                self.look().apply(ctx);
                self.save();
            }
            Action::Face(face) => {
                if self.face() != face {
                    (self.server_open, self.experiments_open) = (false, false);
                }
                (self.config.nexus, self.config.vellum, self.config.control) = (face == Face::Nexus, face == Face::Vellum, face == Face::Control);
                self.look().apply(ctx);
                self.save();
            }
            Action::ConnectHyrust => {
                let d = &mut self.hyrust;
                let typed = d.server.clone();
                if !crate::find::typed(&typed) {
                    d.error = Some("enter the server's address".into());
                    return;
                }
                let sign_in = (d.mode == 0).then(|| (d.name.trim().to_string(), d.password.clone()));
                let key = if d.mode == 1 { d.key.trim().to_string() } else { String::new() };
                (d.busy, d.error) = (true, None);
                self.spawn(ctx, move || Msg::Hyrust(connect_hyrust(crate::find::find(&typed, View::Hyrust).unwrap_or_default(), sign_in, key, None).map(Box::new)));
            }
            Action::Recover(view) => {
                let (server, name, form) = match view {
                    View::Hyrust => (&self.hyrust.server, &self.hyrust.name, &mut self.hyrust.recover),
                    View::Booru => (&self.booru.server, &self.booru.name, &mut self.booru.recover),
                };
                let Some(r) = form else { return };
                let typed = server.clone();
                if !crate::find::typed(&typed) {
                    r.error = Some("enter the server's address".into());
                    return;
                }
                (r.busy, r.error) = (true, None);
                let (name, code, password) = (name.trim().to_string(), r.code.trim().to_string(), r.password.clone());
                self.spawn(ctx, move || {
                    let server = crate::find::find(&typed, view).unwrap_or_default();
                    // both ask the same of the server; the booru serves it at its own address
                    let done = match view {
                        View::Hyrust => Client::new(&server, None).and_then(|c| c.recover(&name, &code, &password)),
                        View::Booru => Booru::new(&server, None).and_then(|b| b.recover(&name, &code, &password)),
                    };
                    Msg::Recovered(view, done.map_err(|e| said(&e, &server)))
                });
            }
            Action::ConnectBooru { guest } => {
                let d = &mut self.booru;
                let typed = d.server.clone();
                if !crate::find::typed(&typed) {
                    d.error = Some("enter the server's address".into());
                    return;
                }
                let sign_in = (!guest).then(|| (d.name.trim().to_string(), d.password.clone()));
                (d.busy, d.error) = (true, None);
                self.spawn(ctx, move || Msg::Booru(connect_booru(crate::find::find(&typed, View::Booru).unwrap_or_default(), sign_in, String::new(), None).map(Box::new)));
            }
            Action::SignUpBooru => {
                let d = &mut self.booru;
                let typed = d.server.clone();
                if !crate::find::typed(&typed) {
                    d.error = Some("enter the server's address".into());
                    return;
                }
                if d.password != d.again {
                    d.error = Some("the passwords differ".into());
                    return;
                }
                let (name, password, invite) = (d.name.trim().to_string(), d.password.clone(), d.invite.trim().to_string());
                (d.busy, d.error) = (true, None);
                self.spawn(ctx, move || {
                    let server = crate::find::find(&typed, View::Booru).unwrap_or_default();
                    let made = Booru::new(&server, None).and_then(|b| b.sign_up(&name, &password, Some(invite.as_str()).filter(|i| !i.is_empty())));
                    // waiting for approval: signed in all the same, as on the web
                    Msg::Booru(match made {
                        Ok(_) => connect_booru(server, Some((name, password)), String::new(), None).map(Box::new),
                        Err(e) => Err(said(&e, &server)),
                    })
                });
            }
            Action::Reconnect(at, view) => {
                self.back_notes.retain(|n| n.connect != Some((at, view)));
                match view {
                    View::Hyrust => {
                        self.hyrust_in = None;
                        self.nexus = None;
                        self.vellum = None;
                    }
                    View::Booru => self.leave_booru(),
                }
                self.config.view = view;
                self.connect_saved(at, view, ctx);
            }
            Action::AskAgain(view, address) => self.recon.now(view, &address),
            Action::Saved(at) => {
                if self.hyrust.fix.as_ref().is_some_and(|f| f.at != at) {
                    self.hyrust.fix = None;
                }
                self.connect_saved(at, self.config.view, ctx)
            }
            Action::FixSaved => {
                let d = &mut self.hyrust;
                let Some(fix) = &mut d.fix else { return };
                let Some(c) = self.config.connections.get(fix.at).cloned() else { return };
                let Some(server) = c.hyrust_address() else { return };
                let sign_in = (fix.mode == 1).then(|| (fix.name.trim().to_string(), fix.password.clone()));
                let key = if fix.mode == 0 { fix.key.trim().to_string() } else { String::new() };
                fix.error = None;
                (d.busy, d.error, d.server, d.trying) = (true, None, server.clone(), Some(fix.at));
                // a success keeps the new key or session for this connection (`Config::keep`)
                self.spawn(ctx, move || Msg::Hyrust(connect_hyrust(server, sign_in, key, Some(c.name)).map(Box::new)));
            }
            Action::Forget(at) => {
                self.config.forget(at, &self.data);
                self.save();
            }
            Action::Host => {
                if self.host.starting || self.host.stopping || self.host.daemon.is_some() {
                    return;
                }
                // the first time: ask whether it should start by itself
                // (`ask_host`), which presses this again once answered
                if !self.config.host.start_asked {
                    if self.host.ask.is_none() {
                        self.host.ask = Some(HostAsk { on_start: self.config.host.on_start, login: crate::startup::state() });
                    }
                    return;
                }
                let library = self.host.library.trim();
                if library.is_empty() {
                    self.host.error = Some("choose a folder for the library".into());
                    return;
                }
                self.config.host.library = PathBuf::from(library);
                self.save();
                (self.host.starting, self.host.error) = (true, None);
                let (host, data) = (self.config.host.clone(), self.data.clone());
                self.spawn(ctx, move || {
                    Msg::Hosted(Daemon::start(&host, &data).map_err(|e| format!("{e:#}")).inspect(|daemon| {
                        // the booru's listener comes up a moment after
                        let until = Instant::now() + Duration::from_secs(10);
                        while !daemon.up().is_some_and(|u| u.booru) && Instant::now() < until {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }))
                });
            }
            Action::ServerPage(open) => {
                self.server_open = open;
                self.experiments_open &= !open;
            }
            Action::ExperimentsPage(open) => {
                self.experiments_open = open;
                self.server_open &= !open;
            }
            Action::RestartHost => {
                if self.host.starting || self.host.stopping || self.host.daemon.is_none() {
                    return;
                }
                let library = self.host.library.trim();
                if library.is_empty() {
                    self.host.error = Some("choose a folder for the library".into());
                    return;
                }
                self.config.host.library = PathBuf::from(library);
                self.save();
                let Some(daemon) = self.host.daemon.take() else { return };
                self.drop_local_sessions();
                (self.host.starting, self.host.error, self.host.since, self.host.applied) = (true, None, None, None);
                let (host, data) = (self.config.host.clone(), self.data.clone());
                self.spawn(ctx, move || {
                    daemon.quit();
                    Msg::Hosted(Daemon::start(&host, &data).map_err(|e| format!("{e:#}")))
                });
            }
            Action::StopHost => {
                let Some(daemon) = self.host.daemon.take() else { return };
                self.drop_local_sessions();
                self.host.stopping = true;
                self.spawn(ctx, move || {
                    daemon.quit();
                    Msg::Stopped
                });
            }
            // disconnecting is at once and keeps everything; signing out asks first
            Action::Leave(View::Hyrust, false) => self.hyrust_in = None,
            Action::Leave(View::Booru, false) => self.leave_booru(),
            Action::Leave(view, true) => self.ask_out = Some(view),
            Action::SignOut { view: View::Hyrust, revoke } => {
                if let Some(s) = self.hyrust_in.take() {
                    let client = s.client.clone();
                    let session = s.session;
                    self.signed_out(View::Hyrust, session || revoke, &s.connection.hyrust, ctx, move || {
                        if session {
                            return client.logout().map_err(|e| format!("Signed out here, but the server could not be told to end the session: {e}"));
                        }
                        match client.revoke_own_key() {
                            Ok(r) if r.revoked => Ok(()),
                            Ok(_) => Err("The key is forgotten here, but the server did not find it to revoke.".to_string()),
                            Err(e) => Err(format!("The key is forgotten here, but the server did not revoke it: {e}")),
                        }
                    });
                }
            }
            Action::SignOut { view: View::Booru, .. } => {
                if let Some(s) = self.booru_in.take() {
                    let booru = s.booru.clone();
                    self.signed_out(View::Booru, s.me.kind == "session", &s.connection.booru, ctx, move || booru.logout().map_err(|e| format!("Signed out here, but the server could not be told to end the session: {e}")));
                }
                self.leave_booru();
            }
        }
    }

    fn leave_booru(&mut self) {
        self.serial.fetch_add(1, Ordering::SeqCst);
        self.booru_in = None;
    }

    // ----------------------------------------------------------- the switch

    /// A connection page's layout: the switch, then the form and the
    /// servers beside each other, or under each other in a narrow window;
    /// all of it in the middle of the window when it fits.
    fn door(&mut self, ui: &mut Ui, acts: &mut Vec<Action>, (form_w, side_w, gap, edge): (f32, f32, f32, f32), form: fn(&mut Self, &mut Ui, &mut Vec<Action>), side: fn(&mut Self, &mut Ui, &mut Vec<Action>)) {
        // the squares, parting under the pointer: the view's accent in the
        // management view, blue in the booru (the owner's choice)
        let lit = match self.config.view {
            View::Hyrust => tokens(ui.ctx()).accent,
            View::Booru => BOORU_SQUARES,
        };
        kit::backdrop::squares(ui, ui.max_rect(), lit);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let space = ui.available_rect_before_wrap();
            let wide = space.width() >= form_w + gap + side_w + 2.0 * edge;
            let width = if wide { form_w + gap + side_w } else { form_w.min(space.width() - 2.0 * edge).max(200.0) };
            // placed as if the content were always DOOR_H tall, so nothing
            // moves when the view (or the way of signing in) changes and the
            // card under the switch becomes taller or shorter
            let top = ((space.height() - DOOR_H) / 2.0).max(24.0).floor();
            let left = (space.center().x - width / 2.0).round();
            let place = Rect::from_min_size(pos2(left, space.top() + top), vec2(width, 1.0));
            ui.scope_builder(UiBuilder::new().max_rect(place).layout(Layout::top_down(Align::Center)), |ui| {
                ui.set_width(width);
                view_switch(ui, self.config.view, self.face(), acts, Switch::Large);
                // the cards start on a whole pixel
                let under = ui.cursor().top();
                ui.add_space((under + 18.0).ceil() - under);
                if wide {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.allocate_ui_with_layout(vec2(form_w, 0.0), Layout::top_down(Align::Min), |ui| form(self, ui, acts));
                        ui.allocate_ui_with_layout(vec2(side_w, 0.0), Layout::top_down(Align::Min), |ui| side(self, ui, acts));
                    });
                } else {
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        form(self, ui, acts);
                        ui.add_space(gap);
                        side(self, ui, acts);
                    });
                }
            });
            ui.add_space(24.0);
        });
    }

    // ------------------------------------------------- management: the door

    fn hyrust_door(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let t = tokens(ui.ctx());
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |ui| {
            // the form is min(440px, 90vw)
            let edge = (ui.available_width() * 0.05).floor();
            self.door(ui, acts, (440.0, 380.0, 24.0, edge), Self::hyrust_card, Self::servers);
        });
    }

    /// `Connect.tsx`: the card to connect with an account or an access
    /// key.
    fn hyrust_card(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let t = tokens(ui.ctx());
        let saved = self.saved(View::Hyrust);
        let reach = self.reach.watch(View::Hyrust, saved.iter().map(|c| c.2.clone()), ui.ctx());
        let d = &mut self.hyrust;
        let out = ui.scope(|ui| {
            kit::card(ui, 28.0, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 14.0);
                let name = match t.palette {
                    tokens::Palette::Nexus => "Nexus",
                    tokens::Palette::Vellum => "Vellum",
                    tokens::Palette::Control => "Control",
                    _ => "Hyrust",
                };
                kit::say(ui, name, 27.0, BOLD, t.text);
                if let Some(r) = &mut d.recover {
                    match recover_form(ui, &mut d.server, &mut d.name, r, "http://nas:8787") {
                        RecoverPress::Go => acts.push(Action::Recover(View::Hyrust)),
                        RecoverPress::Back => {
                            // back to signing in, with the new password filled in if one was set
                            if let Some(done) = d.recover.take().filter(|r| r.new_code.is_some()) {
                                (d.password, d.mode, d.error) = (done.password, 0, None);
                            }
                        }
                        RecoverPress::Nothing => {}
                    }
                    return;
                }
                // the saved connections first; the form is for another one
                if !d.adding && !saved.is_empty() {
                    let mut press = FixPress::Nothing;
                    if saved_list(ui, &saved, &reach, d.busy, d.error.as_deref(), acts, d.fix.as_mut().map(|f| (f, &mut press))) {
                        (d.adding, d.error, d.fix) = (true, None, None);
                    }
                    match press {
                        FixPress::Connect => acts.push(Action::FixSaved),
                        FixPress::Cancel => d.fix = None,
                        FixPress::Nothing => {}
                    }
                    return;
                }
                if connect::modes(ui, "modes", &mut d.mode, &["account", "invite key"]) {
                    d.error = None;
                }
                let mut enter = false;
                let mut field = |ui: &mut Ui, label: &str, field: Field<'_>| {
                    let r = kit::labelled_field(ui, label, field);
                    enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                };
                field(ui, "Server", Field::new(&mut d.server).hint("http://nas:8787"));
                if d.mode == 0 {
                    field(ui, "Name", Field::new(&mut d.name));
                    field(ui, "Password", Field::new(&mut d.password).password());
                } else {
                    field(ui, "Invite key", Field::new(&mut d.key).password().hint("the key you were given; the owner's access key works here too"));
                }
                if let Some(e) = &d.error {
                    connect::error(ui, e);
                }
                let ready = !d.busy && (d.mode == 1 || (!d.name.trim().is_empty() && !d.password.is_empty()));
                let label = if d.busy {
                    "Connecting\u{2026}"
                } else if d.mode == 0 {
                    "Sign in"
                } else {
                    "Connect"
                };
                if (ui.add(Button::new(label).fill().enabled(ready)).clicked() || enter) && ready {
                    acts.push(Action::ConnectHyrust);
                }
                if d.mode == 0 && ui.add(Button::new("Forgot your password?").link().fill()).clicked() {
                    d.recover = Some(Recover::default());
                }
                if !saved.is_empty() && ui.add(Button::new("Back to saved connections").link().fill()).clicked() {
                    (d.adding, d.error) = (false, None);
                }
            });
        });
        self.card = Some(out.response.rect);
    }

    /// Beside either view's card: hosting a server here. The web app has
    /// no such thing, so it is only built from the kit, not copied.
    fn servers(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let t = tokens(ui.ctx());
        let view = self.config.view;
        let port = match view {
            View::Hyrust => self.config.host.api_port,
            View::Booru => self.config.host.booru_port,
        };
        let address = |c: &Connection| match view {
            View::Hyrust => c.hyrust.clone(),
            View::Booru => c.booru.clone(),
        };
        let muted = |ui: &mut Ui, words: &str| {
            let g = text::wrapped(ui.ctx(), words, SMALL, REGULAR, t.muted, 1.45, ui.available_width());
            let (rect, _) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
            ui.painter().galley(rect.min, g, t.muted);
        };
        kit::card(ui, 22.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            kit::say(ui, "Host your own", 15.0, BOLD, t.text);
            let host = &mut self.host;
            if host.daemon.is_some() {
                let here = self.config.host.connection("");
                ui.horizontal_wrapped(|ui| {
                    kit::state_pill(ui, "hosting", State::Good);
                    kit::status_text(ui, &address(&here));
                });
                if self.config.host.others {
                    muted(ui, &format!("Other devices connect to this computer's address on port {}. The admin key is in {}.", port, self.data.join("admin-key.txt").display()));
                } else {
                    muted(ui, "Only this computer can connect, and it needs no key or sign-in.");
                }
                ui.horizontal(|ui| {
                    if ui.add(Button::new("Stop hosting").danger()).clicked() {
                        acts.push(Action::StopHost);
                    }
                    if ui.add(Button::new("Server page").link()).clicked() {
                        acts.push(Action::ServerPage(true));
                    }
                });
            } else {
                muted(ui, "Run a Hyrust server on this computer and connect to it.");
                kit::labelled_field(ui, "Library folder", Field::new(&mut host.library).enabled(!host.starting));
                let mut changed = kit::checkbox(ui, &mut self.config.host.others, "Let other devices connect (with a key or an account)").changed();
                changed |= kit::checkbox(ui, &mut self.config.host.on_start, "Start it when the app opens").changed();
                changed |= crate::startup::controls(ui, &mut self.config.host.on_start, &self.data);
                if changed && let Err(e) = self.config.save(&self.data) {
                    eprintln!("{e:#}");
                }
                let label = if host.starting {
                    "Starting\u{2026}"
                } else if host.stopping {
                    "Stopping\u{2026}"
                } else {
                    "Host a server"
                };
                if ui.add(Button::new(label).primary().fill().enabled(!host.starting && !host.stopping)).clicked() {
                    acts.push(Action::Host);
                }
                if ui.add(Button::new("Server settings: HTTPS, ports, phones, the log").link().fill()).clicked() {
                    acts.push(Action::ServerPage(true));
                }
            }
            if let Some(e) = &host.error {
                connect::error(ui, e);
            }
        });
    }

    // ------------------------------------------------ management: connected

    /// The search page inside the app's frame.
    fn hyrust_page(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let Some(mut s) = self.hyrust_in.take() else { return };
        let ctx = ui.ctx().clone();
        // the account's picture, kept once on the server for both views
        if !s.picture_asked {
            s.picture_asked = true;
            let (client, server) = (s.client.clone(), s.connection.hyrust.clone());
            self.spawn(&ctx, move || Msg::Picture(server, client.my_picture().ok().flatten().and_then(|bytes| crate::search::decode(&bytes))));
        }
        // the tabs are the server's pages; with none, the page everything opens on
        if let Some(listed) = s.listed.take() {
            // the kinds of page this view has; the server's own pages are Control's here
            const KINDS: [&str; 6] = ["search", "downloader", "subscriptions", "quality", "duplicates", "settings"];
            let mut listed: Vec<(&'static str, PageInfo)> = listed.into_iter().filter_map(|p| Some((*KINDS.iter().find(|k| **k == p.kind)?, p))).collect();
            listed.sort_by_key(|(_, p)| p.position);
            s.tabs = listed.into_iter().map(|(kind, p)| Tab { id: p.id, kind, name: p.name, query: p.query.clone(), page: None, downloader: None, subs: None, quality: None, duplicates: None, saved: p.query, changed: None }).collect();
            if s.tabs.is_empty() {
                let tab = Tab::new("files", Shown::Files.query());
                let (client, id, body) = (s.client.clone(), tab.id.clone(), tab.body(0, tab.query.clone()));
                self.spawn(&ctx, move || {
                    let _ = client.put_page(&id, &body, Some(client_id()));
                    Msg::Stats(None)
                });
                s.tabs.push(tab);
            }
            // the one that was open when the app last closed, if it was this server's
            let kept = &self.config.page;
            s.active = if kept.server == s.connection.hyrust { s.tabs.iter().position(|t| t.id == kept.tab).unwrap_or(0) } else { 0 };
        }
        self.hear(&mut s, &ctx);
        s.active = s.active.min(s.tabs.len().saturating_sub(1));
        let reopen = Some(&self.config.page).filter(|p| p.server == s.connection.hyrust && s.tabs.get(s.active).is_some_and(|t| t.id == p.tab)).and_then(|p| p.viewing);
        let tabs: Vec<(String, Option<String>, &'static icon::Icon)> = s
            .tabs
            .iter()
            .map(|t| {
                let count = t.page.as_ref().map(|p| commas(p.total())).or_else(|| t.subs.as_ref().and_then(SubscriptionsPage::count).map(|n| commas(n as u64)));
                let icon = match t.kind {
                    "downloader" => &icon::IMPORT,
                    "subscriptions" => &icon::CALENDAR_CHECK,
                    "duplicates" => &icon::DUPLICATES,
                    "quality" => &icon::QUALITY,
                    "settings" => &icon::COG,
                    _ => &icon::GRID,
                };
                (t.name.clone(), count, icon)
            })
            .collect();
        // the tab shown is titled by what shows in it: the Devices or
        // Experiments page over its own
        let mut tabs = tabs;
        if let Some(shown) = tabs.get_mut(s.active) {
            if self.server_open {
                *shown = ("devices".to_string(), None, &icon::SERVER);
            } else if self.experiments_open {
                *shown = (self.experiments.title(), None, &icon::BEAKER);
            }
        }
        let (active, client) = (s.active, s.client.clone());
        let Some(tab) = s.tabs.get_mut(active) else {
            self.hyrust_in = Some(s);
            return;
        };
        if tab.kind == "downloader" {
            tab.downloader.get_or_insert_with(|| DownloaderPage::new(client, &ctx));
        } else if tab.kind == "duplicates" {
            tab.duplicates.get_or_insert_with(|| DuplicatesPage::new(client, &ctx, &self.config.duplicates));
        } else if tab.kind == "settings" {
            s.settings.get_or_insert_with(|| FilesSettings::new(client, &ctx));
        } else if tab.kind == "subscriptions" {
            tab.subs.get_or_insert_with(|| SubscriptionsPage::new(client, &ctx));
        } else {
            if tab.kind == "quality" {
                tab.quality.get_or_insert_with(|| QualityBar::new(client.clone(), &ctx));
            }
            tab.page.get_or_insert_with(|| SearchPage::of(client, &tab.query, &tab.name, reopen, &ctx));
        }
        let pills = s.stats.as_ref().map(|stats| vec![("inbox", commas(stats.inbox), None), ("files", commas(stats.files), None)]).unwrap_or_default();
        // the rail (`Workspace.tsx`): everything, the inbox, the archive,
        // the trash, and the counts asked for again
        let shown = tab.shown();
        let (inbox, trash) = s.stats.as_ref().map_or((0, 0), |stats| (stats.inbox, stats.domains.iter().find(|d| d.service.kind == "Trash").map_or(0, |d| d.files)));
        let badge = |n: u64| (n > 0).then(|| compact(n));
        let let_in = s.stats.as_ref().is_some_and(|stats| stats.deleted_let_in);
        let rail = vec![
            RailItem { icon: &icon::GRID, hint: "files: everything, inbox and archive", active: shown == Some(Shown::Files), badge: None, count: 0, admin: false },
            RailItem { icon: &icon::INBOX_TRAY, hint: "inbox (right-click: archive all)", active: shown == Some(Shown::Inbox), badge: badge(inbox), count: inbox, admin: false },
            RailItem { icon: &icon::ARCHIVE_BOX, hint: "archive: files you kept, out of the inbox", active: shown == Some(Shown::Archive), badge: None, count: 0, admin: false },
            RailItem { icon: &icon::TRASH_CAN, hint: "trash (right-click: empty it)", active: shown == Some(Shown::Trash), badge: badge(trash), count: trash, admin: false },
            RailItem { icon: &icon::TRASH_GONE, hint: "deleted for good: what you deleted permanently, to download it again", active: shown == Some(Shown::Deleted), badge: None, count: 0, admin: false },
            RailItem { icon: &icon::IMPORT, hint: "downloader: import files, urls, galleries", active: tab.kind == "downloader", badge: None, count: 0, admin: false },
            RailItem { icon: &icon::CALENDAR_CHECK, hint: "subscriptions: searches that repeat (right-click: pause all)", active: tab.kind == "subscriptions", badge: None, count: 0, admin: false },
            RailItem { icon: &icon::DUPLICATES, hint: "duplicates: decide the pairs that look alike", active: tab.kind == "duplicates", badge: None, count: 0, admin: false },
            RailItem { icon: &icon::QUALITY, hint: "low quality: small pictures and enlarged ones", active: tab.kind == "quality", badge: None, count: 0, admin: false },
            RailItem { icon: &icon::REFRESH, hint: "refresh statistics", active: false, badge: None, count: 0, admin: false },
            RailItem { icon: &icon::COG, hint: "settings: deleted files, tags, stream mode, background pictures", active: tab.kind == "settings", badge: None, count: 0, admin: false },
        ];
        // devices or experiments open over the page: only their button is lit
        let mut rail = rail;
        if self.server_open || self.experiments_open {
            rail.iter_mut().for_each(|item| item.active = false);
        }
        let mut pressed = Pressed::default();
        // the pictures behind the pages, from the server this view is on
        if self.backdrop.as_ref().is_none_or(|b| b.0 != s.connection.hyrust) {
            self.backdrop = (crate::backdrop::get().enabled).then(|| (s.connection.hyrust.clone(), crate::backdrop::Show::new(crate::backdrop::Source::Library(s.client.clone()))));
        }
        let behind = self.backdrop.as_mut().and_then(|b| b.1.frame(&ctx));
        // the files' downloads and notices, not the game library's
        let cards = downloads::Card::of_jobs(&s.jobs);
        if let Some(n) = &mut s.notices {
            n.set_nexus(false);
        }
        let pill_picture = self.pill_picture.frame(&s.client, &s.connection.hyrust, &cards, &self.config.downloads, &ctx);
        let mut bars = Bars {
            behind,
            glow: None,
            view: View::Hyrust,
            face: Face::Files,
            // the address in use: its home network one when on it
            name: if s.via.is_empty() { self.title_of(&s.connection.name, &s.connection.hyrust, self.config.host.api_port) } else { config::host_of(&s.via).to_string() },
            address: s.connection.hyrust_address().unwrap_or_default(),
            via: s.via.clone(),
            up: !s.resting && s.live.as_ref().is_none_or(Live::up) && s.pulse.as_ref().is_none_or(Pulse::up),
            pulse: s.pulse.as_ref().map(Pulse::view),
            rail,
            server: self.server_open,
            experiments: self.experiments_open,
            // in Control, with the server's other pages
            offer: (false, false),
            places: self.places(View::Hyrust, &s.connection),
            tabs,
            active,
            many: true,
            pills,
            status: match (&tab.page, &tab.downloader, &tab.subs) {
                _ if self.server_open => self.server_status(),
                _ if s.note.as_ref().is_some_and(|(_, at)| at.elapsed() < Duration::from_secs(8)) => s.note.as_ref().map(|(said, _)| said.clone()).unwrap_or_default(),
                _ if tab.kind == "settings" => s.settings.as_ref().map(FilesSettings::status).unwrap_or_default(),
                _ if tab.duplicates.is_some() => tab.duplicates.as_ref().map(DuplicatesPage::status).unwrap_or_default(),
                (_, Some(d), _) => d.status(),
                (_, _, Some(subs)) => subs.status(),
                (Some(page), _, _) => page.status(),
                _ => String::new(),
            },
            busy: match (&tab.page, &tab.downloader, &tab.subs) {
                (_, Some(d), _) => d.loading().then_some("sending"),
                (_, _, Some(subs)) => subs.loading().then_some("saving"),
                (Some(page), _, _) => page.loading().then_some("searching"),
                _ => None,
            },
            account: Some(Who { name: s.who.clone(), role: Some(s.role.clone()), line: if s.session { String::new() } else { "key".to_string() }, picture: s.picture.clone() }),
            bell: s.notices.as_ref().map(|n| (n.unread(), n.panel_open())),
            sync: Some(s.sync),
            live: None,
            who: format!("{} ({}) \u{b7} Hyrust {}", s.who, s.role, s.version),
            downloads: Some(DownloadsBar { picture: pill_picture, cards, acknowledged: self.config.downloads.clone(), open: s.downloads_open }),
        };
        // said as long as it is on, so it is not left on unnoticed
        if let_in && !self.server_open && s.note.as_ref().is_none_or(|(_, at)| at.elapsed() >= Duration::from_secs(8)) {
            if !bars.status.is_empty() {
                bars.status += " \u{b7} ";
            }
            bars.status += "deleted files are let back in";
        }
        let space = app_frame(ui, acts, &bars, &mut pressed, |ui, space, _| match (&mut tab.page, &mut tab.downloader, &mut tab.subs) {
            _ if tab.kind == "settings" => {
                if let Some(settings) = &mut s.settings {
                    settings.ui(ui, space);
                }
            }
            _ if tab.duplicates.is_some() => {
                if let Some(duplicates) = &mut tab.duplicates {
                    duplicates.ui(ui, space);
                }
            }
            (_, Some(d), _) => d.ui(ui, space),
            (_, _, Some(subs)) => subs.ui(ui, space),
            (Some(page), _, _) => {
                let space = match &mut tab.quality {
                    Some(bar) => bar.ui(ui, space, page),
                    None => space,
                };
                page.ui(ui, space);
            }
            _ => {}
        });
        self.page_area = space;
        // the user card's cog opens the account's own panel (where you are
        // signed in, password, recovery code), and so does the card; only an
        // account has those, so for a key the cog is the server's settings
        if pressed.cog && !s.session {
            self.open_control(0, acts);
        }
        if (pressed.account.is_some() || pressed.cog) && s.session {
            s.account = Some(Account::new(s.client.clone(), format!("{} ({})", s.who, s.role), &ctx));
        }
        // a page of the view's own, from the rail or the tabs, closes the
        // Server page and the Experiments page
        if pressed.rail.is_some() || pressed.tab.is_some() {
            (self.server_open, self.experiments_open) = (false, false);
        } else if self.server_open {
            self.server_page(ui, space, false, acts);
        } else if self.experiments_open {
            // presence and messages go through the booru view's connection
            let booru = self.booru_in.as_ref().map(|b| b.booru.clone());
            self.experiments.ui(ui, space, booru.as_ref());
        }
        // the library's gate: the welcome, a change of library under way, files gone missing
        if self.setup.as_ref().is_none_or(|g| g.0 != s.connection.hyrust) {
            self.setup = Some((s.connection.hyrust.clone(), crate::library::Library::new(s.client.clone(), true)));
        }
        if let Some((_, gate)) = &mut self.setup
            && gate.gate(ui, ui.ctx().content_rect(), &tokens(&ctx)).moved
        {
            // the server is on another library now: back to the connections, to start afresh there
            self.setup = None;
            acts.push(Action::Leave(View::Hyrust, false));
        }
        const BUTTONS: [Shown; 5] = [Shown::Files, Shown::Inbox, Shown::Archive, Shown::Trash, Shown::Deleted];
        /// The rail's after those; the empty one is the counts', not a page.
        const PAGES: [&str; 6] = ["downloader", "subscriptions", "duplicates", "quality", "", "settings"];
        const SUBSCRIPTIONS: usize = BUTTONS.len() + 1;
        const COUNTS: usize = BUTTONS.len() + 4;
        let mut again = tab.page.as_mut().is_some_and(SearchPage::take_changed) | tab.downloader.as_mut().is_some_and(DownloaderPage::take_changed);
        // the server is told of a changed search a moment after it settles
        if let Some(query) = tab.page.as_ref().map(SearchPage::query)
            && query != tab.saved
        {
            let since = *tab.changed.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_secs(1) {
                (tab.saved, tab.changed) = (query.clone(), None);
                let (client, id, body) = (s.client.clone(), tab.id.clone(), tab.body(active, query));
                self.spawn(&ctx, move || {
                    let _ = client.put_page(&id, &body, Some(client_id()));
                    Msg::Stats(None)
                });
            } else {
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        }
        // a job's or a run's files, asked for as a page of their own
        let mut open_job = tab.downloader.as_mut().and_then(DownloaderPage::take_opened).or_else(|| tab.subs.as_mut().and_then(SubscriptionsPage::take_opened));
        // the notices: the bell, its panel, the toasts above the status bar
        // and the site-setup dialog, and what their buttons ask for
        let (mut notice_inbox, mut notice_kind, mut control) = (false, None, false);
        {
            let notices = s.notices.get_or_insert_with(|| crate::notices::Notices::new(s.client.clone()));
            // `INBOX_REMINDER_AT`: once a visit, when the inbox has piled up
            if !s.reminded
                && let Some(stats) = &s.stats
            {
                s.reminded = true;
                if stats.inbox >= 100 {
                    notices.notify(
                        "inbox-reminder",
                        hyrust_api_types::NoticeKind::Warn,
                        format!("{} files are waiting in your inbox", commas(stats.inbox)),
                        Some("Archive the ones you want to keep and trash the rest. A short inbox makes new imports easy to review.".to_string()),
                        Some(15_000),
                        Some(crate::notices::Act::OpenInbox),
                    );
                }
            }
            if pressed.bell.is_some_and(|(_, clicked)| clicked) {
                notices.toggle();
            }
            let bottom = ctx.content_rect().bottom() - 32.0;
            for press in notices.overlays(&ctx, pressed.bell.map(|(rect, _)| rect), bottom).into_iter().chain(self.notice_wanted.take()) {
                match press {
                    crate::notices::Press::OpenJob(job, name) => open_job = Some((job, name)),
                    crate::notices::Press::OpenInbox => notice_inbox = true,
                    crate::notices::Press::OpenSettings => control = true,
                    crate::notices::Press::OpenSubscriptions => notice_kind = Some("subscriptions"),
                    // the game library's notices do not show here
                    crate::notices::Press::OpenGame(_) => {}
                }
            }
        }
        for press in pressed.downloads.drain(..) {
            match press {
                downloads::Press::Toggle => s.downloads_open = !s.downloads_open,
                downloads::Press::Open(job, name) => {
                    s.downloads_open = false;
                    open_job = Some((job, name));
                }
                downloads::Press::Dismiss(job) => {
                    self.config.downloads = downloads::dismissed(&downloads::Card::of_jobs(&s.jobs), &self.config.downloads, job);
                    (self.unsaved, self.written) = (true, Instant::now());
                }
                downloads::Press::ClearFinished => {
                    self.config.downloads = downloads::cleared(&downloads::Card::of_jobs(&s.jobs), &self.config.downloads);
                    (self.unsaved, self.written) = (true, Instant::now());
                }
            }
        }
        if let Some((job, name)) = open_job {
            let query = job_query(job);
            match s.tabs.iter().position(|t| t.kind == "search" && t.saved == query) {
                Some(at) => s.active = at,
                None => {
                    let tab = Tab::new(&name, query);
                    let (client, id, body) = (s.client.clone(), tab.id.clone(), tab.body(s.tabs.len(), tab.query.clone()));
                    self.spawn(&ctx, move || {
                        let _ = client.put_page(&id, &body, Some(client_id()));
                        Msg::Stats(None)
                    });
                    s.tabs.push(tab);
                    s.active = s.tabs.len() - 1;
                }
            }
        }
        // the tabs: open one, close one, a new one (also Ctrl+T and Ctrl+W)
        let keys = if ctx.egui_wants_keyboard_input() { (false, false) } else { ctx.input(|i| (i.modifiers.command && i.key_pressed(egui::Key::T), i.modifiers.command && i.key_pressed(egui::Key::W))) };
        let mut open_as: Option<Shown> = None;
        let mut replace: Option<Tab> = None;
        let open_tag = s.tabs.get_mut(active).and_then(|t| t.page.as_mut()).and_then(SearchPage::take_open_tag);
        let tab_press = match (pressed.tab, keys) {
            _ if open_tag.is_some() => open_tag.map(|tag| TabPress::Tag(active, tag)),
            (Some(press), _) => Some(press),
            (None, (true, _)) => Some(TabPress::New),
            (None, (_, true)) if s.tabs.len() > 1 => Some(TabPress::Close(active)),
            _ => None,
        };
        // from a tab's menu: several closed at once, the one they were closed around staying open
        let around = match tab_press {
            Some(TabPress::CloseLeft(at)) if at < s.tabs.len() => Some((at, 0..at)),
            Some(TabPress::CloseRight(at)) if at < s.tabs.len() => Some((at, at + 1..s.tabs.len())),
            Some(TabPress::CloseOthers(at)) if at < s.tabs.len() => Some((at, 0..s.tabs.len())),
            _ => None,
        };
        if let Some((keep, range)) = around {
            let (kept, open) = (s.tabs[keep].id.clone(), s.tabs[s.active].id.clone());
            let mut gone = Vec::new();
            let mut at = 0;
            s.tabs.retain(|tab| {
                at += 1;
                let stays = tab.id == kept || !range.contains(&(at - 1));
                if !stays {
                    gone.push(tab.id.clone());
                }
                stays
            });
            // the open tab stays the open one if it is still there; else the one the menu was on
            s.active = s.tabs.iter().position(|t| t.id == open).or_else(|| s.tabs.iter().position(|t| t.id == kept)).unwrap_or(0);
            let client = s.client.clone();
            self.spawn(&ctx, move || {
                for id in gone {
                    let _ = client.delete_page(&id, Some(client_id()));
                }
                Msg::Stats(None)
            });
        }
        match tab_press {
            Some(TabPress::Open(at)) => s.active = at,
            Some(press @ (TabPress::Duplicate(_) | TabPress::Tag(..))) if matches!(press, TabPress::Duplicate(at) | TabPress::Tag(at, _) if at < s.tabs.len()) => {
                let at = match &press {
                    TabPress::Duplicate(at) | TabPress::Tag(at, _) => *at,
                    _ => unreachable!(),
                };
                // the same kind of page with the same search, beside the one it copies;
                // a tag's page searches only that tag, and is named by it
                let from = &s.tabs[at];
                let mut query = from.page.as_ref().map_or_else(|| from.query.clone(), SearchPage::query);
                let tab = match &press {
                    TabPress::Tag(_, tag) => {
                        query.terms = vec![tag.clone()];
                        Tab::new(tag, query)
                    }
                    _ => {
                        let mut tab = if from.kind == "search" { Tab::new(&from.name, query) } else { Tab::of_kind(from.kind) };
                        tab.name = from.name.clone();
                        tab
                    }
                };
                s.tabs.insert(at + 1, tab);
                s.active = at + 1;
                // the new page, and the ones after it at their new places
                let pages: Vec<_> = s.tabs.iter().enumerate().skip(at + 1).map(|(i, tab)| (tab.id.clone(), tab.body(i, tab.query.clone()))).collect();
                let client = s.client.clone();
                self.spawn(&ctx, move || {
                    for (id, body) in pages {
                        let _ = client.put_page(&id, &body, Some(client_id()));
                    }
                    Msg::Stats(None)
                });
            }
            Some(TabPress::Close(at)) if s.tabs.len() > 1 && at < s.tabs.len() => {
                let gone = s.tabs.remove(at);
                if s.active > at || s.active >= s.tabs.len() {
                    s.active = s.active.saturating_sub(1);
                }
                let client = s.client.clone();
                self.spawn(&ctx, move || {
                    let _ = client.delete_page(&gone.id, Some(client_id()));
                    Msg::Stats(None)
                });
            }
            Some(TabPress::New) => {
                // a new page starts on the inbox, as in Hydrus and the web app
                let tab = Tab::new("new page", Shown::Inbox.query());
                let (client, id, body) = (s.client.clone(), tab.id.clone(), tab.body(s.tabs.len(), tab.query.clone()));
                self.spawn(&ctx, move || {
                    let _ = client.put_page(&id, &body, Some(client_id()));
                    Msg::Stats(None)
                });
                s.tabs.push(tab);
                s.active = s.tabs.len() - 1;
            }
            _ => {}
        }
        match pressed.rail {
            // a rail button shows that in the open page
            Some((at, None)) if at < BUTTONS.len() => open_as = Some(BUTTONS[at]),
            // the downloader's page or the subscriptions', or a new one
            Some((at, None)) if at != COUNTS && at - BUTTONS.len() < PAGES.len() => {
                let kind = PAGES[at - BUTTONS.len()];
                // `switchPage`: the open page becomes that page. A rail
                // button never adds a page (only "new page" and Ctrl+T do)
                if s.tabs.get(s.active).is_none_or(|t| t.kind != kind) {
                    replace = Some(Tab::of_kind(kind));
                }
            }
            Some((COUNTS, None)) => again = true,
            // a right-click on the subscriptions opens their menu, once the
            // server has said how many run and how many were paused together
            Some((SUBSCRIPTIONS, Some(place))) => {
                s.subs_menu = Some((place, None));
                let client = s.client.clone();
                self.spawn(&ctx, move || {
                    let running = client.subscriptions().map(|list| list.iter().filter(|s| !s.paused).count()).unwrap_or(0);
                    Msg::SubsCounts(running, client.subscriptions_paused_together().map(|ids| ids.len()).unwrap_or(0))
                });
            }
            // a right-click on the inbox or the trash opens its menu
            Some((at, Some(place))) if matches!(BUTTONS.get(at), Some(Shown::Inbox | Shown::Trash)) => {
                s.rail_menu = Some(BUTTONS[at]);
                kit::open_menu(&ctx, Id::unique("hyrust-rail-menu"), place);
            }
            _ => {}
        }
        // a notice's "open inbox", "open settings" or "open subscriptions"
        if control {
            self.open_control(0, acts);
        }
        if notice_inbox {
            open_as = Some(Shown::Inbox);
        }
        if let Some(kind) = notice_kind
            && s.tabs.get(s.active).is_none_or(|t| t.kind != kind)
        {
            replace = Some(Tab::of_kind(kind));
        }
        if let Some(which) = open_as
            && s.tabs.get(s.active).is_none_or(|t| t.shown() != Some(which))
        {
            replace = Some(Tab::new(which.name(), which.query()));
        }
        // the page a rail button asked for takes the open page's place: its
        // tab, where it stands, and the id the server knows it by
        if let Some(mut tab) = replace {
            let at = s.active.min(s.tabs.len());
            if let Some(old) = s.tabs.get(at) {
                tab.id = old.id.clone();
            }
            let (client, id, body) = (s.client.clone(), tab.id.clone(), tab.body(at, tab.query.clone()));
            self.spawn(&ctx, move || {
                let _ = client.put_page(&id, &body, Some(client_id()));
                Msg::Stats(None)
            });
            if at < s.tabs.len() {
                s.tabs[at] = tab;
            } else {
                s.tabs.push(tab);
            }
            s.active = at;
        }
        if let Some(which) = s.rail_menu {
            let (title, label, danger, count) = match which {
                Shown::Trash => ("trash", format!("empty the trash\u{2026} ({})", commas(trash)), true, trash),
                _ => ("inbox", format!("archive all\u{2026} ({})", commas(inbox)), false, inbox),
            };
            let mut item = kit::MenuItem::new(&label).enabled(count > 0 && !s.sweeping);
            if danger {
                item = item.danger();
            }
            if kit::context_menu(&ctx, Id::unique("hyrust-rail-menu"), &[kit::MenuSection { title: Some(title), items: vec![item] }]).is_some() {
                s.rail_ask = Some(which);
            }
        }
        if let Some((_, Some((running, together)))) = s.subs_menu {
            // `railSections("subscriptions")`: pause all while any runs (or
            // none was paused together), resume once some were
            let word = |n: usize| format!("{n} {}", if n == 1 { "subscription" } else { "subscriptions" });
            let pause = format!("pause all ({running} running)");
            let resume = format!("resume as it was ({together} paused together)");
            let mut items = Vec::new();
            let pausing = running > 0 || together == 0;
            if pausing {
                items.push(kit::MenuItem::new(&pause).enabled(running > 0));
            }
            if together > 0 {
                items.push(kit::MenuItem::new(&resume));
            }
            if let Some((_, at)) = kit::context_menu(&ctx, Id::unique("hyrust-subs-menu"), &[kit::MenuSection { title: Some("subscriptions"), items }]) {
                s.subs_menu = None;
                let client = s.client.clone();
                if pausing && at == 0 {
                    self.spawn(&ctx, move || {
                        Msg::SubsSaid(match client.pause_all_subscriptions() {
                            Ok(_) => format!("paused {}; resume puts {}", word(running), if running == 1 { "it back as it was" } else { "them back as they were" }),
                            Err(e) => e.to_string(),
                        })
                    });
                } else {
                    self.spawn(&ctx, move || {
                        Msg::SubsSaid(match client.resume_all_subscriptions() {
                            Ok(n) => format!("resumed {}", word(n as usize)),
                            Err(e) => e.to_string(),
                        })
                    });
                }
            }
        }
        if let Some(which) = s.rail_ask {
            // the web app's two questions
            let files = |n: u64| format!("{} {}", commas(n), if n == 1 { "file" } else { "files" });
            let (head, body, yes) = match which {
                Shown::Trash => (
                    format!("Delete the {} in the trash permanently?", files(trash)),
                    "Deletes the files from disk and keeps a deletion record, so the same files are not imported again by accident. This cannot be undone.",
                    "Empty the trash",
                ),
                _ => (
                    format!("Archive all {} in the inbox?", files(inbox)),
                    "Every file in the inbox is kept and moves to the archive. They can be sent back to the inbox afterwards, but not as one step.",
                    "Archive all",
                ),
            };
            let ((yes, no), dismissed) = kit::dialog(&ctx, Id::unique("hyrust-rail-ask"), 480.0, &head, |ui| {
                kit::paragraph(ui, body);
                let go = if which == Shown::Trash { Button::new(yes).danger() } else { Button::new(yes).primary() };
                ui.horizontal(|ui| (ui.add(go).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
            });
            let yes = yes || kit::dialog_enter(&ctx, Id::unique("hyrust-rail-ask"));
            if yes {
                s.sweeping = true;
                let client = s.client.clone();
                self.spawn(&ctx, move || Msg::Swept(sweep(&client, which == Shown::Trash)));
            }
            if yes || no || dismissed {
                s.rail_ask = None;
            }
        }
        if let Some(account) = &mut s.account
            && !account.ui(&ctx)
        {
            s.account = None;
        }
        if again {
            let client = s.client.clone();
            self.spawn(&ctx, move || Msg::Stats(client.stats().ok()));
        }
        self.hyrust_in = Some(s);
    }

    // ------------------------------------------------------ Nexus

    /// Nexus, the game library, on the management view's connection: its
    /// own rail and page in the same frame, with the same bell, account
    /// and downloads.
    fn nexus_page(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let Some(mut s) = self.hyrust_in.take() else { return };
        let ctx = ui.ctx().clone();
        if !s.picture_asked {
            s.picture_asked = true;
            let (client, server) = (s.client.clone(), s.connection.hyrust.clone());
            self.spawn(&ctx, move || Msg::Picture(server, client.my_picture().ok().flatten().and_then(|bytes| crate::search::decode(&bytes))));
        }
        self.hear(&mut s, &ctx);
        let (server, mut page) = match self.nexus.take() {
            Some((server, page)) if server == s.connection.hyrust => (server, page),
            _ => (s.connection.hyrust.clone(), crate::nexus::NexusPage::new(s.client.clone(), &ctx)),
        };
        if let Some((false, id)) = self.item_wanted {
            self.item_wanted = None;
            page.show_game(&ctx, id);
        }
        if std::mem::take(&mut s.games_changed) {
            page.changed(&ctx);
        }
        let count = page.count();
        let elsewhere = self.server_open || self.experiments_open;
        let active = page.active();
        let rail = vec![
            RailItem { icon: &icon::GRID, hint: "library: every game", active: !elsewhere && !page.on_downloads() && !page.on_settings() && !page.on_collections(), badge: None, count: 0, admin: false },
            RailItem { icon: &icon::LAYERS, hint: "collections: sets of games you name", active: !elsewhere && page.on_collections(), badge: None, count: 0, admin: false },
            RailItem {
                icon: &icon::DOWNLOAD_RAIL,
                hint: "downloads: site checks, downloads to the server, installs here",
                active: !elsewhere && page.on_downloads(),
                badge: (active > 0).then(|| active.to_string()),
                count: active as u64,
                admin: false,
            },
            RailItem { icon: &icon::COG, hint: "settings: where games, archives and pictures are kept, stream mode", active: !elsewhere && page.on_settings(), badge: None, count: 0, admin: false },
        ];
        let mut pressed = Pressed::default();
        // the game library's own work and notices, not the files'
        let cards = page.download_cards();
        let notices = s.notices.get_or_insert_with(|| crate::notices::Notices::new(s.client.clone()));
        notices.set_nexus(true);
        for (id, kind, title, body, game) in page.take_notices() {
            let ttl = if kind == hyrust_api_types::NoticeKind::Danger { None } else { Some(8_000) };
            notices.notify(&id, kind, title, body, ttl, game.map(crate::notices::Act::OpenGame));
        }
        let bars = Bars {
            // the library's pictures are the management view's backdrop,
            // not the game library's (the owner, 2026-12-12)
            behind: None,
            glow: None,
            view: View::Hyrust,
            face: Face::Nexus,
            // the address in use: its home network one when on it
            name: if s.via.is_empty() { self.title_of(&s.connection.name, &s.connection.hyrust, self.config.host.api_port) } else { config::host_of(&s.via).to_string() },
            address: s.connection.hyrust_address().unwrap_or_default(),
            via: s.via.clone(),
            up: !s.resting && s.live.as_ref().is_none_or(Live::up) && s.pulse.as_ref().is_none_or(Pulse::up),
            pulse: s.pulse.as_ref().map(Pulse::view),
            rail,
            server: self.server_open,
            experiments: self.experiments_open,
            offer: (false, false),
            places: self.places(View::Hyrust, &s.connection),
            tabs: vec![(
                if self.server_open {
                    "devices".to_string()
                } else if self.experiments_open {
                    self.experiments.title()
                } else if page.on_settings() {
                    "settings".to_string()
                } else if page.on_collections() {
                    "collections".to_string()
                } else if page.on_downloads() {
                    "downloads".to_string()
                } else {
                    "games".to_string()
                },
                count.filter(|_| !elsewhere && !page.on_downloads() && !page.on_settings() && !page.on_collections()).map(|n| commas(n as u64)),
                if page.on_settings() && !elsewhere {
                    &icon::COG
                } else if page.on_collections() && !elsewhere {
                    &icon::LAYERS
                } else if page.on_downloads() && !elsewhere {
                    &icon::DOWNLOAD_RAIL
                } else {
                    &icon::GRID
                },
            )],
            active: 0,
            many: false,
            pills: count.map(|n| vec![("games", commas(n as u64), None)]).unwrap_or_default(),
            status: if self.server_open { self.server_status() } else { page.status() },
            busy: page.loading().then_some("reading"),
            account: Some(Who { name: s.who.clone(), role: Some(s.role.clone()), line: if s.session { String::new() } else { "key".to_string() }, picture: s.picture.clone() }),
            bell: s.notices.as_ref().map(|n| (n.unread(), n.panel_open())),
            sync: Some(s.sync),
            live: None,
            who: format!("{} ({}) \u{b7} Hyrust {}", s.who, s.role, s.version),
            downloads: Some(DownloadsBar { picture: None, cards: cards.clone(), acknowledged: self.config.nexus_downloads.clone(), open: s.downloads_open }),
        };
        let space = app_frame(ui, acts, &bars, &mut pressed, |ui, space, _| page.ui(ui, space));
        self.page_area = space;
        if (pressed.account.is_some() || pressed.cog) && s.session {
            s.account = Some(Account::new(s.client.clone(), format!("{} ({})", s.who, s.role), &ctx));
        }
        if pressed.rail.is_some() || pressed.tab.is_some() {
            (self.server_open, self.experiments_open) = (false, false);
            match pressed.rail {
                Some((1, _)) => page.show_collections(),
                Some((2, _)) => page.downloads(),
                Some((3, _)) => page.settings(),
                Some(_) => page.library(),
                None => {}
            }
        } else if self.server_open {
            self.server_page(ui, space, false, acts);
        } else if self.experiments_open {
            let booru = self.booru_in.as_ref().map(|b| b.booru.clone());
            self.experiments.ui(ui, space, booru.as_ref());
        }
        // the bell and the toasts; what their buttons open is the file
        // pages', so they go back there
        {
            let notices = s.notices.get_or_insert_with(|| crate::notices::Notices::new(s.client.clone()));
            if pressed.bell.is_some_and(|(_, clicked)| clicked) {
                notices.toggle();
            }
            let bottom = ctx.content_rect().bottom() - 32.0;
            for press in notices.overlays(&ctx, pressed.bell.map(|(rect, _)| rect), bottom) {
                if let crate::notices::Press::OpenGame(game) = press {
                    (self.server_open, self.experiments_open) = (false, false);
                    page.show_game(&ctx, game);
                }
            }
        }
        for press in pressed.downloads.drain(..) {
            match press {
                downloads::Press::Toggle => s.downloads_open = !s.downloads_open,
                downloads::Press::Open(game, _) => {
                    s.downloads_open = false;
                    (self.server_open, self.experiments_open) = (false, false);
                    if game > 0 {
                        page.show_game(&ctx, game);
                    } else {
                        page.downloads();
                    }
                }
                downloads::Press::Dismiss(id) => {
                    self.config.nexus_downloads = downloads::dismissed(&cards, &self.config.nexus_downloads, id);
                    (self.unsaved, self.written) = (true, Instant::now());
                }
                downloads::Press::ClearFinished => {
                    self.config.nexus_downloads = downloads::cleared(&cards, &self.config.nexus_downloads);
                    (self.unsaved, self.written) = (true, Instant::now());
                }
            }
        }
        if let Some(account) = &mut s.account
            && !account.ui(&ctx)
        {
            s.account = None;
        }
        self.nexus = Some((server, page));
        self.hyrust_in = Some(s);
    }

    // ------------------------------------------------------ Vellum

    /// Vellum, the stories, on the management view's connection: its own
    /// rail and page in the same frame, with the same bell and account.
    fn vellum_page(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let Some(mut s) = self.hyrust_in.take() else { return };
        let ctx = ui.ctx().clone();
        if !s.picture_asked {
            s.picture_asked = true;
            let (client, server) = (s.client.clone(), s.connection.hyrust.clone());
            self.spawn(&ctx, move || Msg::Picture(server, client.my_picture().ok().flatten().and_then(|bytes| crate::search::decode(&bytes))));
        }
        self.hear(&mut s, &ctx);
        let (server, mut page) = match self.vellum.take() {
            Some((server, page)) if server == s.connection.hyrust => (server, page),
            _ => (s.connection.hyrust.clone(), crate::vellum::VellumPage::new(s.client.clone(), &ctx)),
        };
        if std::mem::take(&mut s.stories_changed) {
            page.changed(&ctx);
        }
        if let Some((true, id)) = self.item_wanted {
            self.item_wanted = None;
            page.open_story(&ctx, id);
        }
        let count = page.count();
        let elsewhere = self.server_open || self.experiments_open;
        let on = if elsewhere || page.reading().is_some() { usize::MAX } else { page.on() };
        let rail = vec![
            RailItem { icon: &icon::BOOK, hint: "library: every story", active: on == 0, badge: None, count: 0, admin: false },
            RailItem { icon: &icon::USERS, hint: "authors", active: on == 1, badge: None, count: 0, admin: false },
            RailItem { icon: &icon::TAG, hint: "tags: rename, merge or take off", active: on == 2, badge: None, count: 0, admin: false },
            RailItem { icon: &icon::COG, hint: "settings: how stories read, stream mode, moving from old Vellum", active: on == 3, badge: None, count: 0, admin: false },
        ];
        let mut pressed = Pressed::default();
        if let Some(n) = s.notices.as_mut() {
            n.set_nexus(false);
        }
        let (tab, tab_icon): (String, &'static icon::Icon) = if self.server_open {
            ("devices".to_string(), &icon::GRID)
        } else if self.experiments_open {
            (self.experiments.title(), &icon::GRID)
        } else if let Some(title) = page.reading() {
            (title, &icon::BOOK)
        } else {
            match page.on() {
                1 => ("authors".to_string(), &icon::USERS),
                2 => ("tags".to_string(), &icon::TAG),
                3 => ("settings".to_string(), &icon::COG),
                _ => ("stories".to_string(), &icon::BOOK),
            }
        };
        let bars = Bars {
            behind: None,
            glow: None,
            view: View::Hyrust,
            face: Face::Vellum,
            name: if s.via.is_empty() { self.title_of(&s.connection.name, &s.connection.hyrust, self.config.host.api_port) } else { config::host_of(&s.via).to_string() },
            address: s.connection.hyrust_address().unwrap_or_default(),
            via: s.via.clone(),
            up: !s.resting && s.live.as_ref().is_none_or(Live::up) && s.pulse.as_ref().is_none_or(Pulse::up),
            pulse: s.pulse.as_ref().map(Pulse::view),
            rail,
            server: self.server_open,
            experiments: self.experiments_open,
            offer: (false, false),
            places: self.places(View::Hyrust, &s.connection),
            tabs: vec![(tab, count.filter(|_| on == 0).map(|n| commas(n as u64)), tab_icon)],
            active: 0,
            many: false,
            pills: count.map(|n| vec![("stories", commas(n as u64), None)]).unwrap_or_default(),
            status: if self.server_open { self.server_status() } else { page.status() },
            busy: page.loading().then_some("reading"),
            account: Some(Who { name: s.who.clone(), role: Some(s.role.clone()), line: if s.session { String::new() } else { "key".to_string() }, picture: s.picture.clone() }),
            bell: s.notices.as_ref().map(|n| (n.unread(), n.panel_open())),
            sync: Some(s.sync),
            live: None,
            who: format!("{} ({}) \u{b7} Hyrust {}", s.who, s.role, s.version),
            downloads: None,
        };
        let space = app_frame(ui, acts, &bars, &mut pressed, |ui, space, _| page.ui(ui, space));
        self.page_area = space;
        if (pressed.account.is_some() || pressed.cog) && s.session {
            s.account = Some(Account::new(s.client.clone(), format!("{} ({})", s.who, s.role), &ctx));
        }
        if pressed.rail.is_some() || pressed.tab.is_some() {
            (self.server_open, self.experiments_open) = (false, false);
            match pressed.rail {
                Some((1, _)) => page.authors(&ctx),
                Some((2, _)) => page.tags(&ctx),
                Some((3, _)) => page.settings(&ctx),
                Some(_) => page.library(),
                None => {}
            }
        } else if self.server_open {
            self.server_page(ui, space, false, acts);
        } else if self.experiments_open {
            let booru = self.booru_in.as_ref().map(|b| b.booru.clone());
            self.experiments.ui(ui, space, booru.as_ref());
        }
        {
            let notices = s.notices.get_or_insert_with(|| crate::notices::Notices::new(s.client.clone()));
            if pressed.bell.is_some_and(|(_, clicked)| clicked) {
                notices.toggle();
            }
            let bottom = ctx.content_rect().bottom() - 32.0;
            for press in notices.overlays(&ctx, pressed.bell.map(|(rect, _)| rect), bottom) {
                self.follow_notice(press, acts);
            }
        }
        if let Some(account) = &mut s.account
            && !account.ui(&ctx)
        {
            s.account = None;
        }
        self.vellum = Some((server, page));
        self.hyrust_in = Some(s);
    }

    // ------------------------------------------------------ Control

    /// Open one of Control's pages, by its place in [`crate::control::PAGES`].
    fn open_control(&mut self, page: usize, acts: &mut Vec<Action>) {
        self.control_wanted = Some(page);
        acts.push(Action::Face(Face::Control));
    }

    /// What was pressed in a notice in Control or Vellum: the view that has
    /// it opens, with it.
    fn follow_notice(&mut self, press: crate::notices::Press, acts: &mut Vec<Action>) {
        use crate::notices::Press;
        (self.server_open, self.experiments_open) = (false, false);
        match press {
            Press::OpenSettings => self.open_control(0, acts),
            Press::OpenGame(game) => {
                self.item_wanted = Some((false, game));
                acts.push(Action::Face(Face::Nexus));
            }
            files => {
                self.notice_wanted = Some(files);
                acts.push(Action::Face(Face::Files));
            }
        }
    }

    /// Control, the server's own pages, on the management view's connection:
    /// what is changed here is changed for every view. Devices and
    /// Experiments are offered at its rail's foot.
    fn control_page(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let Some(mut s) = self.hyrust_in.take() else { return };
        let ctx = ui.ctx().clone();
        if !s.picture_asked {
            s.picture_asked = true;
            let (client, server) = (s.client.clone(), s.connection.hyrust.clone());
            self.spawn(&ctx, move || Msg::Picture(server, client.my_picture().ok().flatten().and_then(|bytes| crate::search::decode(&bytes))));
        }
        self.hear(&mut s, &ctx);
        let (server, mut page) = match self.control.take() {
            Some((server, page)) if server == s.connection.hyrust => (server, page),
            _ => (s.connection.hyrust.clone(), ControlPage::new(s.client.clone())),
        };
        if let Some(at) = self.control_wanted.take() {
            page.open(at);
        }
        let elsewhere = self.server_open || self.experiments_open;
        let pages = crate::control::PAGES;
        let rail = pages.iter().enumerate().map(|(i, (_, icon, hint))| RailItem { icon, hint, active: !elsewhere && page.on() == i, badge: None, count: 0, admin: false }).collect();
        let tab = if self.server_open {
            ("devices".to_string(), None, &icon::SERVER)
        } else if self.experiments_open {
            (self.experiments.title(), None, &icon::BEAKER)
        } else {
            (pages[page.on()].0.to_string(), None, pages[page.on()].1)
        };
        let mut pressed = Pressed::default();
        if let Some(n) = s.notices.as_mut() {
            n.set_nexus(false);
        }
        let bars = Bars {
            behind: None,
            glow: None,
            view: View::Hyrust,
            face: Face::Control,
            name: if s.via.is_empty() { self.title_of(&s.connection.name, &s.connection.hyrust, self.config.host.api_port) } else { config::host_of(&s.via).to_string() },
            address: s.connection.hyrust_address().unwrap_or_default(),
            via: s.via.clone(),
            up: !s.resting && s.live.as_ref().is_none_or(Live::up) && s.pulse.as_ref().is_none_or(Pulse::up),
            pulse: s.pulse.as_ref().map(Pulse::view),
            rail,
            server: self.server_open,
            experiments: self.experiments_open,
            offer: (true, true),
            places: self.places(View::Hyrust, &s.connection),
            tabs: vec![tab],
            active: 0,
            many: false,
            pills: Vec::new(),
            status: if self.server_open { self.server_status() } else { page.status() },
            busy: None,
            account: Some(Who { name: s.who.clone(), role: Some(s.role.clone()), line: if s.session { String::new() } else { "key".to_string() }, picture: s.picture.clone() }),
            bell: s.notices.as_ref().map(|n| (n.unread(), n.panel_open())),
            sync: None,
            live: None,
            who: format!("{} ({}) \u{b7} Hyrust {}", s.who, s.role, s.version),
            downloads: None,
        };
        let space = app_frame(ui, acts, &bars, &mut pressed, |ui, space, _| {
            if !elsewhere {
                page.ui(ui, space);
            }
        });
        self.page_area = space;
        if (pressed.account.is_some() || pressed.cog) && s.session {
            s.account = Some(Account::new(s.client.clone(), format!("{} ({})", s.who, s.role), &ctx));
        }
        if pressed.rail.is_some() || pressed.tab.is_some() {
            (self.server_open, self.experiments_open) = (false, false);
            if let Some((at, _)) = pressed.rail {
                page.open(at);
            }
        } else if self.server_open {
            self.server_page(ui, space, false, acts);
        } else if self.experiments_open {
            // presence and messages go through the booru view's connection
            let booru = self.booru_in.as_ref().map(|b| b.booru.clone());
            self.experiments.ui(ui, space, booru.as_ref());
        }
        {
            let notices = s.notices.get_or_insert_with(|| crate::notices::Notices::new(s.client.clone()));
            if pressed.bell.is_some_and(|(_, clicked)| clicked) {
                notices.toggle();
            }
            let bottom = ctx.content_rect().bottom() - 32.0;
            for press in notices.overlays(&ctx, pressed.bell.map(|(rect, _)| rect), bottom) {
                self.follow_notice(press, acts);
            }
        }
        if let Some(account) = &mut s.account
            && !account.ui(&ctx)
        {
            s.account = None;
        }
        self.control = Some((server, page));
        self.hyrust_in = Some(s);
    }

    // ------------------------------------------------------ booru: the door

    fn booru_door(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let t = tokens(ui.ctx());
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |ui| {
            let edge = (ui.available_width() * 0.05).floor();
            self.door(ui, acts, (440.0, 380.0, 24.0, edge), Self::booru_card, Self::servers);
        });
    }

    /// The booru's way in: the management view's card, in the booru's
    /// colours, asking for a name and password or letting a guest through.
    fn booru_card(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let t = tokens(ui.ctx());
        let saved = self.saved(View::Booru);
        let reach = self.reach.watch(View::Booru, saved.iter().map(|c| c.2.clone()), ui.ctx());
        let d = &mut self.booru;
        let out = ui.scope(|ui| {
            kit::card(ui, 28.0, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 14.0);
                kit::say(ui, "Booru", 27.0, BOLD, t.text);
                if let Some(r) = &mut d.recover {
                    match recover_form(ui, &mut d.server, &mut d.name, r, "http://nas:8872") {
                        RecoverPress::Go => acts.push(Action::Recover(View::Booru)),
                        RecoverPress::Back => {
                            if let Some(done) = d.recover.take().filter(|r| r.new_code.is_some()) {
                                (d.password, d.error) = (done.password, None);
                            }
                        }
                        RecoverPress::Nothing => {}
                    }
                    return;
                }
                let mut enter = false;
                let mut field = |ui: &mut Ui, label: &str, field: Field<'_>| {
                    let r = kit::labelled_field(ui, label, field);
                    enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                };
                if !d.adding && !saved.is_empty() {
                    if saved_list(ui, &saved, &reach, d.busy, d.error.as_deref(), acts, None) {
                        (d.adding, d.error) = (true, None);
                    }
                    return;
                }
                let mut tab = usize::from(d.signing_up);
                if connect::modes(ui, "booru-door-tabs", &mut tab, &["sign in", "sign up"]) {
                    (d.signing_up, d.error) = (tab == 1, None);
                }
                field(ui, "Server", Field::new(&mut d.server).hint("http://nas:8872"));
                if d.signing_up {
                    field(ui, "Name", Field::new(&mut d.name).hint("3 to 32: letters, digits, _ - ."));
                    field(ui, "Password", Field::new(&mut d.password).password().hint("8 or more"));
                    field(ui, "Password again", Field::new(&mut d.again).password());
                    field(ui, "Invite code", Field::new(&mut d.invite).hint("if you were given one"));
                    kit::paragraph(ui, "A booru may let you in at once, ask for an invite code, or have a moderator approve the account first.");
                    if let Some(e) = &d.error {
                        connect::error(ui, e);
                    }
                    let ready = !d.busy && !d.name.trim().is_empty() && !d.password.is_empty() && !d.again.is_empty();
                    if (ui.add(Button::new(if d.busy { "Signing up\u{2026}" } else { "Sign up" }).fill().enabled(ready)).clicked() || enter && ready) && !d.busy {
                        acts.push(Action::SignUpBooru);
                    }
                    if !saved.is_empty() && ui.add(Button::new("Back to saved connections").link().fill()).clicked() {
                        (d.adding, d.signing_up, d.error) = (false, false, None);
                    }
                    return;
                }
                field(ui, "Name", Field::new(&mut d.name));
                field(ui, "Password", Field::new(&mut d.password).password());
                if let Some(e) = &d.error {
                    connect::error(ui, e);
                }
                let named = !d.name.trim().is_empty() && !d.password.is_empty();
                let pressed = ui.add(Button::new(if d.busy { "Connecting\u{2026}" } else { "Sign in" }).fill().enabled(!d.busy && named)).clicked();
                if (pressed || enter) && !d.busy {
                    // Enter with no name given is a guest's way in
                    acts.push(Action::ConnectBooru { guest: !named });
                }
                if ui.add(Button::new("Browse as a guest").link().fill().enabled(!d.busy)).clicked() {
                    acts.push(Action::ConnectBooru { guest: true });
                }
                if ui.add(Button::new("Forgot your password?").link().fill()).clicked() {
                    d.recover = Some(Recover::default());
                }
                if !saved.is_empty() && ui.add(Button::new("Back to saved connections").link().fill()).clicked() {
                    (d.adding, d.error) = (false, None);
                }
            });
        });
        self.card = Some(out.response.rect);
    }

    // ----------------------------------------------------- booru: connected

    /// The booru's posts inside the app's frame.
    fn booru_page(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let Some(mut s) = self.booru_in.take() else { return };
        let signed_in = s.me.kind == "session";
        let (pinged, asked) = (s.booru.within(PING_WAIT), s.booru.clone());
        if !s.resting {
            s.pulse.get_or_insert_with(|| Pulse::start(ui.ctx(), move || pinged.me().is_ok(), move || asked.uptime().ok()));
        }
        use crate::site::Page;
        let (page, (title, count)) = (s.site.page(), s.site.title());
        let elsewhere = self.server_open || self.experiments_open;
        let lit = |p: Page| !elsewhere && (p == page || matches!((p, page), (Page::Posts, Page::Post(_)) | (Page::Collections, Page::Collection(_)) | (Page::Settings, Page::User(_)) | (Page::Games, Page::Game(_))));
        // the libraries a shared game can be added to: saved connections
        // with a management address
        s.site.set_game_targets(
            self.config
                .connections
                .iter()
                // not the library this booru shows: that is the owner's own
                .filter(|c| !c.hyrust.trim().is_empty() && c.booru_address().is_none_or(|b| b.trim_end_matches('/') != s.connection.booru.trim_end_matches('/')))
                .map(|c| crate::shared_games::Target { name: if c.name.is_empty() { c.hyrust.clone() } else { c.name.clone() }, address: c.hyrust.clone(), credential: c.credential.clone() })
                .collect(),
        );
        // playing a game from here takes the same server's management API:
        // the one connected to, or the one saved with this booru. Never one
        // guessed from the booru's address: the credential goes there, and
        // another library's server may be what answers
        let same = |c: &Connection| !c.hyrust.trim().is_empty() && c.booru_address().is_some_and(|b| b.trim_end_matches('/') == s.connection.booru.trim_end_matches('/'));
        let open = self.hyrust_in.as_ref().filter(|h| same(&h.connection));
        let address = open.map(|h| &h.connection).into_iter().chain(&self.config.connections).find(|c| same(c)).map_or(String::new(), |c| c.hyrust.clone());
        s.site.set_manager(&address, &s.connection.credential, open.map(|h| &h.client));
        let games = s.site.games_shared(ui.ctx());
        let favourites = s.site.favourites().filter(|n| *n > 0).map(compact);
        let (sync, sync_state) = crate::site::sync_state(&s.site);
        // staff: moderators and above, for pages a server that does not say keeps to them
        let staff = matches!(s.site.my_role().unwrap_or_else(|| s.me.role.clone()).as_str(), "moderator" | "admin" | "owner");
        // who is here: the account's name, also where the library asks for no sign-in
        // a key, or a daemon asking for no sign-in, has a name too; a guest has none
        let who = s.site.who().unwrap_or_else(|| if s.me.kind == "guest" || s.me.name.is_empty() { "guest".to_string() } else { s.me.name.clone() });
        // the ambient colour (an experiment): the theme with the hue of the
        // posts on screen in its grounds, fading as it changes
        let (themed, glow) = s.site.themed(&self.looks.1, ui.ctx());
        themed.apply(ui.ctx());
        let bars = Bars {
            behind: None,
            glow,
            view: View::Booru,
            face: Face::Files,
            name: if s.via.is_empty() { self.title_of(&s.connection.name, &s.connection.booru, self.config.host.booru_port) } else { config::host_of(&s.via).to_string() },
            address: s.connection.booru_address().unwrap_or_default(),
            via: s.via.clone(),
            // the booru has no stream to hear: it is there while it answers
            up: !s.resting && s.pulse.as_ref().is_none_or(Pulse::up),
            pulse: s.pulse.as_ref().map(Pulse::view),
            rail: crate::site::rail(s.site.signed())
                .into_iter()
                .filter(|p| crate::site::page_id(*p).is_none_or(|id| s.site.may_open(id, staff)))
                .filter(|p| *p != Page::Games || games)
                .map(|p| match p {
                    Page::Home => RailItem { icon: &icon::HOME, hint: "home: new posts from what you follow", active: lit(p), badge: None, count: 0, admin: false },
                    Page::Favourites => RailItem { icon: &icon::HEART, hint: "favourites", active: lit(p), badge: favourites.clone(), count: 0, admin: false },
                    Page::Collections => RailItem { icon: &icon::ARCHIVE_BOX, hint: "collections", active: lit(p), badge: None, count: 0, admin: false },
                    Page::Slideshow => RailItem { icon: &icon::SLIDESHOW, hint: "slideshow", active: lit(p), badge: None, count: 0, admin: false },
                    Page::Games => RailItem { icon: &icon::GAMEPAD, hint: "games: the game library shared with you", active: lit(p), badge: None, count: 0, admin: false },
                    Page::Settings => RailItem { icon: &icon::COG, hint: "settings: your account, blacklist, following", active: lit(p), badge: None, count: 0, admin: false },
                    _ => RailItem { icon: &icon::GRID, hint: "posts", active: lit(p), badge: None, count: 0, admin: false },
                })
                .collect(),
            // the tab shown is titled by what it shows: its page, or the
            // Devices or Experiments page over it
            tabs: s
                .tabs
                .iter()
                .enumerate()
                .map(|(at, tab)| match at == s.active {
                    true if self.server_open => ("devices".to_string(), None, &icon::SERVER),
                    true if self.experiments_open => (self.experiments.title(), None, &icon::BEAKER),
                    true => (title.clone(), count.clone(), booru_icon(page)),
                    false => (tab.title.clone(), None, booru_icon(tab.page)),
                })
                .collect(),
            active: s.active,
            server: self.server_open,
            experiments: self.experiments_open,
            offer: (s.site.may_open("experiments", staff), s.site.may_open("devices", staff)),
            places: self.places(View::Booru, &s.connection),
            many: true,
            downloads: None,
            pills: Vec::new(),
            live: Some((format!("booru {sync}"), sync_state)),
            status: if self.server_open { self.server_status() } else { s.site.status() },
            busy: s.site.busy().then_some("loading"),
            who: who.clone(),
            account: Some(Who {
                name: who,
                // the account's role when the booru knows whose this is (a
                // key can be someone's), else the key's
                role: (s.me.kind != "guest").then(|| s.site.my_role().unwrap_or_else(|| s.me.role.clone())),
                line: match s.me.kind.as_str() {
                    _ if signed_in => String::new(),
                    "guest" => "press to sign in".to_string(),
                    _ => "key".to_string(),
                },
                picture: s.site.my_picture(ui.ctx()),
            }),
            bell: None,
            sync: None,
        };
        let mut pressed = Pressed::default();
        let space = app_frame(ui, acts, &bars, &mut pressed, |ui, space, _| s.site.ui(ui, space));
        self.page_area = space;
        // a page closed to this person is not shown, however it was opened
        if !bars.offer.0 {
            self.experiments_open = false;
        }
        if !bars.offer.1 {
            self.server_open = false;
        }
        // the tab shown keeps what it shows, for when it is left
        let here = s.active.min(s.tabs.len().saturating_sub(1));
        s.tabs[here] = BooruTab { page: s.site.page(), query: s.site.query().to_string(), title: title.clone() };
        let ctx = ui.ctx().clone();
        let keys = if ctx.egui_wants_keyboard_input() { (false, false) } else { ctx.input(|i| (i.modifiers.command && i.key_pressed(egui::Key::T), i.modifiers.command && i.key_pressed(egui::Key::W))) };
        let press = match (pressed.tab, keys) {
            (Some(p), _) => Some(p),
            (None, (true, _)) => Some(TabPress::New),
            (None, (_, true)) if s.tabs.len() > 1 => Some(TabPress::Close(here)),
            _ => None,
        };
        let n = s.tabs.len();
        let show = match press {
            Some(TabPress::Open(at)) if at < n => Some(at),
            Some(TabPress::New) => {
                s.tabs.push(BooruTab { page: Page::Posts, query: String::new(), title: "posts".to_string() });
                Some(s.tabs.len() - 1)
            }
            Some(TabPress::Duplicate(at)) if at < n => {
                s.tabs.insert(at + 1, s.tabs[at].clone());
                Some(at + 1)
            }
            Some(TabPress::Close(at)) if at < n && n > 1 => {
                s.tabs.remove(at);
                // the one shown stays, unless it was the one closed
                if at == here {
                    Some(at.min(s.tabs.len() - 1))
                } else {
                    s.active = here - usize::from(at < here);
                    None
                }
            }
            Some(TabPress::CloseLeft(at) | TabPress::CloseRight(at) | TabPress::CloseOthers(at)) if at < n => {
                let keep = |i: usize| match press {
                    Some(TabPress::CloseLeft(_)) => i >= at,
                    Some(TabPress::CloseRight(_)) => i <= at,
                    _ => i == at,
                };
                let kept: Vec<BooruTab> = s.tabs.iter().enumerate().filter(|(i, _)| keep(*i)).map(|(_, t)| t.clone()).collect();
                // where the kept tab, and the one shown, are once the others are gone
                let (at_now, here_now) = ((0..at).filter(|i| keep(*i)).count(), (0..here).filter(|i| keep(*i)).count());
                let shown_kept = keep(here);
                s.tabs = kept;
                if shown_kept {
                    s.active = here_now;
                    None
                } else {
                    Some(at_now)
                }
            }
            _ => None,
        };
        if let Some(to) = show {
            (self.server_open, self.experiments_open) = (false, false);
            if to != s.active || press.is_some_and(|p| !matches!(p, TabPress::Open(_))) {
                s.active = to;
                let tab = s.tabs[to].clone();
                s.site.open_tab(tab.page, tab.query, &ctx);
            }
        }
        // a page of the view's own, pressed in the rail, closes the Server
        // page and the Experiments page
        if pressed.rail.is_some() {
            (self.server_open, self.experiments_open) = (false, false);
        } else if self.server_open {
            self.server_page(ui, space, false, acts);
        } else if self.experiments_open {
            self.experiments.ui(ui, space, Some(&s.booru));
        }
        let ctx = ui.ctx().clone();
        // a rail button shows that page in place
        if let Some((at, None)) = pressed.rail
            && let Some(page) = crate::site::rail(s.site.signed()).get(at).copied()
        {
            s.site.go(page, &ctx);
        }
        if let Some(at) = pressed.account {
            s.site.open_account_menu(&ctx, at);
        }
        if pressed.cog {
            (self.server_open, self.experiments_open) = (false, false);
            s.site.go(Page::Settings, &ctx);
        }
        if std::mem::take(&mut s.site.sign_out) {
            acts.push(Action::Leave(View::Booru, true));
        }
        // a guest signing up or in: the connect card's tab for it, this
        // server filled in; the saved connection stays
        let (up, signing_in) = (std::mem::take(&mut s.site.sign_up), std::mem::take(&mut s.site.sign_in));
        if up || signing_in {
            (self.booru.adding, self.booru.signing_up, self.booru.error) = (true, up, None);
            self.booru.server = s.booru.server().to_string();
            acts.push(Action::Leave(View::Booru, false));
        }
        self.booru_in = Some(s);
    }
}

// ------------------------------------------------------------- the frame

/// How the choice between the views is drawn.
enum Switch {
    /// Large, leading a connection page.
    Large,
    /// A box shaped like the tabs, as tall as they are.
    Boxed(f32),
}

/// The choice between the views: the management view's faces, Control first,
/// then the booru (last since Vellum came, the owner 2026-12-15).
fn view_switch(ui: &mut Ui, view: View, face: Face, acts: &mut Vec<Action>, size: Switch) {
    // Control first: what is changed there changes all the others
    const FACES: [Face; 4] = [Face::Control, Face::Files, Face::Nexus, Face::Vellum];
    let booru = FACES.len();
    let mut at = match view {
        View::Booru => booru,
        View::Hyrust => FACES.iter().position(|f| *f == face).unwrap_or(1),
    };
    let options = ["Control", "Hyrust", "Nexus", "Vellum", "Booru"];
    let changed = match size {
        Switch::Large => kit::segmented_large(ui, "view", &mut at, &options),
        Switch::Boxed(height) => kit::segmented_boxed(ui, "view", &mut at, &options, height),
    };
    if changed {
        // Control, Nexus and Vellum are the management view's connection
        // showing the server's pages, the game library or the stories
        acts.push(Action::Switch(if at == booru { View::Booru } else { View::Hyrust }));
        if let Some(face) = FACES.get(at) {
            acts.push(Action::Face(*face));
        }
    }
}

/// What the bars around a page say.
/// One of the rail's buttons.
/// The rail's admin group is open (kept in the settings as
/// `rail_admin_open`; open the first time).
static ADMIN_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

struct RailItem {
    icon: &'static icon::Icon,
    hint: &'static str,
    active: bool,
    /// The small count on its corner.
    badge: Option<String>,
    /// The number behind it, for the admin group's total when folded.
    count: u64,
    /// One of the admin pages': in the rail's folding admin group.
    admin: bool,
}

struct Bars {
    /// The pictures behind the pages this frame, if any show.
    behind: Option<crate::backdrop::Drawn>,
    /// The ambient colour's glow in the page's top right corner: its
    /// colour and strength.
    glow: Option<(Color32, f32)>,
    view: View,
    /// What the management view's connection shows.
    face: Face,
    /// The server's name, in the title card.
    name: String,
    /// Where it is: pressing the name copies it.
    address: String,
    /// The home network address in use instead, when it is.
    via: String,
    /// The rail's buttons, from the top.
    rail: Vec<RailItem>,
    /// The Server page shows in the page's place.
    server: bool,
    /// The Experiments page shows there.
    experiments: bool,
    /// Whether the rail offers the Experiments and Server (devices) pages:
    /// the booru says who may open them.
    offer: (bool, bool),
    /// The pages' tabs, each with its name and its count once known, and
    /// which is open. `many`: tabs can be closed and added.
    tabs: Vec<(String, Option<String>, &'static icon::Icon)>,
    active: usize,
    many: bool,
    /// The server is being heard from: the title is lit while it is,
    /// and red while it is not.
    up: bool,
    /// The answer times and the uptime, for the room beside the title.
    pulse: Option<pulse::View>,
    /// The downloads pill in the status bar, where there are downloads.
    downloads: Option<DownloadsBar>,
    /// The counts at the top right, in the order they are drawn (from
    /// the right), each with the state that colours its value, if any.
    pills: Vec<(&'static str, String, Option<State>)>,
    /// Who is here, as a user card at the top right: a press opens their
    /// menu, its cog the settings.
    account: Option<Who>,
    /// The saved connections, for the box beside the switch: their place
    /// among the saved, name, address, and whether this view is on it.
    places: Vec<(usize, String, String, bool)>,
    /// The bell, with the unread count and whether its panel is open.
    bell: Option<(usize, bool)>,
    /// The footer's "pages synced" pill.
    sync: Option<Sync>,
    /// The booru's live state ("booru in sync"), a pill at the footer's
    /// right, beside stream mode.
    live: Option<(String, State)>,
    status: String,
    /// What is being waited for, if anything.
    busy: Option<&'static str>,
    who: String,
}

/// The user card's contents.
struct Who {
    name: String,
    /// Their role, for the badge; none for a guest.
    role: Option<String>,
    /// How they are connected: "signed in", "guest", a key's role.
    line: String,
    picture: Option<egui::TextureHandle>,
}

/// The app frame (`.app`: the rail, then the top bar, the page and the
/// status bar). Both views use it; `page` draws in the space between the
/// bars. `pressed` says what was pressed in the rail and the tabs this
/// frame.
fn app_frame(ui: &mut Ui, acts: &mut Vec<Action>, bars: &Bars, pressed: &mut Pressed, page: impl FnOnce(&mut Ui, Rect, &mut Vec<Action>)) -> Rect {
    let mut out = Rect::NOTHING;
    let t = tokens(ui.ctx());
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |ui| {
        let all = ui.max_rect();
        // the two ways out, and Devices and Experiments where they are offered
        let foot_buttons = 2.0 + f32::from(u8::from(bars.offer.0)) + f32::from(u8::from(bars.offer.1));
        // .rail: 76 wide, padding 18px 0 16px, 8px between buttons
        // the full rail, or in a window too short for it (its buttons, an
        // open admin group's arrow and a button, and the foot) the small one
        {
            let grouped = bars.rail.iter().filter(|i| i.admin).count() >= 2;
            let plain = bars.rail.iter().filter(|i| !grouped || !i.admin).count() as f32;
            let step = kit::RAIL_BTN + 8.0;
            let full = 18.0 + 30.0 + 18.0 + plain * step + foot_buttons * step + 16.0;
            kit::set_rail_small(ui.ctx(), false);
            let group = if grouped { kit::group_least(ui.ctx()) + 8.0 } else { 0.0 };
            kit::set_rail_small(ui.ctx(), all.height() < full + group);
        }
        let (rail_w, btn) = (kit::rail_w(ui.ctx()), kit::rail_btn(ui.ctx()));
        let rail = Rect::from_min_size(all.min, vec2(rail_w, all.height()));
        // `.backdrop`: behind everything beside the rail
        if let Some(behind) = &bars.behind {
            behind.paint(ui.painter(), Rect::from_min_max(pos2(rail.right(), all.top()), all.max), t.canvas);
        }
        if let Some((colour, strength)) = bars.glow {
            let page = Rect::from_min_max(pos2(rail.right(), all.top()), all.max);
            let reach = (page.width().max(page.height()) * 0.55).max(200.0);
            kit::paint::glow(&ui.painter().with_clip_rect(page), page.right_top(), reach, colour, 0.8 * strength);
        }
        ui.painter().rect_filled(rail, 0.0, t.rail);
        let inside = Rect::from_min_max(rail.min + vec2((rail_w - btn) / 2.0, 18.0), rail.max - vec2((rail_w - btn) / 2.0, 16.0));
        ui.scope_builder(UiBuilder::new().max_rect(inside).layout(Layout::top_down(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            match bars.view {
                View::Hyrust if matches!(t.palette, tokens::Palette::Nexus | tokens::Palette::Vellum | tokens::Palette::Control) => kit::logo_in(ui, t.accent_2, t.accent),
                View::Hyrust => kit::logo(ui),
                View::Booru => kit::logo_in(ui, t.accent_2, t.accent),
            };
            ui.add_space(18.0);
            // the pages' buttons in the room above the ones at the foot; in a
            // short window they scroll (by the wheel, no bar) so none is
            // lost. The admin pages' fold away into a group of their own,
            // after the others, whose buttons scroll inside it.
            let foot = foot_buttons * (btn + 8.0);
            let middle = (ui.available_height() - foot).max(btn);
            let admin: Vec<usize> = (0..bars.rail.len()).filter(|&i| bars.rail[i].admin).collect();
            // a group of one is just a button
            let grouped = admin.len() >= 2;
            let plain: Vec<usize> = (0..bars.rail.len()).filter(|&i| !grouped || !bars.rail[i].admin).collect();
            let out = egui::ScrollArea::vertical()
                .id_salt("rail-buttons")
                .max_height(middle)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        for &at in &plain {
                            let item = &bars.rail[at];
                            let r = kit::rail_button(ui, item.icon, item.active, item.badge.as_deref());
                            kit::tooltip(ui, &r, item.hint);
                            if r.clicked() {
                                pressed.rail = Some((at, None));
                            } else if r.secondary_clicked() {
                                // beside the button, not under the pointer: its top level with the button's
                                pressed.rail = Some((at, Some(pos2(r.rect.right() + 8.0, r.rect.top()))));
                            }
                        }
                        if grouped {
                            let buttons: Vec<kit::GroupButton> = admin.iter().map(|&i| {
                                let item = &bars.rail[i];
                                kit::GroupButton { icon: item.icon, hint: item.hint, active: item.active, badge: item.badge.as_deref() }
                            }).collect();
                            let total: u64 = admin.iter().map(|&i| bars.rail[i].count).sum();
                            // what the buttons above leave, a little kept so its rounded foot shows
                            let room = middle - plain.len() as f32 * (btn + 8.0) - 6.0;
                            let mut open = ADMIN_OPEN.load(Ordering::Relaxed);
                            let hit = kit::rail_group(ui, "admin", &mut open, &buttons, room, (total > 0).then(|| compact(total)).as_deref());
                            if open != ADMIN_OPEN.swap(open, Ordering::Relaxed) {
                                // kept in the settings
                                ui.ctx().request_repaint();
                            }
                            if let Some((k, place)) = hit {
                                pressed.rail = Some((admin[k], place));
                            }
                        }
                    });
                });
            // more of the rail above or below: it fades into the rail there
            kit::scroll_fades(ui.painter(), out.inner_rect.expand2(vec2((rail_w - btn) / 2.0, 0.0)), &out, t.rail, 0.0, ui.input(|i| i.time));
            // in the rail's own column: the admin group, wider than a
            // button, would push a layout here off the middle
            ui.scope_builder(UiBuilder::new().max_rect(inside).layout(Layout::bottom_up(Align::Center)), |ui| {
                // two ways out, apart so one is not pressed for the other:
                // signing out at the very foot (it asks first), and
                // disconnecting above it (at once, nothing lost)
                let out = kit::rail_button(ui, &icon::LOGOUT, false, None);
                kit::tooltip(ui, &out, "sign out\u{2026}: end this sign-in and take the connection off the saved list");
                if out.clicked() {
                    acts.push(Action::Leave(bars.view, true));
                }
                let away = kit::rail_button(ui, &icon::PLUG, false, None);
                kit::tooltip(ui, &away, "disconnect: back to the connections, staying signed in");
                if away.clicked() {
                    acts.push(Action::Leave(bars.view, false));
                }
                // features being tried out, above disconnect
                if bars.offer.0 {
                    let beaker = kit::rail_button(ui, &icon::BEAKER, bars.experiments, None);
                    kit::tooltip(ui, &beaker, "experiments: presence, messages, and what else is being tried out");
                    if beaker.clicked() {
                        acts.push(Action::ExperimentsPage(!bars.experiments));
                    }
                }
                // this computer's own server, whatever the view is connected to
                if bars.offer.1 {
                    let server = kit::rail_button(ui, &icon::SERVER, bars.server, None);
                    kit::tooltip(ui, &server, "devices: host Hyrust on this computer, for your phone and other devices");
                    if server.clicked() {
                        acts.push(Action::ServerPage(!bars.server));
                    }
                }
            });
        });
        let main = Rect::from_min_max(pos2(rail.right(), all.top()), all.max);
        // .topbar: padding 18px 24px 10px, 16px between its parts
        let title_h = (26.0 * text::NORMAL).round() + 17.0 + 2.0;
        let top = Rect::from_min_size(main.min + vec2(24.0, 18.0), vec2(main.width() - 48.0, title_h));
        // .statusbar: padding 6px 24px 10px
        let status = Rect::from_min_max(pos2(main.left() + 24.0, main.bottom() - 10.0 - 22.0), main.max - vec2(24.0, 10.0));
        ui.scope_builder(UiBuilder::new().max_rect(top).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            // h1: a card 420 wide, 26px at weight 800, letter-spacing -0.02em
            let width = 420.0f32.min(top.width() * 0.4);
            let (rect, _) = ui.allocate_exact_size(vec2(width, title_h), egui::Sense::hover());
            let copied_at = Id::unique("title-copied");
            let painter = ui.painter();
            painter.add(kit::paint::shadow_shape(rect, 16.0, t.shadow[1]));
            painter.add(kit::paint::shadow_shape(rect, 16.0, t.shadow[0]));
            painter.rect(rect, kit::paint::corner(16.0), t.card, egui::Stroke::new(1.0, t.line), egui::StrokeKind::Inside);
            let name = |s: &str| text::spaced(ui.ctx(), s, 26.0, 800.0, t.text, text::NORMAL, -0.52);
            let at = rect.min + vec2(19.0, 9.0);
            let full = name(&bars.name);
            // a long name is cut short so the answer times and the day's
            // uptime keep their room; pointing at it shows it whole, the
            // graph giving way while it does
            let graph_w = if bars.pulse.is_some() { 170.0 } else { 0.0 };
            let short_w = (rect.right() - 16.0 - graph_w - 18.0 - at.x).max(40.0);
            let long = full.size().x > short_w;
            let (g, shown_w) = if long {
                // the name's room as last drawn: once open, pointing anywhere along it keeps it open
                let wide = Id::unique("title-name-wide");
                let last = ui.data(|d| d.get_temp::<f32>(wide)).unwrap_or(short_w);
                let over = ui.rect_contains_pointer(Rect::from_min_max(rect.min, pos2((at.x + last.max(short_w) + 8.0).min(rect.right()), rect.bottom())));
                let k = ui.ctx().animate_bool_with_time(Id::unique("title-name-open"), over, 0.18);
                ui.data_mut(|d| d.insert_temp(wide, short_w + (full.size().x - short_w) * k));
                if k > 0.0 {
                    (full.clone(), short_w + (full.size().x - short_w) * k)
                } else {
                    // as many letters as fit before the ellipsis
                    let chars: Vec<char> = bars.name.chars().collect();
                    let mut n = chars.len();
                    let mut cut = full.clone();
                    while n > 1 {
                        n -= 1;
                        cut = name(&format!("{}\u{2026}", chars[..n].iter().collect::<String>().trim_end()));
                        if cut.size().x <= short_w {
                            break;
                        }
                    }
                    let w = cut.size().x;
                    (cut, w)
                }
            } else {
                let w = full.size().x;
                (full, w)
            };
            let clipped = painter.with_clip_rect(Rect::from_min_max(rect.min, pos2((at.x + shown_w).min(rect.right() - 19.0), rect.bottom())));
            // pressing the name copies where the server is: the name only,
            // so the answer times and the uptime beside it keep their own tips
            if !bars.address.is_empty() {
                let over_name = Rect::from_min_size(at, vec2(shown_w.min(rect.right() - 19.0 - at.x), g.size().y));
                let name_hit = ui.interact(over_name, Id::unique("title-name-copy"), egui::Sense::click());
                if name_hit.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let hint = if bars.via.is_empty() {
                    format!("{}: press to copy the address", bars.address)
                } else {
                    format!("{}, on the home network (the usual address, {}, did not answer): press to copy it", bars.via, bars.address)
                };
                kit::tooltip(ui, &name_hit, &hint);
                if name_hit.clicked() {
                    // the address in use
                    crate::clip::text(ui.ctx(), if bars.via.is_empty() { bars.address.clone() } else { bars.via.clone() }, "address copied");
                    let now = ui.input(|i| i.time);
                    ui.data_mut(|d| d.insert_temp(copied_at, now));
                }
            }
            // the room right of the name: the answer times over the day's uptime
            let room = Rect::from_min_max(pos2((at.x + shown_w + 18.0).min(rect.right()), rect.top() + 9.0), pos2(rect.right() - 16.0, rect.bottom() - 9.0));
            if let Some(view) = &bars.pulse {
                pulse::draw(ui, room, view);
            }
            if bars.up {
                // connected: pastel colours rolling through the letters in
                // waves, as the connection page's ground shimmers
                let time = ui.input(|i| i.time) as f32;
                let dark = u16::from(t.card.r()) + u16::from(t.card.g()) + u16::from(t.card.b()) < 384;
                text::paint_by(&clipped, at, g, |p| kit::shimmer(p - at, time, dark));
                // at full rate whenever it can be seen; a minimized window
                // has nothing to show, so it waits to be brought back
                if !ui.input(|i| i.viewport().minimized.unwrap_or(false)) {
                    ui.ctx().request_repaint_after(Duration::from_millis(33));
                }
            } else {
                clipped.galley_with_override_text_color(at, g, t.danger);
            }
            // "copied", a moment after the name was pressed
            if let Some(when) = ui.data(|d| d.get_temp::<f64>(copied_at)) {
                let gone = ui.input(|i| i.time) - when;
                if gone < 1.6 {
                    let k = (1.0 - ((gone - 1.2) / 0.4).clamp(0.0, 1.0)) as f32;
                    let word = text::line(ui.ctx(), "address copied", 11.5, text::BOLD, Color32::PLACEHOLDER, 1.2);
                    let pill = Rect::from_min_size(pos2(rect.right() - 12.0 - word.size().x - 16.0, rect.center().y - 11.0), vec2(word.size().x + 16.0, 22.0));
                    ui.painter().rect_filled(pill, 11.0, kit::State::Good.color(&t).gamma_multiply(0.9 * k));
                    ui.painter().galley(pos2(pill.left() + 8.0, pill.center().y - word.size().y / 2.0), word, Color32::WHITE.gamma_multiply(k));
                    ui.ctx().request_repaint();
                }
            }
            // .tabs stretch: a tab is as tall as the title's box. They take
            // what room the counts at the right leave, and scroll sideways
            // when there are more than fit.
            // (the boxes at the right are measured each frame and the tabs
            // leave that much room, so the bell never sits over the new-page
            // button on a narrower window; a fixed 300 once let them overlap)
            // The count boxes go first when the tabs would be left under
            // TABS_LEAST (they are measured apart, so hiding them cannot make
            // them come back the next frame and flicker).
            const TABS_LEAST: f32 = 260.0;
            let right_id = Id::unique("top-right-width");
            let pills_id = Id::unique("top-pills-width");
            let right_w = ui.data(|d| d.get_temp::<f32>(right_id)).unwrap_or(300.0);
            let pills_w = ui.data(|d| d.get_temp::<f32>(pills_id)).unwrap_or(0.0);
            let show_pills = top.width() >= 900.0 && ui.available_width() - right_w - pills_w - 12.0 >= TABS_LEAST;
            let room = (ui.available_width() - right_w - if show_pills { pills_w } else { 0.0 } - 12.0).max(0.0);
            ui.allocate_ui_with_layout(vec2(room, title_h), Layout::left_to_right(Align::Center), |ui| {
                egui::ScrollArea::horizontal().id_salt("tabs").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let closable = bars.many && bars.tabs.len() > 1;
                    for (at, (name, count, icon)) in bars.tabs.iter().enumerate() {
                        // over a picture the other pages' tabs need a ground of their own to be read
                        let ground = (bars.behind.is_some() && at != bars.active).then(|| ui.painter().add(egui::Shape::Noop));
                        let r = kit::tab_sized(ui, Some(*icon), name, count.as_deref(), at == bars.active, closable, Some(title_h));
                        if let Some(ground) = ground {
                            ui.painter().set(ground, egui::epaint::RectShape::filled(r.response.rect, kit::paint::corner(12.0), t.card));
                        }
                        // a tab opened out of sight (by the rail, or new) is brought into it
                        if at == bars.active {
                            let seen = Id::unique("tab-in-sight");
                            if ui.data(|d| d.get_temp::<(usize, usize)>(seen)) != Some((at, bars.tabs.len())) {
                                ui.data_mut(|d| d.insert_temp(seen, (at, bars.tabs.len())));
                                r.response.scroll_to_me(None);
                            }
                        }
                        // a right-click: the tab's menu
                        if bars.many
                            && let Some(place) = r.response.secondary_clicked().then(|| r.response.interact_pointer_pos()).flatten()
                        {
                            kit::open_about(ui.ctx(), Id::unique("tab-menu"), place, at);
                        }
                        // its cross, or a middle-click on it (as a browser's tab)
                        if r.close || bars.many && r.response.middle_clicked() {
                            pressed.tab = Some(TabPress::Close(at));
                        } else if r.response.clicked() {
                            pressed.tab = Some(TabPress::Open(at));
                        }
                    }
                    if bars.many {
                        // the web's: `<button class="primary"><PlusIcon /> new page</button>`
                        let add = ui.add(Button::new("new page").primary().icon(&kit::icon::PLUS));
                        kit::tooltip(ui, &add, "Ctrl+T");
                        if add.clicked() {
                            pressed.tab = Some(TabPress::New);
                        }
                    }
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                // boxes shaped like the tabs and as tall: the switch, who is
                // here, and the counts
                view_switch(ui, bars.view, bars.face, acts, Switch::Boxed(title_h));
                // the saved connections, between the switch and who is here
                // (a short bar has no room for them beside who is here: the
                // rail's connections button has the same list)
                if top.width() >= 1000.0 {
                    let places: Vec<kit::Place> = bars.places.iter().map(|(_, name, address, here)| kit::Place { name, address, here: *here }).collect();
                    if let Some(i) = kit::connection_box(ui, &places, title_h) {
                        acts.push(Action::Connection(bars.places[i].0));
                    }
                }
                if let Some(who) = &bars.account {
                    let press = kit::user_card(ui, &kit::UserCard { name: &who.name, line: &who.line, role: who.role.as_deref(), picture: who.picture.as_ref(), up: bars.up }, title_h);
                    pressed.account = press.card;
                    pressed.cog = press.cog;
                }
                let before_pills = ui.min_rect().width();
                if show_pills {
                    for (label, value, state) in &bars.pills {
                        kit::stat_box(ui, label, value, title_h, state.map(|s| s.color(&t)));
                    }
                    let w = ui.min_rect().width() - before_pills;
                    if ui.data(|d| d.get_temp::<f32>(pills_id)).is_none_or(|old| (old - w).abs() > 0.5) {
                        ui.data_mut(|d| d.insert_temp(pills_id, w));
                        ui.ctx().request_repaint();
                    }
                }
                let pills_drawn = ui.min_rect().width() - before_pills;
                // `<NotificationBell />`, before the counts
                if let Some((unread, open)) = bars.bell {
                    let bell = crate::notices::bell(ui, unread, open, title_h);
                    pressed.bell = Some((bell.rect, bell.clicked()));
                }
                // how wide the boxes came out (but the counts), for the tabs next frame
                let used = ui.min_rect().width() - pills_drawn;
                if ui.data(|d| d.get_temp::<f32>(right_id)).is_none_or(|w| (w - used).abs() > 0.5) {
                    ui.data_mut(|d| d.insert_temp(right_id, used));
                    ui.ctx().request_repaint();
                }
            });
        });
        // a tab's menu
        if let Some(at) = kit::about::<usize>(ui.ctx(), Id::unique("tab-menu")).filter(|at| *at < bars.tabs.len()) {
            let (n, more) = (bars.tabs.len(), bars.tabs.len() > 1);
            let sections = [
                kit::MenuSection { title: Some(&bars.tabs[at].0), items: vec![kit::MenuItem::new("close tabs to the left").enabled(at > 0), kit::MenuItem::new("close tabs to the right").enabled(at + 1 < n), kit::MenuItem::new("close other tabs").enabled(more)] },
                kit::MenuSection { title: None, items: vec![kit::MenuItem::new("duplicate tab")] },
                kit::MenuSection { title: None, items: vec![kit::MenuItem::new("close tab (Ctrl+W)").icon(&icon::CLOSE).danger().enabled(more)] },
            ];
            match kit::context_menu(ui.ctx(), Id::unique("tab-menu"), &sections) {
                Some((0, 0)) => pressed.tab = Some(TabPress::CloseLeft(at)),
                Some((0, 1)) => pressed.tab = Some(TabPress::CloseRight(at)),
                Some((0, 2)) => pressed.tab = Some(TabPress::CloseOthers(at)),
                Some((1, _)) => pressed.tab = Some(TabPress::Duplicate(at)),
                Some((2, _)) => pressed.tab = Some(TabPress::Close(at)),
                _ => {}
            }
        }
        // the Server page is drawn there by the shell, in the view's page's place
        let space = Rect::from_min_max(pos2(main.left(), top.bottom() + 10.0), pos2(main.right(), status.top() - 6.0));
        out = space;
        if !bars.server && !bars.experiments {
            page(ui, space, acts);
        }
        ui.scope_builder(UiBuilder::new().max_rect(status).layout(Layout::left_to_right(Align::Center)), |ui| {
            let said = kit::status_text(ui, &bars.status);
            // `.downloads-pill`: in the middle of the bar, a set width (the
            // words inside changing does not resize it), where there is room
            if let Some(d) = &bars.downloads {
                let width = (status.width() * 0.36).clamp(280.0, 620.0);
                let left = (status.center().x - width / 2.0).max(said.rect.right() + 16.0);
                let pill = Rect::from_min_size(pos2(left, status.center().y - 13.0), vec2(width, 26.0));
                if pill.right() < status.right() - 260.0 {
                    if downloads::pill(ui, pill, &d.cards, &d.acknowledged, d.open, d.picture) {
                        pressed.downloads.push(downloads::Press::Toggle);
                    }
                    if d.open {
                        pressed.downloads.extend(downloads::panel(ui.ctx(), pill, &d.cards, &d.acknowledged));
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                // `StreamPill`: stream mode at a glance, and its quick switch: last on
                // the right in every view, whatever else is there (the owner, 2026-12-17)
                if status.width() >= 900.0 {
                    let mode = crate::stream::mode();
                    let pill = kit::state_pill(ui, if mode.on() { "stream mode active" } else { "stream mode" }, if mode.on() { State::Busy } else { State::Waiting });
                    let press = ui.interact(pill.rect, egui::Id::unique("stream-pill"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    let hint = if mode.on() {
                        let things = crate::stream::showing().things();
                        format!("{}. Press to turn stream mode off (settings has the tags)", [mode.enabled.then(|| format!("matching {things} are blurred")), mode.hide_enabled.then(|| format!("matching {things} are hidden"))].into_iter().flatten().collect::<Vec<_>>().join("; "))
                    } else {
                        "press to turn stream mode back on (settings has the tags)".to_string()
                    };
                    kit::tooltip(ui, &press, &hint);
                    if press.clicked() {
                        crate::stream::set(mode.toggled());
                    }
                }
                // no "connected" pill: the server card at the top already says so
                // (owner, 2026-12-09); only a lost connection or work under way
                match busy_shown(ui.ctx(), bars.busy) {
                    _ if !bars.up => drop(kit::state_pill(ui, "not connected", State::Failed)),
                    Some(what) => drop(kit::state_pill(ui, &what, State::Busy)),
                    None => {}
                }
                if let Some((label, state)) = bars.live.as_ref().filter(|_| status.width() >= 700.0) {
                    let pill = kit::state_pill(ui, label, *state);
                    kit::tooltip(ui, &pill, "whether this app hears the booru's changes as they happen");
                }
                if let Some(sync) = bars.sync.filter(|_| status.width() >= 900.0) {
                    let (label, state, hint) = sync.pill();
                    let pill = kit::state_pill(ui, label, state);
                    kit::tooltip(ui, &pill, hint);
                }
                if status.width() >= 700.0 {
                    kit::status_text(ui, &bars.who);
                }
            });
        });
    });
    out
}

/// How long work must go on before its pill shows, and how long quiet
/// before it goes: short reads come and go many times a second, and a pill
/// flicking in and out shoves the footer's others back and forth.
const BUSY_STEADY: f64 = 1.5;

/// The busy pill's word to show now, if any, from what is under way
/// (`busy`): shown once work has gone on [`BUSY_STEADY`], kept until it
/// has been quiet as long.
fn busy_shown(ctx: &egui::Context, busy: Option<&str>) -> Option<String> {
    #[derive(Clone, Default)]
    struct Seen {
        /// Since when it has been busy, or quiet.
        since: f64,
        busy: bool,
        shown: Option<String>,
    }
    let id = Id::unique("footer-busy");
    let now = ctx.input(|i| i.time);
    let mut seen = ctx.data(|d| d.get_temp::<Seen>(id)).unwrap_or_default();
    if seen.busy != busy.is_some() {
        seen.busy = busy.is_some();
        seen.since = now;
    }
    let steady = now - seen.since >= BUSY_STEADY;
    match busy {
        Some(what) if seen.shown.is_some() || steady => seen.shown = Some(what.to_string()),
        None if steady => seen.shown = None,
        _ => ctx.request_repaint_after(Duration::from_secs_f64((BUSY_STEADY - (now - seen.since)).max(0.05))),
    }
    let out = seen.shown.clone();
    ctx.data_mut(|d| d.insert_temp(id, seen));
    out
}

// ---------------------------------------------------------------- the work

/// What this app calls itself when it signs in, for the account's list
/// of devices: the computer's name is how its owner tells one from
/// another. It goes only to the server being signed in to.
fn device() -> String {
    let computer = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok().filter(|n| !n.trim().is_empty());
    match computer {
        Some(name) => format!("Hyrust app on {}", name.trim()),
        None => "Hyrust app".to_string(),
    }
}

/// The forgotten-password form of a connection page: the server and the
/// name (the page's own), the recovery code and the new password; then,
/// when it has worked, the new recovery code.
fn recover_form(ui: &mut Ui, server: &mut String, name: &mut String, r: &mut Recover, hint: &str) -> RecoverPress {
    let t = tokens(ui.ctx());
    if let Some(code) = &r.new_code {
        kit::paragraph(ui, "Your password is changed. This is your new recovery code, shown this once. Keep it somewhere safe: it is the way back in if the password is forgotten again.");
        ui.horizontal(|ui| {
            let g = text::mono(ui.ctx(), code, 15.0, BOLD, t.text, text::MONO_NORMAL, 0.0);
            let (rect, _) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
            ui.painter().galley(rect.min, g, t.text);
            if ui.add(Button::new("Copy").small()).clicked() {
                crate::clip::text(ui.ctx(), code.clone(), "code copied");
            }
        });
        return if ui.add(Button::new("Back to sign in").primary().fill()).clicked() { RecoverPress::Back } else { RecoverPress::Nothing };
    }
    kit::paragraph(ui, "Your name and the account's recovery code set a new password.");
    kit::labelled_field(ui, "Server", Field::new(server).hint(hint));
    kit::labelled_field(ui, "Name", Field::new(name));
    kit::labelled_field(ui, "Recovery code", Field::new(&mut r.code));
    kit::labelled_field(ui, "New password", Field::new(&mut r.password).password());
    if let Some(e) = &r.error {
        connect::error(ui, e);
    }
    let ready = !r.busy && !name.trim().is_empty() && !r.code.trim().is_empty() && !r.password.is_empty();
    let mut press = RecoverPress::Nothing;
    if ui.add(Button::new(if r.busy { "Setting\u{2026}" } else { "Set a new password" }).primary().fill().enabled(ready)).clicked() {
        press = RecoverPress::Go;
    }
    if ui.add(Button::new("Back to sign in").link().fill()).clicked() {
        press = RecoverPress::Back;
    }
    press
}

/// The saved connections of a connection page (the owner, 2026-12-08:
/// the app opens on "a list of established/saved connections with a
/// button on the bottom to add another"): each with its name and
/// address, "Connect" and "Forget". True when "Add another connection"
/// was pressed.
fn saved_list(ui: &mut Ui, saved: &[(usize, String, String, bool)], reach: &std::collections::HashMap<String, Option<bool>>, busy: bool, error: Option<&str>, acts: &mut Vec<Action>, mut fix: Option<(&mut Fix, &mut FixPress)>) -> bool {
    let t = tokens(ui.ctx());
    kit::say(ui, if busy { "Connecting\u{2026}" } else { "Saved connections" }, 15.0, BOLD, t.text);
    for (at, name, address, last) in saved {
        let fixing = fix.as_mut().filter(|(f, _)| f.at == *at);
        egui::Frame::NONE.fill(t.card_soft).stroke(egui::Stroke::new(1.0, t.line)).corner_radius(kit::paint::corner(12.0)).inner_margin(egui::Margin::symmetric(13, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 2.0);
                    ui.horizontal(|ui| {
                        kit::say(ui, name, BODY, SEMIBOLD, t.text);
                        if *last {
                            kit::say(ui, "last used", SMALL, REGULAR, t.muted);
                        }
                    });
                    kit::say(ui, address, SMALL, REGULAR, t.muted);
                    // checked every few seconds while this page shows (`reach`)
                    match reach.get(address).copied().flatten() {
                        Some(true) => kit::say(ui, "online", SMALL, SEMIBOLD, kit::tokens::STATE_GOOD),
                        Some(false) => kit::say(ui, "offline", SMALL, SEMIBOLD, t.danger),
                        None => kit::say(ui, "checking\u{2026}", SMALL, REGULAR, t.muted),
                    };
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(Button::new("Forget").link().small()).clicked() {
                        acts.push(Action::Forget(*at));
                    }
                    if fixing.is_none() && ui.add(Button::new("Connect").primary().small().enabled(!busy)).clicked() {
                        acts.push(Action::Saved(*at));
                    }
                });
            });
            // the server wanted a key: one (or an account) typed again, here
            if let Some((f, press)) = fixing {
                **press = fix_form(ui, f, busy);
            }
        });
    }
    if let Some(e) = error {
        connect::error(ui, e);
    }
    ui.add(Button::new("Add another connection").fill()).clicked()
}

/// Under a saved row: a pill to choose an access key or an account, its
/// fields, why the server said no, and connect or cancel.
fn fix_form(ui: &mut Ui, f: &mut Fix, busy: bool) -> FixPress {
    ui.add_space(6.0);
    ui.spacing_mut().item_spacing.y = 10.0;
    if let Some(e) = &f.error {
        connect::error(ui, e);
    }
    if connect::modes(ui, "fix-modes", &mut f.mode, &["invite key", "account"]) {
        f.error = None;
    }
    let mut enter = false;
    let mut field = |ui: &mut Ui, label: &str, field: Field<'_>| {
        let r = kit::labelled_field(ui, label, field);
        enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    };
    if f.mode == 0 {
        field(ui, "Invite key", Field::new(&mut f.key).password().hint("or the owner's access key").id(Id::unique("fix-key")));
    } else {
        field(ui, "Name", Field::new(&mut f.name).id(Id::unique("fix-name")));
        field(ui, "Password", Field::new(&mut f.password).password().id(Id::unique("fix-password")));
    }
    let ready = !busy && if f.mode == 0 { !f.key.trim().is_empty() } else { !f.name.trim().is_empty() && !f.password.is_empty() };
    let mut press = FixPress::Nothing;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let label = if busy { "Connecting\u{2026}" } else if f.mode == 0 { "Connect" } else { "Sign in" };
        if (ui.add(Button::new(label).primary().small().enabled(ready)).clicked() || enter) && ready {
            press = FixPress::Connect;
        }
        if ui.add(Button::new("Cancel").small()).clicked() {
            press = FixPress::Cancel;
        }
    });
    press
}

/// A count short enough for a button's notch: up to 99, then "99+" (the
/// bell's, and every other count's).
fn compact(n: u64) -> String {
    if n > 99 { "99+".to_string() } else { n.to_string() }
}

/// "Archive all" (everything in the inbox of "my files") or, with
/// `trash`, "empty the trash" (everything in it, deleted for good): the
/// ids are asked for, then done in batches, as the web app does. Gives
/// what to say afterwards.
fn sweep(client: &Client, trash: bool) -> Result<String, String> {
    let say = |e: ClientError| e.to_string();
    let mut request = SearchRequest { scope: if trash { InboxScope::All } else { InboxScope::Inbox }, file_domain: Some(if trash { "trash" } else { "my files" }.to_string()), ids_only: true, limit: 5000, ..SearchRequest::default() };
    let mut ids = Vec::new();
    loop {
        let found = client.search(&request).map_err(say)?.result.ids;
        let short = found.len() < request.limit;
        ids.extend(found);
        if short {
            break;
        }
        request.offset += request.limit;
    }
    let files = format!("{} {}", commas(ids.len() as u64), if ids.len() == 1 { "file" } else { "files" });
    if trash {
        for batch in ids.chunks(500) {
            client.purge(batch).map_err(say)?;
        }
        Ok(format!("emptied the trash: {files} deleted"))
    } else {
        for batch in ids.chunks(2000) {
            client.archive(batch).map_err(say)?;
        }
        Ok(format!("archived {files}"))
    }
}

/// How long a connected server may go unheard before its view goes back
/// to the connection page: long enough for a restart (a deploy takes about
/// 15 s), short enough that a server that is gone is said to be.
/// How long a server is unheard before the overlay says so.
const COVER_AFTER: Duration = Duration::from_secs(4);
/// How long "… is back online" stays.
const BACK_NOTE_FOR: Duration = Duration::from_secs(60);

/// How long a connected server may go unheard before its other address
/// is tried (`switch`), how long between tries, and how often the usual
/// address is tried while on the home network one.
const SWITCH_AFTER: Duration = Duration::from_secs(6);
/// How long the pulse's small question may take before it counts as unanswered.
const PING_WAIT: Duration = Duration::from_secs(5);
const RETRY_OTHER: Duration = Duration::from_secs(8);
const BACK_AFTER: Duration = Duration::from_secs(15);

/// The connection page's words for a server that stopped answering.
fn said(e: &ClientError, server: &str) -> String {
    match e {
        // a server that says only "not found" is some other server, or the other face of a Hyrust
        ClientError::Api { status: 404, message } if message.trim().is_empty() => format!("Something answers at {server}, but it is not what this page connects to (404). Check the address and its port."),
        ClientError::Api { status, message } => format!("{status}: {message}"),
        other => format!("could not reach {server}: {other}"),
    }
}

/// An address that turned out not to be `view`'s: is it the other face
/// of a Hyrust? Then say which, and what to do, in place of a bare 404.
/// (The owner put the booru's address in the management page and was
/// told only "404:", 2026-12-08.)
fn other_face(server: &str, view: View) -> Option<String> {
    match view {
        // the booru answers `/auth/me` at its root (who a guest is, or that a sign-in is wanted)
        View::Hyrust => {
            let booru = Booru::new(server, None).ok()?;
            let is_booru = match booru.me() {
                Ok(_) => true,
                Err(ClientError::Api { status, .. }) => status == 401 || status == 403,
                Err(_) => false,
            };
            is_booru.then(|| format!("{server} is a booru's address, not the management server's. Choose Booru above to connect to it, or give the management address here (the same computer, usually port {}).", config::API_PORT))
        }
        View::Booru => Client::new(server, None).ok()?.version().ok().map(|v| {
            let there = v.booru_port.map_or(format!("usually port {}", config::BOORU_PORT), |port| format!("port {port}"));
            format!("{server} is the management server's address, not the booru's. Choose Hyrust above to connect to it, or give the booru's address here (the same computer, {there}).")
        }),
    }
}

/// Connect to a management API: sign in if a name and password are given,
/// then ask what it is and who this is.
fn connect_hyrust(server: String, sign_in: Option<(String, String)>, mut credential: String, name: Option<String>) -> Result<HyrustSession, String> {
    let fail = |e: ClientError| said(&e, &server);
    let what = if sign_in.is_some() { "account" } else { "key" };
    if let Some((name, password)) = sign_in {
        credential = Client::new(&server, None).map_err(fail)?.login_from(&name, &password, &device()).map_err(fail)?;
    }
    let client = Client::new(&server, Some(&credential)).map_err(fail)?;
    let version = client.version().map_err(|e| match &e {
        ClientError::Api { status: 404, .. } => other_face(&server, View::Hyrust).unwrap_or_else(|| said(&e, &server)),
        _ => said(&e, &server),
    })?;
    let who = client.verify().map_err(fail)?;
    if who.permissions.is_empty() {
        return Err(format!("connected to Hyrust {}, but this {what} has no permissions", version.hyrust_version));
    }
    let stats = client.stats().ok();
    // `useWorkspaceSync`: pages kept in the library when the key may
    // manage them; read only when it may not; not at all if unreadable
    let (pages, sync) = match client.pages() {
        Ok(pages) if who.permissions.contains(&hyrust_api_types::Permission::ManagePages) => (pages, Sync::Synced),
        Ok(pages) => (pages, Sync::ReadOnly),
        Err(_) => (Vec::new(), Sync::Local),
    };
    let session = client.me().is_ok_and(|me| me.kind == "session");
    // the server says where its booru is, so the booru's list has it too:
    // its public address where it was reached by one (a Tailscale sidecar
    // gives the booru a name of its own), else beside on its port
    let booru = version.booru_port.map_or(String::new(), |port| crate::find::booru_beside(&server).unwrap_or_else(|| config::beside(&server, port)));
    // the owner, reaching it from further away: where it is on its own
    // network, as a way in should the usual one fail
    let (local, local_booru, proof_key) = if who.role == hyrust_api_types::Role::Owner { find_local(&server, &client, &credential, version.booru_port) } else { Default::default() };
    let connection = Connection { name: name.unwrap_or_else(|| config::host_of(&server).to_string()), hyrust: server, booru, credential, local, local_booru, proof_key };
    Ok(HyrustSession { client, listed: Some(pages), tabs: Vec::new(), active: 0, connection, version: version.hyrust_version, who: who.name, role: format!("{:?}", who.role).to_lowercase(), session, picture: None, picture_asked: false, stats, rail_menu: None, rail_ask: None, sweeping: false, account: None, live: None, pulse: None, jobs: Arc::new(Vec::new()), jobs_asked: None, stale_jobs: None, stale_stats: None, stale_pages: None, games_changed: false, stories_changed: false, settings: None, down_since: None, via: String::new(), tried_other: None, trying_home: false, resting: false, downloads_open: false, subs_menu: None, note: None, notices: None, reminded: false, sync })
}

/// An answer that the server gave, refusing: another address of the same
/// server would refuse as well.
fn refused(e: &str) -> bool {
    e.starts_with("401") || e.starts_with("403")
}

/// How long a home network address gets to answer: on the same network
/// it answers at once, and away from it there is nothing to wait for.
const LOCAL_WAIT: Duration = Duration::from_secs(3);

/// The server's management API and booru on its own network, when this
/// connection reached it some other way (Tailscale, a domain) and the
/// address proves it holds the server's proof key, and then answers as
/// the same run of it (the same `instance`): with the proof key. Empty when
/// there is none, or it does not answer from where this is.
fn find_local(here: &str, client: &Client, credential: &str, booru_port: Option<u16>) -> (String, String, String) {
    let none = Default::default();
    // already on the home network, or on this computer
    if config::is_this_computer(here) || config::host_of(here).parse::<std::net::IpAddr>().is_ok_and(is_home_network) {
        return none;
    }
    let Ok(said) = client.within(LOCAL_WAIT).local_addresses() else { return none };
    for address in &said.addresses {
        // nothing secret goes there before it has proved what it is
        if !Client::proves(address, &said.proof_key, LOCAL_WAIT) {
            continue;
        }
        let same = Client::new(address, Some(credential)).ok().and_then(|c| c.within(LOCAL_WAIT).local_addresses().ok()).is_some_and(|there| there.instance == said.instance);
        if same {
            return (address.clone(), booru_port.map_or(String::new(), |port| config::beside(address, port)), said.proof_key.clone());
        }
    }
    none
}

/// An address on a home or office network (10/8, 172.16/12, 192.168/16).
fn is_home_network(ip: std::net::IpAddr) -> bool {
    matches!(ip, std::net::IpAddr::V4(v4) if v4.is_private())
}

/// Connect to a booru: sign in if a name and password are given, else
/// with the credential (none is a guest); then its first page of posts.
fn connect_booru(server: String, sign_in: Option<(String, String)>, mut credential: String, name: Option<String>) -> Result<BooruIn, String> {
    let fail = |e: ClientError| said(&e, &server);
    if let Some((name, password)) = sign_in {
        credential = Booru::new(&server, None).map_err(fail)?.login_from(&name, &password, &device()).map_err(fail)?;
    }
    let booru = Booru::new(&server, Some(&credential)).map_err(fail)?;
    let me = booru.me().map_err(|e| match &e {
        ClientError::Api { status: 404, .. } => other_face(&server, View::Booru).unwrap_or_else(|| said(&e, &server)),
        _ => said(&e, &server),
    })?;
    // it answers as a booru does
    booru.posts("", 0).map_err(fail)?;
    let connection = Connection { name: name.unwrap_or_else(|| config::host_of(&server).to_string()), hyrust: String::new(), booru: server, credential, ..Connection::default() };
    Ok(BooruIn { booru, connection, me, via: String::new() })
}
