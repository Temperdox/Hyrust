//! The booru view's pages (`apps/booru/index.html`, in the app's own
//! styling): posts with the search and the tags beside them, favourites,
//! collections, a post's own page, the viewer with its film strip, a
//! person's page with their subscription requests, the account's
//! settings, and the slideshow. One [`Site`] is one booru signed in to;
//! the shell draws the bars around it and asks it what they say.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Context, Id, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{CollectionBody, NewReport, NewSubRequest, ProfilePatch, SubRequestInfo, SubRequestStatus};
use hyrust_client::booru::{Account, Booru, BooruEvent, Collection, Place, Post, PostDetail, Posts, UserPage};

use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD, SMALL};
use crate::kit::tokens::{RADIUS, Tokens};
use crate::kit::{self, Button, Field, MenuItem, MenuSection, paint};
use crate::search::{GAP, commas, size_words};
use crate::suggest::{Sep, Suggest};

/// A page of the booru.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    /// The feed: new posts from the searches the account follows.
    Home,
    Posts,
    Favourites,
    Collections,
    Collection(u64),
    Slideshow,
    Settings,
    Post(u32),
    User(u32),
    /// Someone's game library, as they share it (`shared_games`).
    Games,
    Game(u64),
}

/// A page's id in the server's page access, for the pages it rules over.
pub fn page_id(page: Page) -> Option<&'static str> {
    match page {
        Page::Home => Some("home"),
        Page::Posts | Page::Post(_) => Some("posts"),
        Page::Favourites => Some("favourites"),
        Page::Collections | Page::Collection(_) => Some("collections"),
        Page::Slideshow => Some("slideshow"),
        // the game library's own sharing settings say who sees it
        Page::Settings | Page::User(_) | Page::Games | Page::Game(_) => None,
    }
}

/// The rail's pages, in its order: home and favourites for an account
/// only, as the web's nav.
pub fn rail(signed: bool) -> Vec<Page> {
    let mut pages = Vec::new();
    if signed {
        pages.push(Page::Home);
    }
    pages.push(Page::Posts);
    if signed {
        pages.push(Page::Favourites);
    }
    pages.extend([Page::Collections, Page::Games, Page::Slideshow, Page::Settings]);
    pages
}

/// How the grid is laid out (the web's Layout Settings, `#layout-pop`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GridLayout {
    /// Rows instead of a grid.
    pub list: bool,
    /// The pictures fill their cells, cut to fit; else each shows whole.
    pub crop: bool,
    /// Card size: 0 small, 1 medium, 2 large.
    pub size: usize,
    /// Hover text: 0 short (what the post is), 1 long (and its tags), 2 none.
    pub hover: usize,
    /// Format and length on videos and animations.
    pub ribbons: bool,
    /// The ambient colour (an experiment, `ambient`): the page's grounds
    /// take the hue of the posts on screen. Off unless turned on, and only
    /// while the server has the experiment on.
    pub ambient: bool,
    /// Its strength, 10 to 100 (45 at first).
    pub ambient_strength: u8,
    /// A soft glow of the second colour on screen in the page's corner.
    pub ambient_glow: bool,
    /// What the listings show: 0 everything, 1 art (the files), 2 stories,
    /// 3 games.
    pub kind: usize,
    /// How stories read here, over the look Vellum gives them.
    pub reader: hyrust_api_types::ReaderLook,
}

/// The listing's kinds, as the filter names them and the booru reads them.
const KINDS: [(&str, &str); 4] = [("all", "all"), ("art", "art"), ("stories", "stories"), ("games", "games")];

/// A game or story to open in its own app, asked for from the booru: the
/// shell takes it, shows Nexus or Vellum, and opens it there.
static OPEN_ITEM: std::sync::Mutex<Option<(bool, u64)>> = std::sync::Mutex::new(None);

/// What the booru asked to open: (a story, its id), or (a game, its id).
pub fn take_open_item() -> Option<(bool, u64)> {
    OPEN_ITEM.lock().ok().and_then(|mut o| o.take())
}

impl Default for GridLayout {
    fn default() -> Self {
        Self { list: false, crop: true, size: 1, hover: 1, ribbons: true, ambient: false, ambient_strength: 45, ambient_glow: true, kind: 0, reader: Default::default() }
    }
}

static LAYOUT: std::sync::Mutex<Option<GridLayout>> = std::sync::Mutex::new(None);

/// The layout as it is set, for the app's settings file.
pub fn layout() -> GridLayout {
    LAYOUT.lock().ok().and_then(|l| l.clone()).unwrap_or_default()
}

/// Taken from the app's settings as it starts.
pub fn set_layout(layout: GridLayout) {
    if let Ok(mut kept) = LAYOUT.lock() {
        *kept = Some(layout);
    }
}

/// Whether the booru's changes are being heard.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sync {
    Connecting,
    Live,
    Lost,
}

enum Msg {
    /// Which pages this person may open (none from a server older than that).
    Access(Option<hyrust_api_types::AccessInfo>),
    Listing { serial: u64, page: usize, whole: bool, result: Result<Posts, String> },
    /// A thumbnail, its stream-mode veil, and its main colour (for the
    /// ambient colour).
    Thumb { sha: String, image: Option<egui::ColorImage>, veil: Option<egui::ColorImage>, amb: Option<hyrust_core::colour::ColourSig> },
    /// A post's colour signature worked out here (`want_colours`).
    Colour(String, hyrust_core::colour::ColourSig),
    /// How far the server is with the posts' colours.
    ColourProgress(Option<hyrust_client::booru::ColourProgress>),
    Big { sha: String, full: bool, image: Option<egui::ColorImage> },
    Account(Result<Account, String>),
    Collections(Vec<Collection>),
    Detail(u32, Option<PostDetail>),
    /// A post beside the open one, fetched ahead for [`DetailCache`].
    DetailAhead(u32, Option<PostDetail>),
    /// A post's tags, for the dialog that picks from them.
    PostTags(u32, Option<Vec<String>>),
    /// A post's tags for its hover text or list row.
    TipTags(u32, Option<Vec<String>>),
    Person(Result<UserPage, String>, Vec<SubRequestInfo>),
    Avatar(u32, Option<egui::ColorImage>),
    /// Something asked of the server went through (what to say, and
    /// whether the account and collections are to be read again) or not.
    Done(Result<(String, bool), String>),
    Voted(u32, u64, u64),
    Code(Result<String, String>),
    Event(BooruEvent),
    Lost,
    /// The open post's picture, read whole for Ctrl+C.
    /// A picture chosen for the profile picture, for the cropper.
    ForCrop(Result<(image::RgbaImage, egui::ColorImage), String>),
}

#[derive(Default)]
struct Listing {
    posts: Vec<Post>,
    tags: Vec<(String, u64)>,
    total: u64,
    /// How many pages of it are loaded.
    pages: usize,
    loading: bool,
    error: Option<String>,
    /// "surprise me": the seed of the order.
    surprise: Option<u64>,
}

/// Whether the mouse means to reach the full view's controls. A stir
/// anywhere is not enough: only travel aimed at one of them (each step
/// within a cone of [`Aim::CONE`] degrees of the way to it) counts,
/// and only once it adds up to [`Aim::REACH`] points without a step
/// aimed elsewhere or a pause of [`Aim::LAPSE`] between (the debounce).
/// Being over one, or very near it, counts at once.
#[derive(Default)]
struct Aim {
    travelled: f32,
    last: Option<std::time::Instant>,
}

impl Aim {
    const CONE: f32 = 28.0;
    const REACH: f32 = 70.0;
    const LAPSE: f32 = 0.18;
    const NEAR: f32 = 28.0;

    /// Take this frame's pointer; true when the controls should wake.
    fn feel(&mut self, at: Option<Pos2>, delta: egui::Vec2, targets: &[Rect], now: std::time::Instant) -> bool {
        let Some(at) = at else {
            self.travelled = 0.0;
            return false;
        };
        if targets.iter().any(|r| r.expand(Self::NEAR).contains(at)) {
            self.travelled = 0.0;
            return true;
        }
        if self.last.is_some_and(|t| now.duration_since(t).as_secs_f32() > Self::LAPSE) {
            self.travelled = 0.0;
        }
        let step = delta.length();
        if step < 0.5 {
            return false;
        }
        let from = at - delta;
        let cos = Self::CONE.to_radians().cos();
        let aimed = targets.iter().any(|r| {
            let to = r.clamp(from) - from;
            to.length() > 0.0 && delta.dot(to) / (step * to.length()) >= cos
        });
        if aimed {
            self.travelled += step;
            self.last = Some(now);
        } else {
            self.travelled = 0.0;
        }
        if self.travelled >= Self::REACH {
            self.travelled = 0.0;
            return true;
        }
        false
    }
}

/// The picture shown large: in the viewer and on a post's page.
/// How long a fetched post's details are used without asking again.
const DETAIL_FRESH: Duration = Duration::from_secs(120);
/// How many posts' details are kept.
const DETAIL_KEPT: usize = 32;

/// Posts' details fetched lately, by post, and the ones being fetched.
#[derive(Default)]
struct DetailCache {
    kept: HashMap<u32, (Instant, PostDetail)>,
    asked: HashSet<u32>,
}

impl DetailCache {
    fn fresh(&self, id: u32) -> Option<PostDetail> {
        self.kept.get(&id).filter(|(at, _)| at.elapsed() < DETAIL_FRESH).map(|(_, d)| d.clone())
    }

    fn keep(&mut self, id: u32, detail: PostDetail) {
        self.asked.remove(&id);
        self.kept.insert(id, (Instant::now(), detail));
        // the oldest go first
        while self.kept.len() > DETAIL_KEPT {
            let Some(oldest) = self.kept.iter().min_by_key(|(_, (at, _))| *at).map(|(id, _)| *id) else { break };
            self.kept.remove(&oldest);
        }
    }
}

struct Big {
    sha: String,
    texture: Option<egui::TextureHandle>,
    full: bool,
}

enum Dialog {
    /// A new collection, or one being changed.
    Collection { id: Option<u64>, name: String, description: String, public: bool },
    /// Which collections a post is in.
    AddTo(u32),
    /// A new collection, made from the add-to dialog with the post in it.
    NewWith { post: u32, name: String },
    /// Reporting a post: the tags that are the trouble (`None` while
    /// they are read), and why.
    Report { post: u32, reason: String, tags: Option<Vec<(String, bool)>> },
    /// Putting a post's tags on the blacklist (`blacklistDialog`): its tags
    /// (`None` while they are read) and the ones picked.
    Blacklist { post: u32, tags: Option<Vec<String>>, added: Vec<String> },
    /// A question, and what a yes does.
    Ask(String, Ask),
    Request { site: String, query: String, note: String },
    /// Choosing the part of a picture that becomes the profile picture.
    Crop(Box<Crop>),
}

/// `cropAvatar`: the picture under a circle on a stage of [`Crop::STAGE`]
/// points, dragged into place and zoomed (1 to 5) with the slider or the
/// wheel; what is outside the circle is dimmed. `x`, `y`: where the
/// picture's middle is from the circle's, in stage points.
struct Crop {
    picture: std::sync::Arc<image::RgbaImage>,
    texture: egui::TextureHandle,
    z: f32,
    x: f32,
    y: f32,
}

impl Crop {
    const STAGE: f32 = 320.0;
    /// The circle's share of the stage.
    const RING: f32 = 0.82;
    const OUT: u32 = 256;

    fn size(&self) -> (f32, f32) {
        (self.picture.width() as f32, self.picture.height() as f32)
    }

    /// Stage points per picture pixel at zoom 1: the short side fills the circle.
    fn base(w: f32, h: f32) -> f32 {
        Self::STAGE * Self::RING / w.min(h)
    }

    /// `fit`: never so far that the circle shows past an edge.
    fn fit(&mut self) {
        let (w, h) = self.size();
        let (k, d) = (Self::base(w, h) * self.z, Self::STAGE * Self::RING);
        let (mx, my) = (((w * k - d) / 2.0).max(0.0), ((h * k - d) / 2.0).max(0.0));
        (self.x, self.y) = (self.x.clamp(-mx, mx), self.y.clamp(-my, my));
    }

    /// `setZoom`: about a point of the stage (from its middle), or its middle.
    fn zoom(&mut self, z: f32, about: Option<egui::Vec2>) {
        let z = z.clamp(1.0, 5.0);
        let f = z / self.z;
        match about {
            Some(p) => (self.x, self.y) = (p.x - (p.x - self.x) * f, p.y - (p.y - self.y) * f),
            None => (self.x, self.y) = (self.x * f, self.y * f),
        }
        self.z = z;
        self.fit();
    }

    /// The square of the picture around the circle, in its pixels: left,
    /// top and side.
    fn source(&self) -> (f32, f32, f32) {
        let (w, h) = self.size();
        let k = Self::base(w, h) * self.z;
        let side = Self::STAGE * Self::RING / k;
        (w / 2.0 - self.x / k - side / 2.0, h / 2.0 - self.y / k - side / 2.0, side)
    }

    /// The 256 point PNG of that square.
    fn png(&self) -> Result<Vec<u8>, String> {
        let (left, top, side) = self.source();
        let (w, h) = (self.picture.width(), self.picture.height());
        let side_px = (side.round() as u32).clamp(1, w.min(h));
        let (l, t) = ((left.round().max(0.0) as u32).min(w - side_px), (top.round().max(0.0) as u32).min(h - side_px));
        let square = image::imageops::crop_imm(&*self.picture, l, t, side_px, side_px).to_image();
        let out = image::imageops::resize(&square, Self::OUT, Self::OUT, image::imageops::FilterType::Triangle);
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(out).write_to(&mut png, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        Ok(png.into_inner())
    }
}

/// A chosen picture read for the cropper: whole, and as a texture of at
/// most 2048 on a side.
fn read_for_crop(path: &std::path::Path) -> Result<(image::RgbaImage, egui::ColorImage), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("could not read the picture: {e}"))?;
    let picture = image::load_from_memory(&bytes).map_err(|e| format!("that is not a picture this app reads: {e}"))?;
    let whole = picture.to_rgba8();
    let shown = if whole.width().max(whole.height()) > 2048 { picture.resize(2048, 2048, image::imageops::FilterType::Triangle).to_rgba8() } else { whole.clone() };
    let colour = egui::ColorImage::from_rgba_unmultiplied([shown.width() as usize, shown.height() as usize], shown.as_raw());
    Ok((whole, colour))
}

#[derive(Clone)]
enum Ask {
    DeleteCollection(u64),
    DeleteAvatar,
    TakeBack(u64),
    /// Take a post's report back.
    Unreport(u32),
}

/// What the pages ask for while they are drawn.
enum Do {
    Search,
    More,
    Surprise(bool),
    /// A tag pressed: 0 searches only it, 1 adds it, -1 excludes it.
    Tag(String, i8),
    View(usize),
    Go(Page),
    Favourite(u32, bool),
    Vote(u32, i8),
    PostMenu(Post, Pos2),
    /// A post's picture onto the clipboard, or the whole of one that moves.
    Copy(Post, crate::clip::Take),
    TagMenu(String, Pos2),
    Dialog(Dialog),
    Profile(ProfilePatch, &'static str),
    Blacklist(String),
    Follow(String),
    /// The full view from a post's own page: back in the listing's viewer
    /// when the post is in it, so the strip is there.
    FullFrom(u32),
    /// A post's file in the system's browser.
    Browse(String),
    SignUp,
    /// A collection made public (or private).
    Publish(u64, bool),
    /// A guest asks to sign in: the connect card, on its sign-in tab.
    SignIn,
    /// Someone signed in asks to sign out (the shell asks first).
    SignOut,
    /// A story (true) or game opened in Vellum or Nexus.
    OpenItem(bool, u64),
}

#[derive(Default)]
struct Forms {
    loaded: bool,
    name: String,
    bio: String,
    blacklist: String,
    follows: String,
    old: String,
    new: String,
    for_code: String,
    code: Option<String>,
}

pub struct Site {
    booru: Booru,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    /// There is someone to keep favourites and a profile for.
    someone: bool,
    /// When the followed feed was last looked at, as it was before this
    /// visit to Home marked it seen: what came since is "new" this visit.
    seen_before: u64,
    page: Page,
    back: Vec<Page>,
    suggest: Suggest,
    lines: Suggest,
    query: String,
    serial: u64,
    listing: Listing,
    thumbs: HashMap<String, Option<egui::TextureHandle>>,
    /// Stream mode's blurred copies of the thumbnails, by hash.
    veils: HashMap<String, egui::TextureHandle>,
    /// Stream mode's settings, on the settings page (`#st-*`).
    stream_card: crate::screen::StreamCard,
    /// Someone's game library, as shared with this account.
    games: crate::shared_games::SharedGames,
    /// The game or story that is open.
    item: crate::booru_item::ItemView,
    /// Friends on this booru.
    friends: crate::shared_games::FriendsCard,
    /// Each thumbnail's colour signature worked out here, by hash (for a
    /// server that does not send them), and the ambient colour the posts
    /// on screen give the page.
    ambs: HashMap<String, hyrust_core::colour::ColourSig>,
    ambient: crate::ambient::Ambient,
    /// The server works out the posts' colours (`Posts::colours`); a post
    /// it has not reached yet is worked out here all the same.
    server_colours: bool,
    /// Colours being worked out here, by hash.
    colour_pending: HashSet<String>,
    /// How far the server is with the colours, and when that was asked
    /// (asked again every few seconds while the settings show it).
    colour_progress: (Option<hyrust_client::booru::ColourProgress>, Instant),
    colour_asking: bool,
    stream_suggest: Suggest,
    /// Stream mode's changes as last seen (`stream::epochs`).
    stream_seen: (u64, u64),
    pending: HashSet<String>,
    account: Option<Account>,
    collections: Vec<Collection>,
    detail: Option<(u32, Option<PostDetail>)>,
    /// The tag panel's last full list and its title: kept on screen while
    /// the next one loads, then swapped in one frame, so the panel never
    /// stands empty between posts (the owner, 2026-12-15).
    tags_shown: (String, Vec<(String, u64)>),
    /// Posts' details (their tags) fetched lately, the open post's
    /// neighbours ahead of time, so stepping shows them at once.
    details: DetailCache,
    person: Option<(Result<UserPage, String>, Vec<SubRequestInfo>)>,
    avatars: HashMap<u32, Option<egui::TextureHandle>>,
    /// The viewer: which of the listing's posts is open.
    viewing: Option<usize>,
    /// The open picture over the whole window: only it and the way back.
    full: bool,
    /// The wheel's turn not yet made into a step through the posts.
    wheel: f32,
    big: Option<Big>,
    /// The open moving post (a video or a GIF) playing, by its hash.
    #[cfg(feature = "video")]
    player: Option<(String, Box<crate::video::Player>)>,
    /// A moving post was drawn this frame: else the player stops.
    played: bool,
    /// The full view with nothing over the picture but the "show UI"
    /// button (the "hide UI" button at the top right hides the rest).
    bare: bool,
    /// When the mouse last moved in the full view: its hide/show button
    /// fades out a while after.
    woke: std::time::Instant,
    /// How far the mouse has lately travelled towards the full view's
    /// controls, and when it last did: see [`Aim`].
    aim: Aim,
    /// The full view zoomed (`#viewer` mode `zoom`): the post's hash and
    /// how far, 1 to 12 times the fitted size.
    zoom: Option<(String, f32)>,
    /// The post last open: the grid shows it when it comes back, so
    /// stepping through posts never loses the place.
    reveal: Option<usize>,
    /// Grid size (small, medium, large) and whether thumbnails are cropped.
    layout: GridLayout,
    layout_open: bool,
    /// Where the layout button is: the settings open under it.
    layout_at: Rect,
    /// Posts' tags for the hover text and the list rows: `None` while asked.
    tip_tags: HashMap<u32, Option<Vec<String>>>,
    dialog: Option<Dialog>,
    post_menu: Option<Post>,
    /// The post under the pointer in a listing, for Ctrl+C.
    over: Option<Post>,
    tag_menu: Option<String>,
    notice: Option<(String, bool, Instant)>,
    sync: Sync,
    /// A change was heard: the listing is read again, not more often than every 3 s.
    stale: bool,
    reloaded: Instant,
    /// Posts opened since the server was last told.
    viewed: Vec<u32>,
    told: Instant,
    forms: Forms,
    show: crate::slideshow::Show,
    busy: bool,
    /// Asked of the shell: sign out.
    pub sign_out: bool,
    /// A guest asked to sign up: the connect card, on its sign-up tab.
    pub sign_up: bool,
    /// A guest asked to sign in: the connect card, on its sign-in tab, this
    /// server filled in and kept on the saved list (never "sign out").
    pub sign_in: bool,
    /// Who may open which page, as the server said, and when it was asked.
    pub access: Option<hyrust_api_types::AccessInfo>,
    access_asked: Instant,
    /// The page-access editor (settings): the rules being changed.
    access_draft: Option<hyrust_api_types::AccessRules>,
    /// Kicked or banned while looking (`keptOut`): what the booru said.
    kept_out: Option<String>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Report a post, or ask before taking its report back (`reportPost`).
fn report_or_take_back(post: u32, reported: bool) -> Do {
    if reported {
        Do::Dialog(Dialog::Ask(format!("The staff will no longer be asked to look at post #{post}."), Ask::Unreport(post)))
    } else {
        Do::Dialog(Dialog::Report { post, reason: String::new(), tags: None })
    }
}

/// Tags lower-cased and in order, numbers by their value.
fn sorted_tags(tags: Vec<String>) -> Vec<String> {
    let mut tags: Vec<String> = tags.into_iter().map(|t| t.to_lowercase()).collect();
    tags.sort_by(|a, b| natural(a, b));
    tags.dedup();
    tags
}

/// Order with runs of digits compared as numbers (`localeCompare` with
/// `numeric`).
pub(crate) fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        n.push(c);
                        it.next();
                    }
                    n
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (m, n) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let order = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if order != std::cmp::Ordering::Equal {
                    return order;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

/// The booru's words when this caller is kicked or banned (a 403 that
/// says so), from an error as the client gives it.
fn kept_out_words(error: &str) -> Option<&str> {
    let said = error.strip_prefix("api error 403: ")?;
    (said.starts_with("You have been kicked") || said.starts_with("You are banned")).then_some(said)
}

fn lines_of(text_: &str) -> Vec<String> {
    text_.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect()
}

impl Site {
    pub fn new(booru: Booru, someone: bool, query: String, ctx: &Context) -> Self {
        let stream_suggest = Suggest::booru(booru.clone());
        let show = crate::slideshow::Show::new(booru.clone());
        let (tx, rx) = mpsc::channel();
        let mut site = Self {
            suggest: Suggest::booru(booru.clone()),
            lines: Suggest::booru(booru.clone()),
            games: crate::shared_games::SharedGames::new(booru.clone()),
            item: crate::booru_item::ItemView::new(booru.clone()),
            friends: crate::shared_games::FriendsCard::new(booru.clone()),
            booru,
            tx,
            rx,
            someone,
            seen_before: 0,
            page: Page::Posts,
            back: Vec::new(),
            query,
            serial: 0,
            listing: Listing::default(),
            thumbs: HashMap::new(),
            veils: HashMap::new(),
            stream_card: crate::screen::StreamCard::new(crate::stream::Scope::Booru),
            ambs: HashMap::new(),
            ambient: crate::ambient::Ambient::default(),
            server_colours: false,
            colour_pending: HashSet::new(),
            colour_progress: (None, Instant::now() - Duration::from_secs(60)),
            colour_asking: false,
            stream_suggest,
            stream_seen: crate::stream::Scope::Booru.epochs(),
            pending: HashSet::new(),
            account: None,
            collections: Vec::new(),
            detail: None,
            tags_shown: (String::new(), Vec::new()),
            details: DetailCache::default(),
            person: None,
            avatars: HashMap::new(),
            viewing: None,
            full: false,
            wheel: 0.0,
            big: None,
            #[cfg(feature = "video")]
            player: None,
            played: false,
            bare: false,
            woke: std::time::Instant::now(),
            aim: Aim::default(),
            zoom: None,
            reveal: None,
            layout: layout(),
            layout_open: false,
            kept_out: None,
            sign_up: false,
            sign_in: false,
            access: None,
            access_asked: Instant::now(),
            access_draft: None,
            layout_at: Rect::NOTHING,
            tip_tags: HashMap::new(),
            dialog: None,
            post_menu: None,
            over: None,
            tag_menu: None,
            notice: None,
            sync: Sync::Connecting,
            stale: false,
            reloaded: Instant::now(),
            viewed: Vec::new(),
            told: Instant::now(),
            forms: Forms::default(),
            show,
            busy: false,
            sign_out: false,
        };
        // the booru's changes, heard for as long as this is there
        let (booru, tx, wake) = (site.booru.clone(), site.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            loop {
                let (tx2, wake2) = (tx.clone(), wake.clone());
                let _ = booru.events(move |event| {
                    let heard = tx2.send(Msg::Event(event)).is_ok();
                    wake2.request_repaint();
                    heard
                });
                if tx.send(Msg::Lost).is_err() {
                    return;
                }
                wake.request_repaint();
                std::thread::sleep(Duration::from_secs(5));
            }
        });
        site.read_account(ctx);
        site.read_access(ctx);
        site.fetch(0, false, ctx);
        site
    }

    // ------------------------------------------------------ for the frame
    pub fn page(&self) -> Page {
        self.page
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn title(&self) -> (String, Option<String>) {
        let count = Some(commas(self.listing.total));
        // a picture opened from the grid: its number, at once
        if self.lists()
            && let Some(post) = self.viewing.and_then(|at| self.listing.posts.get(at))
        {
            return (post_name(post.id), None);
        }
        match self.page {
            Page::Home => ("home".to_string(), count),
            Page::Posts => ("posts".to_string(), count),
            Page::Favourites => ("favourites".to_string(), count),
            Page::Collections => ("collections".to_string(), Some(commas(self.collections.len() as u64))),
            Page::Collection(id) => (self.collections.iter().find(|c| c.id == id).map_or("collection".to_string(), |c| c.name.clone()), count),
            Page::Slideshow => ("slideshow".to_string(), None),
            Page::Settings => ("settings".to_string(), None),
            Page::Post(id) => (post_name(id), None),
            Page::User(_) => (self.person.as_ref().and_then(|p| p.0.as_ref().ok()).map_or("person".to_string(), |u| u.name.clone()), None),
            Page::Games | Page::Game(_) => self.games.title(),
        }
    }

    pub fn status(&self) -> String {
        if let Some((words, _, _)) = &self.notice {
            return words.clone();
        }
        let sync = match self.sync {
            Sync::Live => "in sync",
            Sync::Connecting => "connecting",
            Sync::Lost => "out of sync",
        };
        match (&self.listing.error, self.lists()) {
            (Some(e), true) => e.clone(),
            (_, true) => format!("{} of {} posts \u{b7} {sync}", commas(self.listing.posts.len() as u64), commas(self.listing.total)),
            _ => sync.to_string(),
        }
    }

    pub fn busy(&self) -> bool {
        self.listing.loading || self.busy
    }

    pub fn favourites(&self) -> Option<u64> {
        self.account.as_ref().map(|a| a.favourites.len() as u64)
    }

    /// The name on the account pill, if there is an account.
    /// The account's role, when the booru said whose this is.
    pub fn my_role(&self) -> Option<String> {
        self.account.as_ref().and_then(|a| a.user.as_ref()).map(|u| u.role.clone()).filter(|r| !r.is_empty())
    }

    pub fn who(&self) -> Option<String> {
        self.account.as_ref().and_then(|a| a.user.as_ref()).map(|u| u.name.clone())
    }

    /// The signed-in person's picture, for the user card (asked for the
    /// first time it is wanted; none while it comes, or if they have none).
    pub fn my_picture(&mut self, ctx: &Context) -> Option<egui::TextureHandle> {
        let id = self.account.as_ref().and_then(|a| a.user.as_ref()).map(|u| u.id)?;
        self.want_avatar(id, ctx);
        self.avatars.get(&id).cloned().flatten()
    }

    pub fn open_account_menu(&self, ctx: &Context, at: Pos2) {
        kit::open_menu(ctx, Id::unique("site-account-menu"), at);
    }

    /// Whether this page lists posts.
    fn lists(&self) -> bool {
        matches!(self.page, Page::Home | Page::Posts | Page::Favourites | Page::Collection(_))
    }

    /// Whether someone is signed in (not a guest, not the owner's key).
    /// Whether someone's game library is shared with this account (as
    /// last asked; asked again now and then).
    pub fn games_shared(&mut self, ctx: &Context) -> bool {
        self.games.shared(ctx)
    }

    /// The libraries games can be added to.
    pub fn set_game_targets(&mut self, targets: Vec<crate::shared_games::Target>) {
        self.games.set_targets(targets);
    }

    /// The management API of this booru's server: what plays its games.
    pub fn set_manager(&mut self, address: &str, credential: &str, open: Option<&hyrust_client::Client>) {
        self.item.set_manager(address, credential, open);
    }

    pub fn signed(&self) -> bool {
        self.account.as_ref().is_some_and(|a| a.user.is_some())
    }

    /// Show another tab's page with its search, from the start.
    pub fn open_tab(&mut self, page: Page, query: String, ctx: &Context) {
        self.query = query;
        self.back.clear();
        self.listing = Listing::default();
        self.enter(page, ctx);
    }

    pub fn go(&mut self, page: Page, ctx: &Context) {
        if page == self.page && self.viewing.is_none() {
            return;
        }
        self.back.push(self.page);
        self.back.truncate(40);
        self.enter(page, ctx);
    }

    fn enter(&mut self, page: Page, ctx: &Context) {
        let listed = self.lists();
        (self.page, self.viewing, self.full) = (page, None, false);
        self.show.stop();
        match page {
            Page::Home | Page::Posts | Page::Favourites | Page::Collection(_) => {
                // the feed looked at: what is new now is not new next time
                if page == Page::Home && self.signed() {
                    self.seen_before = self.account.as_ref().map_or(0, |a| a.profile.follows_seen_ms);
                    let seen = now_ms();
                    self.run(ctx, move |b| {
                        let _ = b.set_profile(&ProfilePatch { follows_seen_ms: Some(seen), ..ProfilePatch::default() });
                        Msg::Account(b.account().map_err(|e| e.to_string()))
                    });
                }
                if !listed || self.listing.posts.is_empty() || page != *self.back.last().unwrap_or(&page) {
                    self.listing = Listing::default();
                    self.fetch(0, false, ctx);
                }
            }
            Page::Collections => self.read_collections(ctx),
            Page::Post(id) => {
                self.detail = Some((id, None));
                self.viewed.push(id);
                self.run(ctx, move |b| Msg::Detail(id, b.post(id).ok().flatten()));
            }
            Page::User(id) => {
                self.person = None;
                self.run(ctx, move |b| {
                    let person = b.user(id).map_err(|e| e.to_string());
                    let mine = person.as_ref().is_ok_and(|p| p.is_me);
                    Msg::Person(person, if mine { b.requests().unwrap_or_default() } else { Vec::new() })
                });
                self.want_avatar(id, ctx);
            }
            Page::Settings => self.forms.loaded = false,
            Page::Slideshow => self.read_collections(ctx),
            Page::Games => self.games.search(ctx),
            Page::Game(id) => self.games.open(ctx, id),
        }
    }

    // ------------------------------------------------------------ the work
    fn run(&self, ctx: &Context, work: impl FnOnce(&Booru) -> Msg + Send + 'static) {
        let (booru, tx, wake) = (self.booru.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&booru));
            wake.request_repaint();
        });
    }

    /// A kick or a ban said in an answer: the page that says so, at once.
    fn keep_out(&mut self, error: &str) {
        if let Some(said) = kept_out_words(error) {
            self.kept_out = Some(said.to_string());
            #[cfg(feature = "video")]
            {
                self.player = None;
            }
            self.show.stop();
        }
    }

    /// Something done on the server, said in the status bar when it ends.
    fn act(&mut self, ctx: &Context, again: bool, work: impl FnOnce(&Booru) -> Result<String, String> + Send + 'static) {
        self.busy = true;
        self.run(ctx, move |b| Msg::Done(work(b).map(|said| (said, again))));
    }

    fn say(&mut self, words: impl Into<String>, failed: bool) {
        self.notice = Some((words.into(), failed, Instant::now()));
    }

    fn read_account(&self, ctx: &Context) {
        if self.someone {
            self.run(ctx, |b| Msg::Account(b.account().map_err(|e| e.to_string())));
        }
    }

    fn read_access(&mut self, ctx: &Context) {
        self.access_asked = Instant::now();
        self.run(ctx, |b| Msg::Access(b.access().ok()));
    }

    /// Whether this person may open a page, by its id ("devices",
    /// "experiments", "slideshow"...). From a server that does not say, as
    /// it was: everything but devices and experiments, which take staff.
    pub fn may_open(&self, id: &str, staff: bool) -> bool {
        match &self.access {
            Some(a) => a.open.iter().any(|p| p == id) || !a.rules.pages.iter().any(|p| p.page == id),
            None => staff || !matches!(id, "devices" | "experiments"),
        }
    }

    fn read_collections(&self, ctx: &Context) {
        self.run(ctx, |b| {
            let mut all = b.collections(true).unwrap_or_default();
            for c in b.collections(false).unwrap_or_default() {
                if !all.iter().any(|mine| mine.id == c.id) {
                    all.push(c);
                }
            }
            Msg::Collections(all)
        });
    }

    fn place(&self) -> Place {
        match self.page {
            Page::Home => Place::Feed,
            Page::Favourites => Place::Favourites,
            Page::Collection(id) => Place::Collection(id),
            _ => Place::All,
        }
    }

    /// Ask for a page of the listing; `whole` reads every loaded page
    /// again (at most 12), after a change was heard.
    fn fetch(&mut self, page: usize, whole: bool, ctx: &Context) {
        if self.listing.loading && !whole && page > 0 {
            return;
        }
        if page == 0 && !whole {
            self.serial += 1;
        }
        (self.listing.loading, self.listing.error) = (true, None);
        let (serial, query, place, surprise) = (self.serial, self.query.trim().to_string(), self.place(), self.listing.surprise);
        let kind = KINDS[self.layout.kind.min(KINDS.len() - 1)].1;
        let pages = if whole { self.listing.pages.clamp(1, 12) } else { 1 };
        self.run(ctx, move |b| {
            let mut all: Option<Posts> = None;
            let mut result = Ok(());
            for p in page..page + pages {
                match b.listing(&query, p, place, surprise, kind) {
                    Ok(got) => match &mut all {
                        Some(all) => all.posts.extend(got.posts),
                        None => all = Some(got),
                    },
                    Err(e) => {
                        result = Err(e.to_string());
                        break;
                    }
                }
            }
            // hiding not settled yet: wait for it (a while), so nothing hidden shows early
            let since = std::time::Instant::now();
            while !crate::stream::Scope::Booru.hide_ready() && since.elapsed() < std::time::Duration::from_secs(15) {
                std::thread::sleep(std::time::Duration::from_millis(60));
            }
            Msg::Listing { serial, page: if whole { pages - 1 } else { page }, whole, result: result.and_then(|()| all.ok_or_else(|| "nothing came".to_string())) }
        });
    }

    /// Thumbnails asked for sixteen at a time (see `Search::want`).
    fn want_thumbs(&mut self, shas: &[&str], ctx: &Context) {
        for sha in shas {
            if self.pending.len() >= 16 {
                break;
            }
            if self.thumbs.contains_key(*sha) || !self.pending.insert(sha.to_string()) {
                continue;
            }
            let sha = sha.to_string();
            self.run(ctx, move |b| {
                let image = b.thumbnail(&sha).ok().and_then(|bytes| crate::search::decode(&bytes));
                let veil = image.as_ref().map(|i| crate::stream::Scope::Booru.veil(i));
                let amb = None;
                Msg::Thumb { sha, image, veil, amb }
            });
        }
    }

    /// The colours of posts in sight that came without one (a server that
    /// does not work them out, or has not reached them yet), worked out
    /// here from their thumbnails, eight at a time.
    fn want_colours(&mut self, shas: Vec<String>, ctx: &Context) {
        for sha in shas {
            if self.colour_pending.len() >= 8 {
                break;
            }
            if self.ambs.contains_key(&sha) || !self.colour_pending.insert(sha.clone()) {
                continue;
            }
            self.run(ctx, move |b| {
                let image = b.thumbnail(&sha).ok().and_then(|bytes| crate::search::decode(&bytes));
                Msg::Colour(sha, image.as_ref().map(crate::ambient::sample).unwrap_or_default())
            });
        }
    }

    fn want_avatar(&mut self, user: u32, ctx: &Context) {
        if self.avatars.contains_key(&user) {
            return;
        }
        self.avatars.insert(user, None);
        self.run(ctx, move |b| Msg::Avatar(user, b.avatar(user).ok().and_then(|bytes| crate::search::decode(&bytes))));
    }

    /// The large picture of `post`: its preview first where the file is
    /// big, then the file. A video shows its preview only.
    fn want_big(&mut self, post: &Post, ctx: &Context) {
        if self.big.as_ref().is_some_and(|b| b.sha == post.sha256) {
            return;
        }
        self.big = Some(Big { sha: post.sha256.clone(), texture: None, full: false });
        let (sha, still, large) = (post.sha256.clone(), !post.is_video(), post.size >= 768 * 1024);
        let most = ctx.input(|i| i.max_texture_side as u32).min(4096);
        self.run(ctx, move |b| {
            // the booru keeps no preview of a video: its thumbnail stands in
            // until the player's first frame
            let bytes = if !still { b.thumbnail(&sha) } else if large { b.preview(&sha) } else { b.file(&sha) };
            let image = bytes.ok().and_then(|bytes| crate::viewer::decode_full(&bytes, most).ok()).and_then(|f| f.into_iter().next()).map(|f| f.0);
            Msg::Big { sha, full: still && !large, image }
        });
        if still && large {
            let sha = post.sha256.clone();
            self.run(ctx, move |b| {
                let image = b.file(&sha).ok().and_then(|bytes| crate::viewer::decode_full(&bytes, most).ok()).and_then(|f| f.into_iter().next()).map(|f| f.0);
                Msg::Big { sha, full: true, image }
            });
        }
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Listing { serial, page, whole, result } => {
                    if serial != self.serial {
                        continue;
                    }
                    self.listing.loading = false;
                    match result {
                        Ok(mut got) => {
                            got.posts.retain(|p| !crate::stream::Scope::Booru.hidden(p.id));
                            self.server_colours = got.colours;
                            if page == 0 || whole {
                                // the post open in the viewer stays open: new
                                // downloads at the top move it along the list,
                                // so it is found again by its id (and kept in
                                // its place if the new list has lost it)
                                let open = self.viewing.and_then(|at| self.listing.posts.get(at).map(|p| (at, p.clone())));
                                let reveal = self.reveal.and_then(|at| self.listing.posts.get(at).map(|p| p.id));
                                (self.listing.posts, self.listing.tags) = (got.posts, got.tags);
                                if let Some((at, post)) = open {
                                    let now = match self.listing.posts.iter().position(|p| p.id == post.id) {
                                        Some(i) => i,
                                        None => {
                                            let i = at.min(self.listing.posts.len());
                                            self.listing.posts.insert(i, post);
                                            i
                                        }
                                    };
                                    self.viewing = Some(now);
                                }
                                if let Some(id) = reveal {
                                    self.reveal = self.listing.posts.iter().position(|p| p.id == id);
                                }
                            } else {
                                self.listing.posts.extend(got.posts);
                            }
                            (self.listing.total, self.listing.pages) = (got.total, page + 1);
                        }
                        Err(e) => {
                            self.keep_out(&e);
                            self.listing.error = Some(e);
                        }
                    }
                }
                Msg::ColourProgress(p) => (self.colour_progress, self.colour_asking) = ((p, Instant::now()), false),
                Msg::Colour(sha, sig) => {
                    self.colour_pending.remove(&sha);
                    self.ambs.insert(sha, sig);
                }
                Msg::Thumb { sha, image, veil, amb } => {
                    self.pending.remove(&sha);
                    if let Some(amb) = amb {
                        self.ambs.insert(sha.clone(), amb);
                    }
                    if let Some(veil) = veil {
                        self.veils.insert(sha.clone(), ctx.load_texture(format!("post-veil-{sha}"), veil, egui::TextureOptions::LINEAR));
                    }
                    let texture = image.map(|image| ctx.load_texture(format!("post-{sha}"), image, egui::TextureOptions::LINEAR));
                    self.thumbs.insert(sha, texture);
                }
                Msg::Big { sha, full, image } => {
                    if let Some(big) = self.big.as_mut().filter(|b| b.sha == sha && (full || !b.full))
                        && let Some(image) = image
                    {
                        (big.texture, big.full) = (Some(ctx.load_texture("post-large", image, egui::TextureOptions::LINEAR)), full);
                    }
                }
                Msg::Account(Ok(account)) => {
                    let first = self.account.is_none();
                    // a key is someone when the server ties it to an account
                    self.someone = account.user.is_some();
                    let follows = account.user.is_some() && !account.profile.follows.is_empty();
                    self.account = Some(account);
                    if first && follows && self.page == Page::Posts && self.viewing.is_none() && self.query.trim().is_empty() && self.back.is_empty() {
                        self.enter(Page::Home, ctx);
                    }
                }
                Msg::Account(Err(_)) => {}
                Msg::Collections(all) => self.collections = all,
                Msg::Access(a) => {
                    if self.access_draft.is_none() {
                        self.access_draft = a.as_ref().filter(|a| a.may_edit).map(|a| a.rules.clone());
                    }
                    self.access = a;
                }
                Msg::Detail(id, detail) => {
                    self.details.asked.remove(&id);
                    if let Some(d) = &detail {
                        self.details.keep(id, d.clone());
                    }
                    if self.detail.as_ref().is_some_and(|d| d.0 == id) {
                        match detail {
                            Some(d) => self.detail = Some((id, Some(d))),
                            None => self.say("that post is not there any more", true),
                        }
                    }
                }
                Msg::DetailAhead(id, detail) => match detail {
                    Some(d) => {
                        // stepped onto it while it came: shown now
                        if self.detail.as_ref().is_some_and(|(open, got)| *open == id && got.is_none()) {
                            self.detail = Some((id, Some(d.clone())));
                        }
                        self.details.keep(id, d);
                    }
                    None => {
                        self.details.asked.remove(&id);
                        // stepped onto it and it did not come: asked as the open post
                        if self.detail.as_ref().is_some_and(|(open, got)| *open == id && got.is_none()) {
                            self.details.asked.insert(id);
                            self.run(ctx, move |b| Msg::Detail(id, b.post(id).ok().flatten()));
                        }
                    }
                },
                Msg::PostTags(id, tags) => match (&mut self.dialog, tags) {
                    (Some(Dialog::Report { post, tags: slot, .. }), Some(got)) if *post == id => *slot = Some(got.into_iter().map(|t| (t, false)).collect()),
                    (Some(Dialog::Blacklist { post, tags: slot, .. }), Some(got)) if *post == id => *slot = Some(got),
                    (Some(Dialog::Report { post, .. } | Dialog::Blacklist { post, .. }), None) if *post == id => {
                        self.dialog = None;
                        self.say("the post's tags could not be read", true);
                    }
                    _ => {}
                },
                Msg::TipTags(id, tags) => match tags {
                    Some(tags) => {
                        self.tip_tags.insert(id, Some(tags));
                    }
                    // asked again the next time
                    None => {
                        self.tip_tags.remove(&id);
                    }
                },
                Msg::Person(person, requests) => self.person = Some((person, requests)),
                Msg::ForCrop(result) => match result {
                    Ok((picture, shown)) => {
                        let texture = ctx.load_texture("avatar-crop", shown, egui::TextureOptions::LINEAR);
                        self.dialog = Some(Dialog::Crop(Box::new(Crop { picture: std::sync::Arc::new(picture), texture, z: 1.0, x: 0.0, y: 0.0 })));
                    }
                    Err(e) => self.say(format!("that picture could not be used: {e}"), true),
                },
                Msg::Avatar(user, image) => {
                    self.avatars.insert(user, image.map(|image| ctx.load_texture(format!("avatar-{user}"), image, egui::TextureOptions::LINEAR)));
                }
                Msg::Done(result) => {
                    self.busy = false;
                    match result {
                        Ok((said, again)) => {
                            if !said.is_empty() {
                                self.say(said, false);
                            }
                            if again {
                                self.read_account(ctx);
                                self.read_collections(ctx);
                                if let Page::User(id) = self.page {
                                    self.avatars.remove(&id);
                                    self.back.pop();
                                    self.enter(Page::User(id), ctx);
                                }
                            }
                        }
                        Err(e) => {
                            self.keep_out(&e);
                            self.say(e, true);
                        }
                    }
                }
                Msg::Voted(post, up, down) => {
                    for p in self.listing.posts.iter_mut().filter(|p| p.id == post) {
                        (p.up, p.down) = (up, down);
                    }
                    if let Some((_, Some(d))) = self.detail.as_mut().filter(|d| d.0 == post) {
                        (d.post.up, d.post.down) = (up, down);
                    }
                    if let Some((_, d)) = self.details.kept.get_mut(&post) {
                        (d.post.up, d.post.down) = (up, down);
                    }
                    self.read_account(ctx);
                }
                Msg::Code(Ok(code)) => {
                    self.busy = false;
                    self.forms.code = Some(code);
                    self.forms.for_code.clear();
                    self.read_account(ctx);
                }
                Msg::Code(Err(e)) => {
                    self.busy = false;
                    self.say(e, true);
                }
                Msg::Event(BooruEvent::Hello | BooruEvent::Alive) => self.sync = Sync::Live,
                Msg::Event(_) => (self.sync, self.stale) = (Sync::Live, true),
                Msg::Lost => self.sync = Sync::Lost,
            }
        }
        // a change was heard: what is listed is read again, at most every 3 s
        if self.stale && self.lists() && !self.listing.loading && self.reloaded.elapsed() >= Duration::from_secs(3) && self.listing.surprise.is_none() {
            (self.stale, self.reloaded) = (false, Instant::now());
            self.fetch(0, true, ctx);
        } else if self.stale {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        // the posts opened are told to the server, every 4 s
        if !self.viewed.is_empty() && self.someone && self.told.elapsed() >= Duration::from_secs(4) {
            let ids = std::mem::take(&mut self.viewed);
            self.told = Instant::now();
            self.run(ctx, move |b| {
                let _ = b.views(&ids);
                Msg::Done(Ok((String::new(), false)))
            });
        }
        if self.notice.as_ref().is_some_and(|n| n.2.elapsed() > Duration::from_secs(6)) {
            self.notice = None;
        }
    }

    fn apply(&mut self, what: Do, ctx: &Context) {
        match what {
            Do::OpenItem(story, id) => {
                if let Ok(mut o) = OPEN_ITEM.lock() {
                    *o = Some((story, id));
                }
                ctx.request_repaint();
            }
            Do::Search => {
                self.listing.surprise = None;
                if !self.lists() || self.page == Page::Home && !self.query.trim().is_empty() {
                    self.go(Page::Posts, ctx);
                }
                self.viewing = None;
                self.fetch(0, false, ctx);
            }
            Do::More => self.fetch(self.listing.pages, false, ctx),
            Do::Surprise(on) => {
                self.listing.surprise = on.then(|| now_ms() % 1_000_000_007);
                self.fetch(0, false, ctx);
            }
            Do::Tag(tag, how) => {
                let tag = tag.replace(' ', "_");
                self.query = match how {
                    0 => tag,
                    1 => format!("{} {tag}", self.query.trim()).trim().to_string(),
                    _ => format!("{} -{tag}", self.query.trim()).trim().to_string(),
                };
                self.apply(Do::Search, ctx);
            }
            Do::View(at) => {
                if let Some(post) = self.listing.posts.get(at).cloned() {
                    self.viewing = Some(at);
                    self.reveal = Some(at);
                    self.viewed.push(post.id);
                    self.want_big(&post, ctx);
                    // its own tags, for the list beside it: kept ones at once
                    if self.detail.as_ref().is_none_or(|d| d.0 != post.id) {
                        let id = post.id;
                        match self.details.fresh(id) {
                            Some(d) => self.detail = Some((id, Some(d))),
                            None => {
                                self.detail = Some((id, None));
                                // fetched ahead and on its way: that answer is taken
                                if self.details.asked.insert(id) {
                                    self.run(ctx, move |b| Msg::Detail(id, b.post(id).ok().flatten()));
                                }
                            }
                        }
                    }
                    // the posts either side, ahead of stepping to them
                    for near in [at.checked_sub(1), Some(at + 1)].into_iter().flatten() {
                        let Some(id) = self.listing.posts.get(near).map(|p| p.id) else { continue };
                        if self.details.fresh(id).is_none() && self.details.asked.insert(id) {
                            self.run(ctx, move |b| Msg::DetailAhead(id, b.post(id).ok().flatten()));
                        }
                    }
                }
            }
            Do::Go(page) => self.go(page, ctx),
            Do::Favourite(post, on) => {
                if let Some(a) = &mut self.account {
                    a.favourites.retain(|id| *id != post);
                    if on {
                        a.favourites.push(post);
                    }
                }
                self.act(ctx, false, move |b| b.favourite(post, on).map(|()| String::new()).map_err(|e| e.to_string()));
            }
            Do::Vote(post, vote) => self.run(ctx, move |b| match b.vote(post, vote) {
                Ok((up, down)) => Msg::Voted(post, up, down),
                Err(e) => Msg::Done(Err(e.to_string())),
            }),
            Do::Copy(post, take) => self.copy_post(&post, take, ctx),
            Do::PostMenu(post, at) => {
                self.post_menu = Some(post);
                kit::open_menu(ctx, Id::unique("site-post-menu"), at);
            }
            Do::TagMenu(tag, at) => {
                self.tag_menu = Some(tag);
                kit::open_menu(ctx, Id::unique("site-tag-menu"), at);
            }
            Do::Dialog(mut dialog) => {
                if let Dialog::Report { post, tags: None, .. } | Dialog::Blacklist { post, tags: None, .. } = &dialog {
                    let id = *post;
                    // the open post's tags are already here
                    let known: Option<Vec<String>> = self.detail.as_ref().filter(|d| d.0 == id).and_then(|d| d.1.as_ref()).map(|d| d.tags.keys().cloned().collect());
                    match (known, &mut dialog) {
                        (Some(got), Dialog::Report { tags, .. }) => *tags = Some(sorted_tags(got).into_iter().map(|t| (t, false)).collect()),
                        (Some(got), Dialog::Blacklist { tags, .. }) => *tags = Some(sorted_tags(got)),
                        _ => self.run(ctx, move |b| Msg::PostTags(id, b.post(id).ok().flatten().map(|d| sorted_tags(d.tags.into_keys().collect())))),
                    }
                }
                self.dialog = Some(dialog);
            }
            Do::Browse(sha) => ctx.open_url(egui::OpenUrl::new_tab(format!("{}/files/f{sha}", self.booru.server().trim_end_matches('/')))),
            Do::SignIn => self.sign_in = true,
            Do::SignOut => self.sign_out = true,
            Do::SignUp => self.sign_up = true,
            Do::Publish(id, public) => {
                let body = CollectionBody { name: None, description: None, public: Some(public) };
                let said = if public { "the collection is public" } else { "the collection is private" };
                self.act(ctx, true, move |b| b.update_collection(id, &body).map(|_| said.to_string()).map_err(|e| e.to_string()));
            }
            Do::FullFrom(id) => {
                let list = self.back.last().copied().filter(|p| matches!(p, Page::Posts | Page::Favourites | Page::Collection(_)));
                match (list, self.listing.posts.iter().position(|p| p.id == id)) {
                    (Some(list), Some(at)) => {
                        self.back.pop();
                        (self.page, self.viewing, self.reveal, self.full) = (list, Some(at), Some(at), true);
                    }
                    _ => self.full = true,
                }
            }
            Do::Profile(patch, said) => self.act(ctx, true, move |b| b.set_profile(&patch).map(|_| said.to_string()).map_err(|e| e.to_string())),
            Do::Blacklist(tag) => {
                if let Some(a) = &self.account {
                    let mut list = a.profile.blacklist.clone();
                    // tags are kept lowercase, as the server keeps them
                    let tag = tag.trim().to_lowercase();
                    let matches = |t: &str| t == tag;
                    let said = if list.iter().any(|t| matches(t)) {
                        list.retain(|t| !matches(t));
                        "taken off your blacklist"
                    } else {
                        list.push(tag);
                        "blacklisted: posts with it are left out"
                    };
                    self.apply(Do::Profile(ProfilePatch { blacklist: Some(list), ..ProfilePatch::default() }, said), ctx);
                    self.stale = true;
                }
            }
            Do::Follow(tag) => {
                if let Some(a) = &self.account {
                    let mut list = a.profile.follows.clone();
                    // tags are kept lowercase, as the server keeps them
                    let tag = tag.trim().to_lowercase();
                    let matches = |t: &str| t == tag;
                    let said = if list.iter().any(|t| matches(t)) {
                        list.retain(|t| !matches(t));
                        "no longer followed"
                    } else {
                        list.push(tag);
                        "followed"
                    };
                    self.apply(Do::Profile(ProfilePatch { follows: Some(list), ..ProfilePatch::default() }, said), ctx);
                }
            }
        }
    }

    // ------------------------------------------------------------ the page
    /// The post open now: in the viewer, the full view or its own page.
    fn open_post(&self) -> Option<Post> {
        if let Some(at) = self.viewing.filter(|_| self.lists()) {
            return self.listing.posts.get(at).cloned();
        }
        match self.page {
            Page::Post(id) => self.detail.as_ref().filter(|d| d.0 == id).and_then(|d| d.1.as_ref()).map(|d| d.post.clone()),
            _ => None,
        }
    }

    /// The post is the one playing.
    fn plays(&self, post: &Post) -> bool {
        #[cfg(feature = "video")]
        return self.player.as_ref().is_some_and(|p| p.0 == post.sha256);
        #[cfg(not(feature = "video"))]
        {
            let _ = post;
            false
        }
    }

    /// A post's picture onto the clipboard, or of one playing the frame on
    /// show, or the whole of it.
    fn copy_post(&self, post: &Post, take: crate::clip::Take, ctx: &Context) {
        #[cfg(feature = "video")]
        let frame = self.player.as_ref().filter(|p| p.0 == post.sha256).and_then(|p| p.1.frame());
        #[cfg(not(feature = "video"))]
        let frame: Option<egui::ColorImage> = None;
        crate::clip::post(ctx, &self.booru, post, take, frame);
    }

    /// The booru is out of sight: nothing of it plays.
    pub fn hidden(&mut self) {
        #[cfg(feature = "video")]
        {
            self.player = None;
        }
    }

    /// The open post's picture for this frame. A moving post (a video, or
    /// a GIF: FFmpeg reads both) plays from the booru as it is read, its
    /// preview picture showing until the first frame comes; a still is
    /// the picture fetched for it, its thumbnail until then.
    fn picture(&mut self, post: &Post, ctx: &Context) -> Option<egui::TextureHandle> {
        if crate::stream::Scope::Booru.blurred(post.id) {
            let wanted = [post.sha256.as_str()];
            self.want_thumbs(&wanted, ctx);
            return self.veils.get(&post.sha256).cloned();
        }
        self.want_big(post, ctx);
        #[cfg(feature = "video")]
        if post.is_moving() {
            self.played = true;
            if self.player.as_ref().is_none_or(|p| p.0 != post.sha256) {
                let (booru, sha) = (self.booru.clone(), post.sha256.clone());
                let open: crate::video::Opener = std::sync::Arc::new(move |at| booru.file_from(&sha, at).map_err(std::io::Error::other));
                let name = format!("{}.{}", post.sha256, post.extension.trim_start_matches('.'));
                // made for the whole window, so the full view is sharp too
                let screen = ctx.content_rect().size() * ctx.pixels_per_point();
                let player = crate::video::Player::stream(open, post.size, name, None, [screen.x as u32, screen.y as u32], ctx);
                self.player = Some((post.sha256.clone(), Box::new(player)));
            }
            if let Some(texture) = self.player.as_mut().and_then(|p| p.1.texture(ctx).cloned()) {
                return Some(texture);
            }
        }
        self.big.as_ref().filter(|b| b.sha == post.sha256).and_then(|b| b.texture.clone()).or_else(|| self.thumb(post).flatten())
    }

    /// A post's thumbnail as stream mode shows it: its veil while it is
    /// blurred. `None`: not fetched yet; `Some(None)`: there is none.
    fn thumb(&self, post: &Post) -> Option<Option<egui::TextureHandle>> {
        let got = self.thumbs.get(&post.sha256)?;
        if crate::stream::Scope::Booru.blurred(post.id) {
            return Some(self.veils.get(&post.sha256).cloned());
        }
        Some(got.clone())
    }

    /// Ask for posts' tags (a few at a time) for the hover text and the
    /// list rows.
    fn want_tip_tags(&mut self, ids: &[u32], ctx: &Context) {
        let mut asking = self.tip_tags.values().filter(|t| t.is_none()).count();
        for &id in ids {
            if asking >= 4 {
                break;
            }
            if self.tip_tags.contains_key(&id) {
                continue;
            }
            self.tip_tags.insert(id, None);
            asking += 1;
            self.run(ctx, move |b| Msg::TipTags(id, b.post(id).ok().flatten().map(|d| d.tags.into_keys().collect())));
        }
    }

    /// `#layout-pop`: the layout settings, under their button.
    fn layout_pop(&mut self, ctx: &Context, t: &Tokens) {
        if !self.layout_open {
            return;
        }
        let before = self.layout.clone();
        let at = pos2(self.layout_at.right() - 300.0, self.layout_at.bottom() + 8.0);
        let shown = egui::Area::new(Id::unique("site-layout-pop")).order(egui::Order::Foreground).fixed_pos(at).show(ctx, |ui| {
            kit::card(ui, 14.0, |ui| {
                ui.set_width(272.0);
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.horizontal(|ui| {
                    kit::say(ui, "Layout Settings", 13.5, BOLD, t.text);
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let close = ui.add(Button::new("\u{2715}").small().link());
                        kit::tooltip(ui, &close, "close");
                        if close.clicked() {
                            self.layout_open = false;
                        }
                    });
                });
                let row = |ui: &mut Ui, label: &str, body: &mut dyn FnMut(&mut Ui)| {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(104.0, 22.0), Sense::hover());
                        ui.painter().galley(pos2(r.left(), r.center().y - 8.0), text::line(ui.ctx(), label, 12.5, SEMIBOLD, t.text, text::NORMAL), t.text);
                        body(ui);
                    });
                };
                let mut view = usize::from(self.layout.list);
                row(ui, "View", &mut |ui| {
                    if kit::segmented(ui, "site-lay-view", &mut view, &["Grid", "List"]) {
                        self.layout.list = view == 1;
                    }
                });
                let mut crop = usize::from(!self.layout.crop);
                row(ui, "Image Crop", &mut |ui| {
                    if kit::segmented(ui, "site-lay-crop", &mut crop, &["Crop", "Full"]) {
                        self.layout.crop = crop == 0;
                    }
                });
                let mut size = self.layout.size;
                row(ui, "Card Size", &mut |ui| {
                    if kit::segmented(ui, "site-lay-size", &mut size, &["Small", "Medium", "Large"]) {
                        self.layout.size = size;
                    }
                });
                let mut hover = self.layout.hover;
                row(ui, "Hover Text", &mut |ui| {
                    if kit::segmented(ui, "site-lay-hover", &mut hover, &["Short", "Long", "None"]) {
                        self.layout.hover = hover;
                    }
                });
                let mut ribbons = self.layout.ribbons;
                row(ui, "Corner Ribbons", &mut |ui| {
                    let r = crate::kit::booru::switch(ui, &mut ribbons);
                    kit::tooltip(ui, &r, "format and length on videos and animations");
                });
                self.layout.ribbons = ribbons;
            });
        });
        // a press outside closes it
        let pressed_outside = ctx.input(|i| i.pointer.any_pressed()) && !ctx.pointer_interact_pos().is_some_and(|p| shown.response.rect.contains(p) || self.layout_at.contains(p));
        if pressed_outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.layout_open = false;
        }
        if self.layout != before {
            set_layout(self.layout.clone());
        }
    }

    /// The heading over the grid (`renderViewHead`): home, favourites, or a
    /// collection with its owner's buttons. Gives the room left below it.
    fn view_head(&mut self, ui: &mut Ui, content: Rect, t: &Tokens, acts: &mut Vec<Do>) -> Rect {
        let me = self.account.as_ref().and_then(|a| a.user.as_ref()).map(|u| u.id);
        let collection = match self.page {
            Page::Collection(id) => self.collections.iter().find(|c| c.id == id).cloned(),
            _ => None,
        };
        let (head, words) = match self.page {
            Page::Home => {
                let n = self.account.as_ref().map_or(0, |a| a.profile.follows.len());
                let words = if n == 0 {
                    "You follow nothing yet. Right-click a tag and choose follow, or list searches in settings: their new posts gather here.".to_string()
                } else {
                    format!("New posts from the {n} search{} you follow.", if n == 1 { "" } else { "es" })
                };
                ("home".to_string(), words)
            }
            Page::Favourites => ("favourites".to_string(), "The posts you marked with the heart.".to_string()),
            Page::Collection(_) => match &collection {
                Some(c) => {
                    let mut words = format!("a collection by {} \u{b7} {}", c.owner_name, if c.public { "public" } else { "private" });
                    if !c.description.is_empty() {
                        words.push_str(&format!(" \u{b7} {}", c.description));
                    }
                    (c.name.clone(), words)
                }
                None => return content,
            },
            _ => return content,
        };
        let mine = collection.as_ref().filter(|c| me == Some(c.owner));
        let mut used = 0.0;
        ui.scope_builder(UiBuilder::new().max_rect(content), |ui| {
            kit::card(ui, 14.0, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                kit::say(ui, &head, 16.0, BOLD, t.text);
                ui.add(egui::Label::new(egui::RichText::new(&words).color(t.muted).size(12.5)).wrap());
                if self.page == Page::Home && self.account.as_ref().is_some_and(|a| a.profile.follows.is_empty()) && ui.add(Button::new("open settings").small()).clicked() {
                    acts.push(Do::Go(Page::Settings));
                }
                if let Some(c) = collection.as_ref().filter(|c| me != Some(c.owner))
                    && ui.add(Button::new(&format!("{}'s page", c.owner_name)).small().link()).clicked()
                {
                    acts.push(Do::Go(Page::User(c.owner)));
                }
                if let Some(c) = mine {
                    ui.horizontal(|ui| {
                        if ui.add(Button::new("rename").small()).clicked() {
                            acts.push(Do::Dialog(Dialog::Collection { id: Some(c.id), name: c.name.clone(), description: c.description.clone(), public: c.public }));
                        }
                        if ui.add(Button::new(if c.public { "make private" } else { "make public" }).small()).clicked() {
                            acts.push(Do::Publish(c.id, !c.public));
                        }
                        if ui.add(Button::new("delete").small().danger()).clicked() {
                            acts.push(Do::Dialog(Dialog::Ask(format!("Delete the collection \u{201c}{}\u{201d}? Its posts stay in the booru.", c.name), Ask::DeleteCollection(c.id))));
                        }
                    });
                }
            });
            used = ui.min_rect().height();
        });
        Rect::from_min_max(pos2(content.left(), content.top() + used + 12.0), content.max)
    }

    /// Pause the video `post` if it is playing, or play it if paused.
    fn pause_toggle(&self, post: &Post) {
        #[cfg(feature = "video")]
        if post.is_video()
            && let Some((sha, player)) = &self.player
            && *sha == post.sha256
        {
            player.set_paused(!player.paused());
        }
        #[cfg(not(feature = "video"))]
        let _ = post;
    }

    /// The player's bar over the foot of `stage`, for a video playing.
    fn controls(&self, ui: &mut Ui, stage: Rect, post: &Post) {
        #[cfg(feature = "video")]
        if post.is_video()
            && let Some((sha, player)) = &self.player
            && *sha == post.sha256
        {
            if let Some(e) = player.error() {
                let g = text::line(ui.ctx(), &format!("could not play this file: {e}"), SMALL, REGULAR, Color32::WHITE, text::NORMAL);
                ui.painter().galley(pos2(stage.center().x - g.size().x / 2.0, stage.top() + 12.0), g, Color32::WHITE);
            }
            crate::viewer::player_controls(ui, stage, player);
        }
        #[cfg(not(feature = "video"))]
        let _ = (ui, stage, post);
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        // who may open what changes on the server: asked again now and then,
        // and a page closed to this person is left for the posts
        if self.access_asked.elapsed() >= Duration::from_secs(30) {
            self.read_access(&ctx);
        }
        if let Some(id) = page_id(self.page)
            && self.access.is_some()
            && !self.may_open(id, false)
        {
            self.enter(Page::Posts, &ctx);
        }
        let t = kit::tokens(&ctx);
        let mut acts: Vec<Do> = Vec::new();
        self.played = false;
        if let Some(said) = self.kept_out.clone() {
            ui.scope_builder(UiBuilder::new().max_rect(Rect::from_center_size(space.center(), vec2(460.0_f32.min(space.width() - 32.0), 220.0))), |ui| {
                kit::card(ui, 18.0, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;
                    kit::say(ui, "kept out", 16.0, BOLD, t.text);
                    kit::paragraph(ui, &said);
                    if ui.add(Button::new("back to the connections").primary()).clicked() {
                        self.sign_out = true;
                    }
                });
            });
            return;
        }
        // stream mode: what the lists catch on this booru, kept up to date
        crate::stream::Scope::Booru.tick_with(&format!("booru {}", self.booru.server()), &ctx, crate::stream::booru_finder(self.booru.clone()));
        let seen = crate::stream::Scope::Booru.epochs();
        if seen != self.stream_seen {
            let (hide_changed, veil_changed) = (seen.0 != self.stream_seen.0, seen.1 != self.stream_seen.1);
            self.stream_seen = seen;
            if veil_changed {
                // blurred again at the new strength
                (self.thumbs, self.veils) = (HashMap::new(), HashMap::new());
            }
            if hide_changed && self.lists() {
                if self.open_post().is_some_and(|p| crate::stream::Scope::Booru.hidden(p.id)) {
                    (self.viewing, self.full) = (None, false);
                }
                self.fetch(0, true, &ctx);
            }
        }
        // Ctrl+C: the open post's picture onto the clipboard, or in a
        // listing the one under the pointer (as the web's `copyKey`), not
        // while a field has the keyboard
        let over = self.over.take();
        if !self.show.running()
            && self.dialog.is_none()
            && let Some(take) = crate::clip::asked(&ctx)
        {
            match self.open_post() {
                // a screenshot is over the window: that one is copied (booru_item.rs)
                Some(post) if post.item.is_some() && self.item.over_all() => {}
                Some(post) => self.copy_post(&post, take, &ctx),
                None => match over {
                    Some(post) => self.copy_post(&post, take, &ctx),
                    None if self.lists() => crate::clip::refuse(&ctx, "point at an image to copy it"),
                    None => {}
                },
            }
        }
        // space: pause or play the video open (not while typing)
        #[cfg(feature = "video")]
        if !ctx.text_edit_focused()
            && !self.show.running()
            && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::Space, pressed: true, repeat: false, .. })))
            && let Some((_, player)) = &self.player
        {
            player.set_paused(!player.paused());
        }
        // Shift+Left/Right: the video open 5 s back or on (`seekVideo`),
        // taken before the arrows move to another post
        #[cfg(feature = "video")]
        if !ctx.text_edit_focused()
            && !self.show.running()
            && let Some((_, player)) = &self.player
        {
            let (back, on) = ctx.input_mut(|i| (i.consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowLeft), i.consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowRight)));
            if back || on {
                let (at, length) = player.times();
                let to = at + if on { 5.0 } else { -5.0 };
                player.seek(if length > 0.0 { to.clamp(0.0, length) } else { to.max(0.0) });
            }
        }
        // back: Alt+Left, or the mouse's back button
        let back = ctx.input(|i| (i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft)) || i.pointer.button_pressed(egui::PointerButton::Extra1));
        if back
            && self.viewing.is_none()
            && let Some(page) = self.back.pop()
        {
            self.enter(page, &ctx);
        }
        if self.show.running() {
            self.show.running_ui(&ctx, &t, self.someone, &self.collections);
        } else if self.full {
            self.full_view(&ctx, &mut acts);
        } else {
            // the full view opens with its hide/show button awake
            self.woke = std::time::Instant::now();
            let inner = Rect::from_min_max(space.min + vec2(24.0, 20.0), space.max - vec2(24.0, 8.0));
            match self.page {
                Page::Home | Page::Posts | Page::Favourites | Page::Collection(_) => {
                    let content = self.sidebar(ui, inner, &mut acts);
                    if self.viewing.is_some() {
                        self.viewer(ui, content, &t, &mut acts);
                    } else {
                        let content = self.view_head(ui, content, &t, &mut acts);
                        self.grid(ui, content, &t, &mut acts);
                    }
                }
                Page::Post(_) => self.post_page(ui, inner, &t, &mut acts),
                Page::Collections => self.scrolled(ui, inner, "site-collections", |s, ui| s.collections_page(ui, &t, &mut acts)),
                Page::Settings => self.scrolled(ui, inner, "site-settings", |s, ui| s.settings_page(ui, &t, &mut acts)),
                Page::User(_) => self.scrolled(ui, inner, "site-person", |s, ui| s.person_page(ui, &t, &mut acts)),
                Page::Games | Page::Game(_) => {
                    if let Some(go) = self.games.ui(ui, inner, space, &t) {
                        acts.push(Do::Go(go));
                    }
                }
                Page::Slideshow => {
                    self.scrolled(ui, inner, "site-show", |s, ui| s.show.setup_ui(ui, &t, s.someone, &s.collections));
                    self.show.start_button(&ctx, space, &t);
                }
            }
        }
        self.menus(&ctx, &mut acts);
        self.dialogs(&ctx, &t);
        for act in acts {
            self.apply(act, &ctx);
        }
        // no moving post on show: its player stops
        #[cfg(feature = "video")]
        if !self.played {
            self.player = None;
        }
    }

    fn scrolled(&mut self, ui: &mut Ui, rect: Rect, salt: &str, body: impl FnOnce(&mut Self, &mut Ui)) {
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            kit::scroll::page(ui, salt, |ui| {
                // the column (at most 1100 wide) in the middle of the page,
                // not against its left edge, when the page is wider
                let full = ui.available_width();
                let w = (full - 4.0).min(1100.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    ui.add_space(((full - w) / 2.0).floor().max(0.0));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 16.0);
                        ui.set_width(w);
                        body(self, ui);
                        ui.add_space(24.0);
                    });
                });
            });
        });
    }

    /// The search and the tags beside a listing; gives the room left.
    fn sidebar(&mut self, ui: &mut Ui, inner: Rect, acts: &mut Vec<Do>) -> Rect {
        let side_w = if inner.width() >= 900.0 {
            420.0
        } else if inner.width() >= 620.0 {
            280.0
        } else {
            return inner;
        };
        let side = Rect::from_min_max(inner.min, pos2(inner.left() + side_w, inner.bottom()));
        ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
            let bottom = ui.max_rect().bottom();
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            kit::section(ui, "search", |_| {}, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 10 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
                    let r = Field::new(&mut self.query).hint("tags, -tags, a name or author").show(ui);
                    // Enter on a lit suggestion takes it; otherwise it searches
                    let took = self.suggest.under(ui.ctx(), &r, &mut self.query, Sep::Space, true);
                    if !took && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        acts.push(Do::Search);
                    }
                    // in a narrow window the second set is under the first
                    let roomy = ui.available_width() >= 370.0;
                    ui.horizontal(|ui| {
                        if ui.add(Button::new("search").small().primary()).clicked() {
                            acts.push(Do::Search);
                        }
                        let surprised = self.listing.surprise.is_some();
                        let surprise = ui.add(Button::new(if surprised { "reset view" } else { "surprise me" }).small());
                        kit::tooltip(ui, &surprise, "the same posts in a random order");
                        if surprise.clicked() {
                            acts.push(Do::Surprise(!surprised));
                        }
                        if roomy {
                            self.listing_buttons(ui);
                        }
                    });
                    if !roomy {
                        ui.horizontal(|ui| self.listing_buttons(ui));
                    }
                    // what the listing shows: art, stories, games, or all of them
                    let mut kind = self.layout.kind.min(KINDS.len() - 1);
                    let names: Vec<&str> = KINDS.iter().map(|k| k.0).collect();
                    if kit::segmented(ui, "site-kind", &mut kind, &names) {
                        self.layout.kind = kind;
                        set_layout(self.layout.clone());
                        acts.push(Do::Search);
                    }
                });
            });
            ui.add_space(16.0);
            let room = (bottom - ui.cursor().top() - 12.0 - 22.0 - 8.0 - 8.0 - 10.0 - 2.0).max(60.0);
            let follows: Vec<String> = self.account.as_ref().map(|a| a.profile.follows.clone()).unwrap_or_default();
            // a post open (one click on it): only the tags it has, by kind
            let open = self.viewing.and_then(|at| self.listing.posts.get(at)).map(|p| p.id);
            // None: that post's tags have not come yet
            let own: Option<Option<Vec<(String, u64)>>> = open.map(|id| match &self.detail {
                Some((d, Some(detail))) if *d == id => {
                    let mut tags: Vec<(String, u64)> = detail.tags.iter().map(|(t, c)| (t.clone(), *c)).collect();
                    tags.sort_by(|a, b| kind_rank(&a.0).cmp(&kind_rank(&b.0)).then_with(|| a.0.cmp(&b.0)));
                    Some(tags)
                }
                _ => None,
            });
            let fresh = match own {
                Some(Some(tags)) => Some((open.map_or_else(String::new, |id| format!("tags of {}", post_name(id))), tags)),
                Some(None) => None,
                // the listing's, unless they are being fetched anew and none are here
                None if self.listing.loading && self.listing.tags.is_empty() => None,
                None => Some(("tags".to_string(), self.listing.tags.clone())),
            };
            // what came replaces what was shown; until then, what was shown stays
            if let Some(fresh) = fresh {
                self.tags_shown = fresh;
            }
            let (title, tags) = self.tags_shown.clone();
            let title = if title.is_empty() { "tags".to_string() } else { title };
            kit::section(ui, &title, |_| {}, |ui| {
                kit::listbox(ui, "site-tags", room, |ui| {
                    ui.set_min_height(room);
                    for (tag, count) in &tags {
                        let shown = tag.replace('_', " ");
                        let followed = follows.iter().any(|f| f == tag || *f == shown);
                        let count = if followed { format!("followed \u{b7} {}", commas(*count)) } else { commas(*count) };
                        let row = kit::tag_row(ui, &shown, Some(&count), false, false, false).response;
                        kit::tooltip(ui, &row, "press: search this; Ctrl+press: add it; Alt+press: leave it out; right-click: more");
                        if row.clicked() {
                            let m = ui.input(|i| i.modifiers);
                            acts.push(Do::Tag(tag.clone(), if m.alt { -1 } else if m.command || m.shift { 1 } else { 0 }));
                        }
                        if let Some(at) = row.secondary_clicked().then(|| row.interact_pointer_pos()).flatten() {
                            acts.push(Do::TagMenu(tag.clone(), at));
                        }
                    }
                });
            });
        });
        Rect::from_min_max(pos2(side.right() + 16.0, inner.top()), inner.max)
    }

    fn is_favourite(&self, post: u32) -> bool {
        self.account.as_ref().is_some_and(|a| a.favourites.contains(&post))
    }

    /// The card holding the listing.
    fn grid(&mut self, ui: &mut Ui, content: Rect, t: &Tokens, acts: &mut Vec<Do>) {
        let ctx = ui.ctx().clone();
        ground(ui, content, t);
        let inside = content.shrink2(vec2(5.0, 6.0));
        let mut wanted: Vec<String> = Vec::new();
        let mut tip_wanted: Vec<u32> = Vec::new();
        ui.scope_builder(UiBuilder::new().max_rect(inside), |ui| {
            ui.set_clip_rect(inside.intersect(ui.clip_rect()));
            let ui = &mut ui.new_child(UiBuilder::new().ui_stack_info(egui::UiStackInfo::new(egui::UiKind::Frame).with_frame(egui::Frame::NONE.fill(t.card))));
            if self.listing.posts.is_empty() && self.listing.loading && self.listing.error.is_none() {
                // the grid's shape while the first posts come
                let id = Id::unique("site-grid-loading");
                if self.layout.list {
                    for i in 0..((inside.height() / (84.0 + GAP)).ceil() as usize) {
                        let top = inside.top() + 12.0 + i as f32 * (84.0 + GAP);
                        kit::skeleton_block(ui, id, Rect::from_min_size(pos2(inside.left() + GAP, top), vec2(inside.width() - 2.0 * GAP, 84.0)), 10.0, false);
                    }
                } else {
                    kit::skeleton_cells(ui, id, inside.with_min_y(inside.top() + 12.0 - GAP), [150.0, 200.0, 270.0][self.layout.size.min(2)], GAP);
                }
                return;
            }
            if self.listing.posts.is_empty() {
                kit::empty(ui, match (&self.listing.error, self.listing.loading, self.page) {
                    (Some(e), _, _) => e.as_str(),
                    (_, true, _) => "loading\u{2026}",
                    (_, _, Page::Home) => "nothing from what you follow yet",
                    (_, _, Page::Favourites) => "no favourites yet: the heart on a post keeps it here",
                    (_, _, Page::Collection(_)) => "nothing in this collection yet",
                    _ => "no posts match",
                });
                return;
            }
            // read before entering Home moved it on to now
            let fresh_since = self.seen_before.max(now_ms().saturating_sub(86_400_000));
            let width = ui.available_width();
            let min_cell = [150.0, 200.0, 270.0][self.layout.size.min(2)];
            let across = if self.layout.list { 1 } else { (((width - GAP) / (min_cell + GAP)).floor() as usize).max(1) };
            let cell = ((width - GAP * (across + 1) as f32) / across as f32).floor();
            let tall = if self.layout.list { 84.0 } else { cell };
            let rows = self.listing.posts.len().div_ceil(across);
            let mut near_end = false;
            ui.spacing_mut().item_spacing = vec2(GAP, GAP);
            let mut area = egui::ScrollArea::vertical().id_salt("site-posts").auto_shrink(false);
            // back from a post: its row brought into sight (to the middle)
            // when it is not already
            if let Some(at) = self.reveal.take().filter(|at| *at < self.listing.posts.len()) {
                let pitch = tall + GAP;
                let top = (at / across) as f32 * pitch + 12.0 - GAP;
                let seen = ui.available_height();
                let now = egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id("site-posts")).map_or(0.0, |s| s.clamped_offset().y);
                if top < now || top + tall > now + seen {
                    area = area.vertical_scroll_offset((top - (seen - tall) / 2.0).max(0.0));
                }
            }
            // the posts in sight, with their colour and how much of each is
            // in sight, for the ambient colour (blurred ones count too)
            let mut on_screen: Vec<(hyrust_core::colour::ColourSig, f32)> = Vec::new();
            let ambient = self.ambient_on();
            let mut over = None;
            let mut colour_wanted: Vec<String> = Vec::new();
            area.show_rows(ui, tall, rows, |ui, range| {
                near_end = range.end + 2 >= rows;
                if range.start == 0 {
                    ui.add_space(12.0 - GAP);
                }
                for row in range {
                    ui.horizontal(|ui| {
                        ui.add_space(0.0);
                        for (at, post) in self.listing.posts.iter().enumerate().skip(row * across).take(across) {
                            let picture = match self.thumb(post) {
                                Some(Some(texture)) => Some((texture.id(), texture.resolution_vec2())),
                                Some(None) => None,
                                None => {
                                    wanted.push(post.sha256.clone());
                                    None
                                }
                            };
                            let length = length_of(post);
                            let favourite = self.is_favourite(post.id);
                            let blurred = crate::stream::Scope::Booru.blurred(post.id);
                            let r = if self.layout.list {
                                // `listTags`: the row's tags, asked for as it shows
                                let tags = if blurred {
                                    Some(None)
                                } else {
                                    tip_wanted.push(post.id);
                                    self.tip_tags.get(&post.id).map(|t| t.as_deref())
                                };
                                list_row(ui, vec2(cell, tall), post, picture, length.as_deref(), tags, t)
                            } else {
                                let duration = if self.layout.ribbons { length.as_deref() } else { None };
                                kit::thumb_cell(ui, vec2(cell, cell), kit::Cell { picture, crop: self.layout.crop, duration, ..Default::default() })
                            };
                            let painter = ui.painter().with_clip_rect(r.rect);
                            if post.item.is_some() {
                                let spot = if self.layout.list { Rect::from_min_size(r.rect.min + vec2(6.0, 6.0), vec2(r.rect.height() - 12.0, r.rect.height() - 12.0)) } else { r.rect };
                                if picture.is_none() {
                                    item_card(&painter, ui.ctx(), spot, post, t, blurred, if self.layout.list { 8.0 } else { 10.0 });
                                } else if !self.layout.list {
                                    item_mark(&painter, ui.ctx(), post, spot.min + vec2(8.0, 8.0));
                                }
                            }
                            // `.badge.fmt`: what a moving post is, bottom left
                            let mut floor = r.rect.bottom() - 8.0;
                            if !self.layout.list && self.layout.ribbons && let Some(pill) = format_badge(&painter, ui.ctx(), post, pos2(r.rect.left() + 8.0, floor), t) {
                                floor = pill.top() - 5.0;
                            }
                            // new since the follows were last looked at, or in the last day
                            if post.posted_ms() > fresh_since {
                                let g = text::line(ui.ctx(), "new", 10.5, BOLD, Color32::WHITE, 1.2);
                                let size = g.size() + vec2(12.0, 4.0);
                                // a game's or story's card has its numbers along the foot: top right
                                let at = if post.item.is_some() && !self.layout.list { pos2(r.rect.right() - 8.0 - size.x, r.rect.top() + 8.0) } else { pos2(r.rect.left() + 8.0, floor - g.size().y - 4.0) };
                                let mark = Rect::from_min_size(at, size);
                                painter.rect_filled(mark, mark.height() / 2.0, t.accent);
                                painter.galley(mark.min + vec2(6.0, 2.0), g, Color32::WHITE);
                            }
                            if r.hovered() {
                                over = Some(post.clone());
                            }
                            // `.fav`: the heart, shown on a favourite and on the cell under the pointer
                            if self.someone && (favourite || r.hovered()) {
                                let spot = Rect::from_center_size(r.rect.right_bottom() - vec2(20.0, 20.0), vec2(28.0, 28.0));
                                let over = ui.rect_contains_pointer(spot);
                                painter.circle_filled(spot.center(), 13.0, Color32::from_black_alpha(if over { 200 } else { 140 }));
                                heart(&painter, spot.center(), 6.5, if favourite { t.accent } else { Color32::from_white_alpha(210) });
                                if over && r.clicked() {
                                    acts.push(Do::Favourite(post.id, !favourite));
                                    continue;
                                }
                            }
                            // `hoverCell`: short, long (with its tags, never a blurred
                            // post's), or none
                            if self.layout.hover < 2 && !self.layout.list {
                                let mut words = tip_meta(post);
                                if self.layout.hover == 1 && !blurred && r.hovered() {
                                    match self.tip_tags.get(&post.id) {
                                        Some(Some(tags)) if !tags.is_empty() => {
                                            let shown: Vec<String> = tags.iter().take(60).map(|t| t.replace('_', " ")).collect();
                                            words.push_str(&format!("\n{}", shown.join(", ")));
                                            if tags.len() > 60 {
                                                words.push_str(&format!(" \u{2026} +{}", tags.len() - 60));
                                            }
                                        }
                                        Some(_) => {}
                                        None => tip_wanted.push(post.id),
                                    }
                                }
                                kit::tooltip(ui, &r, &words);
                            }
                            if ambient {
                                let sig = match &post.colour {
                                    Some(hex) => hyrust_core::colour::ColourSig::from_hex(hex),
                                    None => self.ambs.get(&post.sha256).copied(),
                                };
                                let area = r.rect.area();
                                match sig {
                                    Some(sig) if area > 0.0 => on_screen.push((sig, r.rect.intersect(ui.clip_rect()).area().max(0.0) / area)),
                                    Some(_) => {}
                                    None => colour_wanted.push(post.sha256.clone()),
                                }
                            }
                            if r.clicked() {
                                acts.push(Do::View(at));
                            }
                            if let Some(place) = r.secondary_clicked().then(|| r.interact_pointer_pos()).flatten() {
                                acts.push(Do::PostMenu(post.clone(), place));
                            }
                        }
                    });
                }
                ui.add_space(10.0);
            });
            self.over = over;
            self.ambient.saw(on_screen);
            self.want_colours(colour_wanted, ui.ctx());
            if near_end && !self.listing.loading && self.listing.error.is_none() && (self.listing.posts.len() as u64) < self.listing.total {
                acts.push(Do::More);
            }
        });
        self.want_tip_tags(&tip_wanted, &ctx);
        self.layout_pop(&ctx, t);
        ui.painter().rect_stroke(content, paint::corner(RADIUS), Stroke::new(1.0, t.line), StrokeKind::Inside);
        if !self.listing.posts.is_empty() && wanted.is_empty() && self.pending.is_empty() {
            crate::bench::mark("grid-ready");
        }
        let wanted: Vec<&str> = wanted.iter().map(String::as_str).collect();
        self.want_thumbs(&wanted, &ctx);
    }

    /// The wheel's notches since the last frame, as steps through the
    /// posts: towards you is the next. A wheel sends one event a notch; a
    /// touchpad sends many small ones, added up to a step every 60 points.
    /// (Reading egui's smoothed scroll instead stepped every frame for as
    /// long as one notch was being smoothed out: about ten posts a notch.)
    fn wheel_steps(&mut self, ctx: &Context) -> i32 {
        let turned: f32 = ctx.input(|i| {
            i.events
                .iter()
                .map(|e| match e {
                    egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, .. } => delta.y,
                    egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta, .. } => delta.y * 60.0,
                    egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Page, delta, .. } => delta.y * 600.0,
                    _ => 0.0,
                })
                .sum()
        });
        self.wheel += turned;
        let steps = (self.wheel / 60.0).trunc();
        self.wheel -= steps * 60.0;
        if turned == 0.0 {
            // a touchpad's leftover turn does not count towards a later one
            self.wheel *= 0.9;
        }
        (-steps as i32).clamp(-3, 3)
    }

    /// `#viewer.full`: the open picture over the whole window, nothing else
    /// but the two ways back. Esc or a double click goes back to the post;
    /// opened from the grid, the arrows and the wheel go through the posts.
    fn full_view(&mut self, ctx: &Context, acts: &mut Vec<Do>) {
        let viewing = self.viewing.filter(|at| self.lists() && *at < self.listing.posts.len());
        let post = match (viewing, self.page) {
            (Some(at), _) => Some(self.listing.posts[at].clone()),
            (None, Page::Post(_)) => self.detail.as_ref().and_then(|d| d.1.as_ref()).map(|d| d.post.clone()),
            _ => None,
        };
        let Some(post) = post else {
            self.full = false;
            return;
        };
        self.want_big(&post, ctx);
        let screen = ctx.content_rect();
        let typing = hold_keys(ctx);
        let (left, right, escape) = if typing { (false, false, false) } else { ctx.input(|i| (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight), i.key_pressed(egui::Key::Escape))) };
        let wheel = self.wheel_steps(ctx);
        let shown = self.picture(&post, ctx);
        // zoomed on another post: that zoom is over (moving on resets it)
        if self.zoom.as_ref().is_some_and(|z| z.0 != post.sha256) {
            self.zoom = None;
        }
        let zoomed = self.zoom.as_ref().map(|z| z.1);
        // in zoom nothing but the picture shows, as the web's
        let bare = self.bare || zoomed.is_some();
        // Escape leaves the zoom first, then the full view
        // (and an open menu before either)
        let escape = escape && !kit::menu_open(ctx, Id::unique("site-post-menu"));
        let (mut to_post, mut to_search, mut step) = (escape && zoomed.is_none(), false, 0);
        if escape && zoomed.is_some() {
            self.zoom = None;
        }
        let mut picked: Option<usize> = None;
        let mut wanted: Vec<String> = Vec::new();
        // the full view is for pictures: a game or a story is not in its
        // strip, and a step goes past it (the owner, 2026-12-17)
        let pictures: Vec<usize> = if viewing.is_some() { self.listing.posts.iter().enumerate().filter(|(_, p)| p.item.is_none()).map(|(i, _)| i).collect() } else { Vec::new() };
        // where the open post stands among them
        let place = viewing.map(|at| pictures.partition_point(|i| *i < at));
        // where the strip stands, sliding to the open post over 0.28 s
        let slide = place.map(|at| ctx.animate_value_with_time(Id::unique("site-full-strip"), at as f32, 0.28));
        egui::Area::new(Id::unique("site-full")).order(egui::Order::Middle).fixed_pos(screen.min).constrain(false).show(ctx, |ui| {
            let stage = ui.allocate_rect(screen, Sense::click());
            // the controls wake when the mouse makes for them (or rests on
            // them), not on any stir: the button at the top right, and a
            // video's bar at the foot
            let now = std::time::Instant::now();
            let toggle = Rect::from_min_size(pos2(screen.right() - 16.0 - 104.0, screen.top() + 16.0), vec2(104.0, 34.0));
            let foot = Rect::from_min_max(screen.min, pos2(screen.right(), screen.bottom() - if viewing.is_some() && !bare { 104.0 } else { 0.0 }));
            let bar_rect = Rect::from_min_max(pos2(foot.left() + 12.0, foot.bottom() - 50.0), pos2(foot.right() - 12.0, foot.bottom() - 10.0));
            let mut targets = vec![toggle];
            if post.is_video() {
                targets.push(bar_rect);
            }
            let (at, delta) = ctx.input(|i| (i.pointer.hover_pos(), i.pointer.delta()));
            if self.aim.feel(at, delta, &targets, now) {
                self.woke = now;
            }
            const RESTS: f32 = 2.5;
            let rested = now.duration_since(self.woke).as_secs_f32();
            let awake = rested < RESTS;
            if awake {
                ctx.request_repaint_after(std::time::Duration::from_secs_f32(RESTS - rested + 0.02));
            }
            let lit = ctx.animate_value_with_time(Id::unique("site-full-toggle"), if awake { 1.0 } else { 0.0 }, if awake { 0.15 } else { 1.2 });
            let painter = ui.painter().with_clip_rect(screen);
            painter.rect_filled(screen, 0.0, Color32::from_rgb(4, 6, 11));
            match (&shown, zoomed) {
                // `panToMouse`: where the pointer is across the window is
                // which part of the picture sits in its middle
                (Some(texture), Some(scale)) => {
                    let size = texture.resolution_vec2();
                    if size.x > 0.0 && size.y > 0.0 {
                        let base = size * (screen.width() / size.x).min(screen.height() / size.y);
                        let big = base * scale;
                        // the pointer leaving the window keeps the part
                        // last looked at, not the middle (the owner,
                        // 2026-12-15): its last place is kept for then
                        let kept = Id::unique("site-full-zoom-at");
                        let m = match at {
                            Some(p) => {
                                ctx.data_mut(|d| d.insert_temp(kept, p));
                                p
                            }
                            None => ctx.data(|d| d.get_temp(kept)).unwrap_or(screen.center()),
                        };
                        let rx = ((m.x - screen.left()) / screen.width()).clamp(0.0, 1.0);
                        let ry = ((m.y - screen.top()) / screen.height()).clamp(0.0, 1.0);
                        let tx = if big.x > screen.width() { -(rx - 0.5) * big.x } else { 0.0 };
                        let ty = if big.y > screen.height() { -(ry - 0.5) * big.y } else { 0.0 };
                        let rect = Rect::from_center_size(screen.center() + vec2(tx, ty), big);
                        painter.image(texture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    if stage.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::None);
                    }
                }
                (Some(texture), None) => fit(&painter, texture, screen),
                (None, _) => kit::skeleton_block(ui, Id::unique("site-full-loading"), picture_box(&post, screen.shrink(24.0)), 12.0, true),
            }
            // a double click: into the zoom (2.4 times, as the web's), or out
            if stage.double_clicked() {
                self.zoom = match zoomed {
                    Some(_) => None,
                    None => Some((post.sha256.clone(), 2.4)),
                };
            }
            if let Some(place) = stage.secondary_clicked().then(|| stage.interact_pointer_pos()).flatten() {
                acts.push(Do::PostMenu(post.clone(), place));
            }
            // one click on a video: pause or play it
            if stage.clicked() {
                self.pause_toggle(&post);
            }
            if stage.hovered() {
                match (zoomed, self.zoom.as_mut()) {
                    // the wheel zooms while zoomed (never out of it), a notch 1.18 times
                    (Some(_), Some(z)) if wheel != 0 => z.1 = (z.1 * 1.18f32.powi(-wheel)).clamp(1.0, 12.0),
                    (Some(_), _) => {}
                    _ => step = wheel,
                }
            }
            if !bare {
                self.controls(ui, foot, &post);
            } else if lit > 0.02 {
                ui.scope_builder(UiBuilder::new().max_rect(screen), |ui| {
                    ui.multiply_opacity(lit);
                    self.controls(ui, foot, &post);
                });
            }
            // `.strip`: the posts around this one along the bottom, on a fade
            // to the ground; the open one larger with the accent's edge
            if let (Some(at), Some(slide), false) = (place, slide, bare) {
                let strip = Rect::from_min_max(pos2(screen.left(), screen.bottom() - 104.0), screen.max);
                let ground = Color32::from_rgb(4, 6, 11);
                kit::paint::gradient_by(&painter, strip, 0.0, |p| {
                    let up = (strip.bottom() - p.y) / strip.height();
                    ground.gamma_multiply(if up <= 0.3 { 1.0 } else { 1.0 - (up - 0.3) / 0.7 })
                });
                let t = kit::tokens(ctx);
                let pitch = 76.0;
                let reach = (screen.width() / pitch / 2.0).ceil() as usize + 2;
                let first = at.saturating_sub(reach);
                for (k, i) in pictures.iter().copied().enumerate().skip(first).take(reach * 2 + 1) {
                    let other = &self.listing.posts[i];
                    let d = k as f32 - slide;
                    let near = (1.0 - d.abs()).max(0.0);
                    let x = strip.center().x + d * pitch + d.clamp(-1.0, 1.0) * 29.0;
                    let side = 66.0 * (1.0 + 0.24 * near);
                    let cell = Rect::from_center_size(pos2(x, strip.center().y), vec2(side, side));
                    if !screen.intersects(cell) {
                        continue;
                    }
                    let r = ui.interact(cell, Id::unique(("site-full-strip", other.id)), Sense::click());
                    let hover = kit::paint::fade(ctx, r.id.with("h"), r.hovered(), 0.2);
                    let alpha = (0.55 + 0.3 * hover).max(near);
                    painter.rect_filled(cell, 10.0, t.card_soft.gamma_multiply(alpha));
                    match self.thumb(other) {
                        Some(Some(texture)) => {
                            let size = texture.resolution_vec2();
                            if size.x > 0.0 && size.y > 0.0 {
                                // object-fit: cover, the corners rounded
                                let scale = (cell.width() / size.x).max(cell.height() / size.y);
                                let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(cell.width() / (size.x * scale), cell.height() / (size.y * scale)));
                                painter.add(egui::epaint::RectShape::filled(cell, 10.0, Color32::WHITE.gamma_multiply(alpha)).with_texture(texture.id(), uv));
                            }
                        }
                        Some(None) => {}
                        None => wanted.push(other.sha256.clone()),
                    }
                    if near > 0.0 {
                        painter.rect_stroke(cell, 10.0, Stroke::new(1.5, t.accent.gamma_multiply(near)), StrokeKind::Outside);
                    }
                    if r.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if r.clicked() {
                        picked = Some(i);
                    }
                }
                if slide != at as f32 {
                    ctx.request_repaint();
                }
            }
            // `.vtop`: the two ways back, over the picture's top
            let bar = Rect::from_min_size(screen.min + vec2(16.0, 16.0), vec2(screen.width() - 32.0, 42.0));
            if !bare {
                ui.scope_builder(UiBuilder::new().max_rect(bar).layout(Layout::left_to_right(Align::Center)), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    to_search |= ui.add(Button::new("back to search")).clicked();
                    to_post |= ui.add(Button::new("back to post")).clicked();
                });
            }
            // "hide UI" / "show UI" at the top right, in the accent's gradient:
            // it fades out once the mouse rests, as the slideshow's controls
            // do, and comes back when it moves
            if lit > 0.02 && zoomed.is_none() {
                let t = kit::tokens(ctx);
                ui.scope_builder(UiBuilder::new().max_rect(toggle), |ui| {
                    ui.multiply_opacity(lit);
                    let label = if bare { "show UI" } else { "hide UI" };
                    if crate::slideshow::gradient_button(ui, &t, label, None, toggle.size(), true).clicked() {
                        self.bare = !self.bare;
                        self.woke = now;
                    }
                });
            }
        });
        let wanted: Vec<&str> = wanted.iter().map(String::as_str).collect();
        self.want_thumbs(&wanted, ctx);
        if let Some(i) = picked {
            acts.push(Do::View(i));
        }
        if viewing.is_some() {
            if left {
                step = -1;
            } else if right {
                step = 1;
            }
        }
        if let (Some(at), Some(place)) = (viewing, place)
            && step != 0
        {
            // so many pictures on or back, the games and stories between passed over
            let on_one = pictures.get(place) == Some(&at);
            let to = place as i64 + i64::from(step) - i64::from(step > 0 && !on_one);
            let next = usize::try_from(to.min(pictures.len() as i64 - 1).max(0)).ok().and_then(|k| pictures.get(k)).copied();
            if let Some(next) = next.filter(|next| *next != at) {
                acts.push(Do::View(next));
            }
            if next.unwrap_or(at) + 6 >= self.listing.posts.len() && (self.listing.posts.len() as u64) < self.listing.total && !self.listing.loading {
                acts.push(Do::More);
            }
        }
        if to_post || to_search {
            self.bare = false;
            self.zoom = None;
        }
        if to_post {
            self.full = false;
        }
        if to_search {
            self.full = false;
            if viewing.is_some() {
                self.viewing = None;
            } else {
                acts.push(Do::Go(Page::Posts));
            }
        }
    }

    /// The viewer: the open post large, the ones around it in a strip.
    fn viewer(&mut self, ui: &mut Ui, content: Rect, t: &Tokens, acts: &mut Vec<Do>) {
        let ctx = ui.ctx().clone();
        let Some(at) = self.viewing.filter(|at| *at < self.listing.posts.len()) else {
            self.viewing = None;
            return;
        };
        let post = self.listing.posts[at].clone();
        if post.item.is_none() {
            self.want_big(&post, &ctx);
        }
        ground(ui, content, t);
        // a game's screenshot over the window has the keys
        let typing = hold_keys(&ctx) || post.item.is_some() && self.item.over_all();
        let (left, right, escape) = ctx.input(|i| (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight), i.key_pressed(egui::Key::Escape)));
        let wheel = self.wheel_steps(&ctx);
        let mut step: i32 = 0;
        // `.viewer-bar`
        let bar = Rect::from_min_max(content.min + vec2(14.0, 10.0), pos2(content.right() - 14.0, content.top() + 44.0));
        ui.scope_builder(UiBuilder::new().max_rect(bar).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if ui.add(Button::new("back to search").small()).clicked() {
                self.viewing = None;
            }
            // a narrow bar is for the buttons
            if bar.width() >= 640.0 {
                kit::say(ui, &format!("{} of {}", commas(at as u64 + 1), commas(self.listing.total)), SMALL, REGULAR, t.muted);
            }
            if bar.width() >= 820.0 {
                kit::say(ui, &hover_words(&post), SMALL, REGULAR, t.muted);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(Button::new("next").small().enabled(at + 1 < self.listing.posts.len())).clicked() {
                    step = 1;
                }
                if ui.add(Button::new("previous").small().enabled(at > 0)).clicked() {
                    step = -1;
                }
                if ui.add(Button::new("open its page").small()).clicked() {
                    acts.push(Do::Go(Page::Post(post.id)));
                }
                if let Some(item) = &post.item {
                    let story = item.kind == "story";
                    if ui.add(Button::new(if story { "open in Vellum" } else { "open in Nexus" }).small()).clicked() {
                        acts.push(Do::OpenItem(story, item.id));
                    }
                }
                // a game's or story's own heart is on its page below
                if self.someone && (post.item.is_none() || bar.width() >= 640.0) {
                    let favourite = self.is_favourite(post.id);
                    if ui.add(Button::new(if favourite { "favourited" } else { "favourite" }).small().on(favourite)).clicked() {
                        acts.push(Do::Favourite(post.id, !favourite));
                    }
                }
            });
        });
        // `.strip`: the posts around this one
        let strip = Rect::from_min_max(pos2(content.left() + 14.0, content.bottom() - 82.0), content.max - vec2(14.0, 10.0));
        let stage = Rect::from_min_max(pos2(content.left() + 14.0, bar.bottom() + 6.0), pos2(content.right() - 14.0, strip.top() - 8.0));
        let response = ui.interact(stage, Id::unique("site-stage"), Sense::click());
        let painter = ui.painter().with_clip_rect(stage);
        if post.item.is_some() {
            self.item_ui(ui, stage, &post, t, acts);
        } else {
            painter.rect_filled(stage, 12.0, t.card_soft);
            match self.picture(&post, &ctx) {
                Some(texture) => fit(&painter, &texture, stage.shrink(8.0)),
                None => kit::skeleton_block(ui, Id::unique("site-stage-loading"), picture_box(&post, stage.shrink(8.0)), 10.0, false),
            }
            self.controls(ui, stage, &post);
        }
        // `#viewer.full`: the picture alone over the whole window
        if response.clicked() {
            self.pause_toggle(&post);
        }
        if response.double_clicked() && post.item.is_none() {
            self.full = true;
        }
        if let Some(place) = response.secondary_clicked().then(|| response.interact_pointer_pos()).flatten() {
            acts.push(Do::PostMenu(post.clone(), place));
        }
        // the wheel over the picture: the next and the last, a post a notch
        if response.hovered() && wheel != 0 && post.item.is_none() {
            step = wheel;
        }
        let mut wanted: Vec<String> = Vec::new();
        let side = strip.height();
        let around = ((strip.width() / (side + 6.0)) as usize / 2).max(1);
        let first = at.saturating_sub(around);
        let mut x = strip.center().x - side / 2.0 - (at - first) as f32 * (side + 6.0);
        for (i, other) in self.listing.posts.iter().enumerate().skip(first).take(around * 2 + 1) {
            let cell = Rect::from_min_size(pos2(x, strip.top()), vec2(side, side));
            x += side + 6.0;
            if !strip.intersects(cell) {
                continue;
            }
            let r = ui.interact(cell.intersect(strip), Id::unique(("site-strip", other.id)), Sense::click());
            let p = ui.painter().with_clip_rect(strip);
            p.rect_filled(cell, 10.0, t.card_soft);
            match self.thumb(other) {
                Some(Some(texture)) => cover(&p, &texture, cell.shrink(2.0), 8.0),
                Some(None) if other.item.is_some() => item_card(&p, &ctx, cell.shrink(2.0), other, t, crate::stream::Scope::Booru.blurred(other.id), 8.0),
                Some(None) => {}
                None => wanted.push(other.sha256.clone()),
            }
            if i == at {
                p.rect_stroke(cell, 10.0, Stroke::new(2.0, t.select()), StrokeKind::Inside);
            }
            if r.clicked() {
                acts.push(Do::View(i));
            }
        }
        if !typing {
            if left {
                step = -1;
            }
            if right {
                step = 1;
            }
            // an open menu is closed first
            if escape && self.dialog.is_none() && !kit::menu_open(&ctx, Id::unique("site-post-menu")) {
                self.viewing = None;
            }
        }
        if step != 0 && self.viewing.is_some() {
            let next = (at as i64 + i64::from(step)).clamp(0, self.listing.posts.len() as i64 - 1) as usize;
            if next != at {
                acts.push(Do::View(next));
            }
            if next + 6 >= self.listing.posts.len() && (self.listing.posts.len() as u64) < self.listing.total && !self.listing.loading {
                acts.push(Do::More);
            }
        }
        let wanted: Vec<&str> = wanted.iter().map(String::as_str).collect();
        self.want_thumbs(&wanted, &ctx);
    }

    /// How the listing shows: grid or list, its size, its other settings.
    fn listing_buttons(&mut self, ui: &mut Ui) {
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let more = ui.add(Button::new("layout").small().on(self.layout_open));
            if !self.layout_open {
                kit::tooltip(ui, &more, "layout settings: crop, card size, hover text, ribbons");
            }
            if more.clicked() {
                self.layout_open = !self.layout_open;
            }
            self.layout_at = more.rect;
            let mut size = self.layout.size;
            if kit::segmented(ui, "site-size", &mut size, &["S", "M", "L"]) {
                self.layout.size = size;
                set_layout(self.layout.clone());
            }
            let list = ui.add(Button::new(if self.layout.list { "grid" } else { "list" }).small());
            kit::tooltip(ui, &list, "show the posts as a grid or as a list");
            if list.clicked() {
                self.layout.list = !self.layout.list;
                set_layout(self.layout.clone());
            }
        });
    }

    /// The open game or story, played or read in the picture's place.
    fn item_ui(&mut self, ui: &mut Ui, rect: Rect, post: &Post, t: &Tokens, acts: &mut Vec<Do>) {
        // its description, screenshots and chapters come with its details
        let Some(detail) = self.detail.as_ref().filter(|d| d.0 == post.id).and_then(|d| d.1.clone()) else {
            kit::skeleton_block(ui, Id::unique("site-item-loading"), rect, 12.0, false);
            return;
        };
        let favourite = self.is_favourite(post.id);
        let asked = self.item.ui(ui, rect, t, &detail.post, &detail.sources, favourite, &mut self.layout.reader);
        if asked.favourite {
            if self.someone {
                acts.push(Do::Favourite(post.id, !favourite));
            } else {
                self.say("sign in to keep favourites", true);
            }
        }
        if asked.look {
            set_layout(self.layout.clone());
        }
    }

    /// A post's own page: what can be done with it, its tags, what it is.
    fn post_page(&mut self, ui: &mut Ui, inner: Rect, t: &Tokens, acts: &mut Vec<Do>) {
        let ctx = ui.ctx().clone();
        let Some((id, detail)) = &self.detail else { return };
        let id = *id;
        let Some(detail) = detail.clone() else {
            // the page's shape: its side of buttons, tags and details, and the picture
            let side_w = if inner.width() >= 900.0 { 420.0 } else { (inner.width() * 0.4).max(240.0) };
            let side = Rect::from_min_max(inner.min, pos2(inner.left() + side_w, inner.bottom()));
            let content = Rect::from_min_max(pos2(side.right() + 16.0, inner.top()), inner.max);
            let pills = Id::unique("site-post-page-loading");
            kit::skeleton_lines(ui, pills, Rect::from_min_max(side.min + vec2(14.0, 18.0), side.max - vec2(14.0, 14.0)), 40);
            let picture = self.listing.posts.iter().find(|p| p.id == id).map_or(content.shrink(40.0), |p| picture_box(p, content.shrink(12.0)));
            kit::skeleton_block(ui, pills, picture, 10.0, false);
            return;
        };
        let post = detail.post.clone();
        if post.item.is_none() {
            self.want_big(&post, &ctx);
        }
        let side_w = if inner.width() >= 900.0 { 420.0 } else { (inner.width() * 0.4).max(240.0) };
        let side = Rect::from_min_max(inner.min, pos2(inner.left() + side_w, inner.bottom()));
        let content = Rect::from_min_max(pos2(side.right() + 16.0, inner.top()), inner.max);
        let (favourite, voted) = (self.is_favourite(id), self.account.as_ref().map_or(0, |a| if a.up.contains(&id) { 1 } else if a.down.contains(&id) { -1 } else { 0 }));
        // voting and reporting wait for the staff's approval, as on the web
        let approved = self.account.as_ref().is_some_and(|a| a.approved);
        let reported = self.account.as_ref().is_some_and(|a| a.reported.contains(&id));
        let someone = self.someone;
        ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
            kit::scroll::page(ui, "site-post-side", |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 16.0);
                ui.set_width(ui.available_width() - 4.0);
                kit::card(ui, 14.0, |ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(Button::new("back").small()).clicked() {
                            acts.push(Do::Go(Page::Posts));
                        }
                        if let Some(item) = &post.item {
                            let story = item.kind == "story";
                            if ui.add(Button::new(if story { "open in Vellum" } else { "open in Nexus" }).small()).clicked() {
                                acts.push(Do::OpenItem(story, item.id));
                            }
                        }
                        if someone {
                            if ui.add(Button::new(if favourite { "favourited" } else { "favourite" }).small().on(favourite)).clicked() {
                                acts.push(Do::Favourite(id, !favourite));
                            }
                            if approved && ui.add(Button::new(&format!("up {}", commas(post.up))).small().on(voted == 1)).clicked() {
                                acts.push(Do::Vote(id, if voted == 1 { 0 } else { 1 }));
                            }
                            if approved && ui.add(Button::new(&format!("down {}", commas(post.down))).small().on(voted == -1)).clicked() {
                                acts.push(Do::Vote(id, if voted == -1 { 0 } else { -1 }));
                            }
                            if ui.add(Button::new("+ collection").small()).clicked() {
                                acts.push(Do::Dialog(Dialog::AddTo(id)));
                            }
                            if approved && ui.add(Button::new(if reported { "take the report back" } else { "report" }).small().danger()).clicked() {
                                acts.push(report_or_take_back(id, reported));
                            }
                        }
                    });
                });
                // the tags, by their kind
                for (title, pick) in [("creator", "creator:"), ("character", "character:"), ("series", "series:"), ("meta", "meta:"), ("general", "")] {
                    let known = ["creator:", "character:", "series:", "meta:"];
                    let tags: Vec<(&String, &u64)> = detail.tags.iter().filter(|(tag, _)| if pick.is_empty() { !known.iter().any(|k| tag.starts_with(k)) } else { tag.starts_with(pick) }).collect();
                    if tags.is_empty() {
                        continue;
                    }
                    kit::section(ui, title, |_| {}, |ui| {
                        egui::Frame::NONE.inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 8 }).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (tag, count) in tags {
                                let row = kit::tag_row(ui, &tag.replace('_', " "), Some(&commas(*count)), false, false, false).response;
                                if row.clicked() {
                                    acts.push(Do::Tag(tag.clone(), 0));
                                }
                                if let Some(at) = row.secondary_clicked().then(|| row.interact_pointer_pos()).flatten() {
                                    acts.push(Do::TagMenu(tag.clone(), at));
                                }
                            }
                        });
                    });
                }
                kit::card(ui, 14.0, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    kit::say(ui, "about", 14.0, BOLD, t.text);
                    let mut rows = match &post.item {
                        Some(item) if item.kind == "story" => {
                            let mut rows = vec![("id", post_name(post.id)), ("kind", "story".to_string()), ("site", item.site.clone()), ("words", commas(item.words)), ("chapters", commas(item.chapters.max(1) as u64))];
                            if !item.rating.is_empty() {
                                rows.push(("rating", item.rating.clone()));
                            }
                            if !item.published.is_empty() {
                                rows.push(("published", item.published.chars().take(10).collect()));
                            }
                            rows
                        }
                        Some(item) => {
                            let mut rows = vec![("id", post_name(post.id)), ("kind", "game".to_string())];
                            for (name, value) in [("engine", &item.engine), ("version", &item.version), ("site", &item.site)] {
                                if !value.is_empty() {
                                    rows.push((name, value.clone()));
                                }
                            }
                            rows
                        }
                        None => vec![("id", format!("#{}", post.id)), ("size", size_words(post.size)), ("kind", post.mime.clone())],
                    };
                    if let (Some(w), Some(h)) = (post.width, post.height) {
                        rows.push(("pixels", format!("{w}\u{d7}{h}")));
                    }
                    if let Some(length) = length_of(&post) {
                        rows.push(("length", length));
                    }
                    if let Some(posted) = &post.posted {
                        rows.push(("posted", posted.chars().take(10).collect()));
                    }
                    for (name, value) in rows {
                        ui.horizontal(|ui| {
                            kit::say(ui, name, 12.5, REGULAR, t.muted);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| kit::say(ui, &value, 12.5, SEMIBOLD, t.text));
                        });
                    }
                    for source in &detail.sources {
                        let link = ui.add(Button::new(&clip(source, 54)).link().small());
                        kit::tooltip(ui, &link, "copy this address");
                        if link.clicked() {
                            crate::clip::text(ui.ctx(), source.clone(), "address copied");
                        }
                    }
                });
                ui.add_space(16.0);
            });
        });
        ground(ui, content, t);
        let stage = content.shrink(12.0);
        if post.item.is_some() {
            return self.item_ui(ui, stage, &post, t, acts);
        }
        let pressed = ui.interact(stage, Id::unique("site-post-stage"), Sense::click());
        if pressed.clicked() {
            self.pause_toggle(&post);
        }
        if pressed.double_clicked() {
            acts.push(Do::FullFrom(post.id));
        }
        if let Some(place) = pressed.secondary_clicked().then(|| pressed.interact_pointer_pos()).flatten() {
            acts.push(Do::PostMenu(post.clone(), place));
        }
        let painter = ui.painter().with_clip_rect(stage);
        match self.picture(&post, &ctx) {
            Some(texture) => fit(&painter, &texture, stage),
            None => kit::skeleton_block(ui, Id::unique("site-post-stage-loading"), picture_box(&post, stage), 10.0, false),
        }
        self.controls(ui, stage, &post);
    }

    fn collections_page(&mut self, ui: &mut Ui, t: &Tokens, acts: &mut Vec<Do>) {
        let me = self.account.as_ref().and_then(|a| a.user.as_ref()).map(|u| u.id);
        ui.horizontal(|ui| {
            kit::say(ui, "collections", 20.0, 800.0, t.text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.someone && ui.add(Button::new("new collection").primary().icon(&kit::icon::PLUS)).clicked() {
                    acts.push(Do::Dialog(Dialog::Collection { id: None, name: String::new(), description: String::new(), public: false }));
                }
            });
        });
        let (mine, others): (Vec<&Collection>, Vec<&Collection>) = self.collections.iter().partition(|c| Some(c.owner) == me);
        let mut wanted: Vec<String> = Vec::new();
        for (title, list, own) in [("yours", mine, true), ("shared by others", others, false)] {
            if list.is_empty() && !own {
                continue;
            }
            kit::card(ui, 14.0, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                kit::say(ui, title, 14.0, BOLD, t.text);
                if list.is_empty() {
                    kit::say(ui, "none yet: a collection is a set of posts you put together, kept to yourself or shown to everyone", 12.5, REGULAR, t.muted);
                }
                for c in list {
                    egui::Frame::NONE.fill(t.card_soft).corner_radius(paint::corner(12.0)).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (spot, _) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::hover());
                            ui.painter().rect_filled(spot, 10.0, t.card);
                            if let Some(cover_of) = &c.cover {
                                match self.thumb(cover_of) {
                                    Some(Some(texture)) => cover(ui.painter(), &texture, spot, 10.0),
                                    Some(None) => {}
                                    None => wanted.push(cover_of.sha256.clone()),
                                }
                            }
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                kit::say(ui, &c.name, 14.0, BOLD, t.text);
                                let by = if own { String::new() } else { format!(" \u{b7} by {}", c.owner_name) };
                                kit::say(ui, &format!("{} post{}{by} \u{b7} {}", commas(c.count), if c.count == 1 { "" } else { "s" }, if c.public { "public" } else { "private" }), 12.0, REGULAR, t.muted);
                                if !c.description.is_empty() {
                                    kit::say(ui, &clip(&c.description, 120), 12.0, REGULAR, t.muted);
                                }
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if own {
                                    if ui.add(Button::new("delete").small().danger()).clicked() {
                                        acts.push(Do::Dialog(Dialog::Ask(format!("Delete the collection \u{201c}{}\u{201d}? Its posts stay in the booru.", c.name), Ask::DeleteCollection(c.id))));
                                    }
                                    if ui.add(Button::new("edit").small()).clicked() {
                                        acts.push(Do::Dialog(Dialog::Collection { id: Some(c.id), name: c.name.clone(), description: c.description.clone(), public: c.public }));
                                    }
                                } else if ui.add(Button::new(&format!("{}'s page", c.owner_name)).small().link()).clicked() {
                                    acts.push(Do::Go(Page::User(c.owner)));
                                }
                                if ui.add(Button::new("open").small().primary()).clicked() {
                                    acts.push(Do::Go(Page::Collection(c.id)));
                                }
                            });
                        });
                    });
                }
            });
        }
        let ctx = ui.ctx().clone();
        let wanted: Vec<&str> = wanted.iter().map(String::as_str).collect();
        self.want_thumbs(&wanted, &ctx);
    }

    fn person_page(&mut self, ui: &mut Ui, t: &Tokens, acts: &mut Vec<Do>) {
        let signed = self.signed();
        let Some((person, requests)) = &self.person else {
            let area = ui.available_rect_before_wrap().shrink2(vec2(18.0, 18.0));
            kit::skeleton_lines(ui, Id::unique("site-person-loading"), Rect::from_min_size(area.min, vec2(area.width().min(560.0), area.height())), 12);
            return;
        };
        let person = match person {
            Ok(p) => p,
            Err(e) => {
                kit::empty(ui, e);
                return;
            }
        };
        kit::card(ui, 16.0, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let (spot, _) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::hover());
                avatar(ui, spot, self.avatars.get(&person.id).cloned().flatten().as_ref(), &person.name, t);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    kit::say(ui, &person.name, 22.0, 800.0, t.text);
                    kit::say(ui, &format!("{} \u{b7} joined {}", person.role, days_ago(person.created_ms)), 12.5, REGULAR, t.muted);
                    if !person.bio.is_empty() {
                        kit::paragraph(ui, &person.bio);
                    }
                    if person.is_me && ui.add(Button::new("edit in settings").small()).clicked() {
                        acts.push(Do::Go(Page::Settings));
                    }
                    if !person.is_me && signed {
                        self.friends.person_button(ui, person.id, &person.name);
                    }
                });
            });
        });
        kit::card(ui, 14.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            kit::say(ui, "collections", 14.0, BOLD, t.text);
            if person.collections.is_empty() {
                kit::say(ui, "none to show", 12.5, REGULAR, t.muted);
            }
            for c in &person.collections {
                ui.horizontal(|ui| {
                    if ui.add(Button::new(&c.name).small()).clicked() {
                        acts.push(Do::Go(Page::Collection(c.id)));
                    }
                    kit::say(ui, &format!("{} post{}", commas(c.count), if c.count == 1 { "" } else { "s" }), 12.0, REGULAR, t.muted);
                });
            }
        });
        // the owner on this computer runs the library: nobody to ask
        let local = self.account.as_ref().and_then(|a| a.user.as_ref()).is_some_and(|u| u.local);
        if person.is_me && !local {
            kit::card(ui, 14.0, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                ui.horizontal(|ui| {
                    kit::say(ui, "subscription requests", 14.0, BOLD, t.text);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(Button::new("ask for one").small().primary()).clicked() {
                            acts.push(Do::Dialog(Dialog::Request { site: String::new(), query: String::new(), note: String::new() }));
                        }
                    });
                });
                kit::say(ui, "Ask the library's owner to follow something: a site and what to search there.", 12.5, REGULAR, t.muted);
                for r in requests {
                    ui.horizontal(|ui| {
                        let (words, state) = match r.status {
                            SubRequestStatus::Pending => ("waiting", kit::page::State::Waiting),
                            SubRequestStatus::Accepted => ("accepted", kit::page::State::Good),
                            SubRequestStatus::Denied => ("declined", kit::page::State::Failed),
                        };
                        kit::state_pill(ui, words, state);
                        kit::say(ui, &format!("{}: {}", r.site, r.query), 13.0, SEMIBOLD, t.text);
                        if !r.note.is_empty() {
                            kit::say(ui, &clip(&r.note, 60), 12.0, REGULAR, t.muted);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let pending = r.status == SubRequestStatus::Pending;
                            if ui.add(Button::new(if pending { "take back" } else { "clear" }).small().link()).clicked() {
                                acts.push(Do::Dialog(Dialog::Ask(format!("Remove the request for \u{201c}{}\u{201d}?", r.query), Ask::TakeBack(r.id))));
                            }
                        });
                    });
                }
            });
        }
    }

    fn settings_page(&mut self, ui: &mut Ui, t: &Tokens, acts: &mut Vec<Do>) {
        self.account_settings(ui, t, acts);
        if self.signed() {
            ui.add_space(16.0);
            self.friends.ui(ui, t);
        }
        if self.access.as_ref().is_some_and(|a| a.may_edit) {
            ui.add_space(16.0);
            self.access_settings(ui, t);
        }
        // `stream mode`: kept with the app, not the account
        ui.add_space(16.0);
        self.stream_card.ui(ui, t, &mut self.stream_suggest);
        ui.add_space(16.0);
        self.ambient_card(ui, t);
        ui.add_space(16.0);
        let finder = crate::stream::booru_finder(self.booru.clone());
        if let Some(said) = self.stream_card.builder_ui(ui, t, &mut self.stream_suggest, Some(finder)) {
            self.say(said, false);
        }
    }

    /// Who may open which page (the owner, and admins while let): each
    /// page's lowest role, and who may change these.
    /// What the settings say of the server's colours.
    fn colour_words(&self) -> Option<String> {
        let p = self.colour_progress.0.as_ref()?;
        let n = |v: u64| {
            let s = v.to_string();
            let mut out = String::new();
            for (i, ch) in s.chars().enumerate() {
                if i > 0 && (s.len() - i).is_multiple_of(3) {
                    out.push(',');
                }
                out.push(ch);
            }
            out
        };
        Some(match p.state.as_str() {
            "working" | "starting" => {
                let pct = if p.all > 0 { p.done as f64 / p.all as f64 * 100.0 } else { 0.0 };
                format!(
                    "The server is working out the colours of the library ({} of {} files, {:.0}%), newest first. Posts it has not reached yet are worked out by this app from their thumbnails, so the colour may take a moment to settle.",
                    n(p.done),
                    n(p.all),
                    pct
                )
            }
            "done" => format!("The server has worked out the colours of the library ({} files); new posts get theirs as they arrive.", n(p.done)),
            _ => return None,
        })
    }

    /// The ambient colour is an experiment: on when the server has it on
    /// (`/api/access`) and this person turned it on.
    pub fn ambient_offered(&self) -> bool {
        self.access.as_ref().is_some_and(|a| a.rules.features.iter().any(|f| f.id == "ambient" && f.on))
    }

    fn ambient_on(&self) -> bool {
        self.layout.ambient && self.ambient_offered()
    }

    /// The theme the booru is drawn in this frame, with the ambient colour
    /// in it when it is on (see `ambient`), and the glow in the corner.
    pub fn themed(&mut self, base: &Tokens, ctx: &Context) -> (Tokens, Option<(egui::Color32, f32)>) {
        let on = self.ambient_on();
        self.ambient.frame(base, on, self.layout.ambient_strength, self.layout.ambient_glow, ctx)
    }

    /// `ambient colour` (the web booru's settings card of that name).
    fn ambient_card(&mut self, ui: &mut Ui, t: &Tokens) {
        if !self.ambient_offered() {
            return;
        }
        let ctx = ui.ctx().clone();
        if !self.colour_asking && self.colour_progress.1.elapsed() >= Duration::from_secs(4) {
            self.colour_asking = true;
            self.run(&ctx, |b| Msg::ColourProgress(b.colour_progress().ok()));
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        let before = self.layout.clone();
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "ambient colour (experiment)", 14.0, BOLD, t.text);
            kit::say_wrapped(ui, "The background takes the hue the posts on screen lean to, kept dark so everything stays clear, and changes with them as you scroll or search. Black, white and grey are left out. Kept with this app's settings.", 12.5, REGULAR, t.muted);
            kit::checkbox(ui, &mut self.layout.ambient, "colour the background from the posts on screen");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.add_enabled_ui(self.layout.ambient, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        kit::say(ui, "strength", 12.5, SEMIBOLD, t.muted);
                        let mut strength = f32::from(self.layout.ambient_strength);
                        if kit::slider(ui, &mut strength, 10.0..=100.0, None).changed() {
                            self.layout.ambient_strength = strength.round().clamp(10.0, 100.0) as u8;
                        }
                        kit::say(ui, &format!("{}%", self.layout.ambient_strength), 12.5, REGULAR, t.muted);
                    });
                });
            });
            ui.add_enabled_ui(self.layout.ambient, |ui| {
                kit::checkbox(ui, &mut self.layout.ambient_glow, "a glow of the second colour on screen in the corner");
            });
            // what the server is doing: a first run over a large library
            // takes a while, and the colour is faint until it is done
            if let Some(words) = self.colour_words() {
                kit::say_wrapped(ui, &words, 12.5, SEMIBOLD, t.text_soft);
            }
        });
        if self.layout != before {
            set_layout(self.layout.clone());
        }
    }

    fn access_settings(&mut self, ui: &mut Ui, t: &Tokens) {
        use hyrust_api_types::Role;
        const ROLES: [(Role, &str); 6] = [(Role::Guest, "everyone"), (Role::Unverified, "waiting accounts"), (Role::User, "users"), (Role::Moderator, "moderators"), (Role::Admin, "admins"), (Role::Owner, "the owner")];
        let Some(info) = self.access.clone() else { return };
        let Some(draft) = self.access_draft.as_mut() else { return };
        let owner = self.account.as_ref().and_then(|a| a.user.as_ref()).is_some_and(|u| u.role == "owner") || self.access.as_ref().is_some_and(|a| a.rules.editors == Role::Owner);
        let mut save = false;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "who may open what", 14.0, BOLD, t.text);
            kit::say_wrapped(ui, "Each page opens to the role chosen and those above it. A page closed to someone leaves their rail, and the server refuses what lies behind it (collections, favourites, the experiments). Devices is this computer's own server, in the app.", 12.5, REGULAR, t.muted);
            // the labels' column as wide as the longest, within reason
            let label_w = draft.pages.iter().map(|r| r.label.as_str()).chain(["who may change these"]).map(|l| text::line(ui.ctx(), l, 12.5, SEMIBOLD, t.text, text::NORMAL).size().x).fold(0.0_f32, f32::max).clamp(160.0, (ui.available_width() - 200.0).max(160.0));
            for rule in &mut draft.pages {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (rect, _) = ui.allocate_exact_size(vec2(label_w, 24.0), Sense::hover());
                    let g = text::line(ui.ctx(), &rule.label, 12.5, SEMIBOLD, t.text, text::NORMAL);
                    ui.painter().with_clip_rect(rect).galley(pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, t.text);
                    let mut at = ROLES.iter().position(|r| r.0 == rule.role).unwrap_or(0);
                    if kit::select(ui, &format!("access-{}", rule.page), &mut at, &ROLES.map(|r| r.1), 180.0) {
                        rule.role = ROLES[at].0;
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let (rect, _) = ui.allocate_exact_size(vec2(label_w, 24.0), Sense::hover());
                let g = text::line(ui.ctx(), "who may change these", 12.5, SEMIBOLD, t.text, text::NORMAL);
                ui.painter().with_clip_rect(rect).galley(pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, t.text);
                const EDITORS: [(Role, &str); 2] = [(Role::Admin, "admins and the owner"), (Role::Owner, "the owner only")];
                let mut at = usize::from(draft.editors == Role::Owner);
                if owner {
                    if kit::select(ui, "access-editors", &mut at, &EDITORS.map(|r| r.1), 180.0) {
                        draft.editors = EDITORS[at].0;
                    }
                } else {
                    kit::say(ui, EDITORS[at].1, 12.5, REGULAR, t.muted);
                }
            });
            let changed = *draft != info.rules;
            ui.horizontal(|ui| {
                if ui.add(Button::new("revert").small().enabled(changed)).clicked() {
                    *draft = info.rules.clone();
                }
                save = ui.add(Button::new("save").primary().small().enabled(changed)).clicked();
            });
        });
        if save {
            let rules = draft.clone();
            self.access_draft = None;
            self.run(ui.ctx(), move |b| match b.set_access(&rules) {
                Ok(a) => Msg::Access(Some(a)),
                Err(_) => Msg::Access(b.access().ok()),
            });
            self.say("page access saved", false);
        }
    }

    fn account_settings(&mut self, ui: &mut Ui, t: &Tokens, acts: &mut Vec<Do>) {
        let ctx = ui.ctx().clone();
        let Some(account) = self.account.clone() else {
            kit::card(ui, 16.0, |ui| {
                kit::say(ui, "account", 14.0, BOLD, t.text);
                kit::say(ui, if self.someone { "reading your account\u{2026}" } else { "You are looking as a guest: sign in for favourites, collections, a blacklist and a profile." }, 12.5, REGULAR, t.muted);
                if !self.someone && ui.add(Button::new("sign in").primary()).clicked() {
                    self.sign_in = true;
                }
            });
            return;
        };
        let user = account.user.clone();
        if !self.forms.loaded {
            self.forms = Forms { loaded: true, name: user.as_ref().map(|u| u.name.clone()).unwrap_or_default(), bio: account.profile.bio.clone(), blacklist: account.profile.blacklist.join("\n"), follows: account.profile.follows.join("\n"), ..Forms::default() };
        }
        let local = user.as_ref().is_some_and(|u| u.local);
        if let Some(u) = &user {
            self.want_avatar(u.id, &ctx);
        }
        let busy = self.busy;
        // the account: the picture, the name, the words about you
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            kit::say(ui, "account", 14.0, BOLD, t.text);
            ui.horizontal(|ui| {
                let (spot, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
                let name = user.as_ref().map(|u| u.name.clone()).unwrap_or_default();
                avatar(ui, spot, user.as_ref().and_then(|u| self.avatars.get(&u.id).cloned().flatten()).as_ref(), &name, t);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    kit::say(ui, &name, 18.0, 800.0, t.text);
                    ui.horizontal(|ui| {
                        if ui.add(Button::new("choose a picture\u{2026}").small().enabled(!busy)).clicked() {
                            // the computer's own file chooser, only ever from this press
                            match crate::choose::one(crate::choose::owner(), "Choose a picture", "Pictures", "*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp") {
                                // read, then the cropper chooses the part of it
                                Ok(Some(path)) => self.run(&ctx, move |_| Msg::ForCrop(read_for_crop(&path))),
                                Ok(None) => {}
                                Err(e) => self.say(e, true),
                            }
                        }
                        if account.profile.has_avatar && ui.add(Button::new("remove it").small().link()).clicked() {
                            acts.push(Do::Dialog(Dialog::Ask("Remove your picture?".to_string(), Ask::DeleteAvatar)));
                        }
                        if let Some(u) = &user
                            && ui.add(Button::new("my page").small().link()).clicked()
                        {
                            acts.push(Do::Go(Page::User(u.id)));
                        }
                    });
                });
            });
            if local {
                ui.horizontal(|ui| {
                    kit::labelled(ui, "name (this library asks for no sign-in: this is what the person at it is called)", |ui| Field::new(&mut self.forms.name).width(280.0).show(ui));
                });
                let name = self.forms.name.trim().to_string();
                if ui.add(Button::new("save the name").small().enabled(!busy && !name.is_empty() && user.as_ref().is_some_and(|u| u.name != name))).clicked() {
                    self.act(&ctx, true, move |b| b.set_name(&name).map(|_| "name saved".to_string()).map_err(|e| e.to_string()));
                }
            }
            kit::labelled(ui, "about you", |ui| kit::text_area(ui, &mut self.forms.bio, "a few words others see on your page", None, 3));
            let bio = self.forms.bio.trim().to_string();
            if ui.add(Button::new("save").small().primary().enabled(!busy && bio != account.profile.bio)).clicked() {
                acts.push(Do::Profile(ProfilePatch { bio: Some(bio), ..ProfilePatch::default() }, "saved"));
            }
        });
        // what is left out, and what is followed
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(12.0, 10.0);
            kit::say(ui, "blacklist and following", 14.0, BOLD, t.text);
            kit::say_wrapped(ui, "One tag a line. A post with a blacklisted tag is left out of every listing. New posts with a followed tag are marked \u{201c}new\u{201d}.", 12.5, REGULAR, t.muted);
            let half = ((ui.available_width() - 12.0) / 2.0).max(140.0);
            ui.horizontal_top(|ui| {
                for (title, text_, hint) in [("blacklist", &mut self.forms.blacklist, "gore"), ("following", &mut self.forms.follows, "creator:someone")] {
                    ui.allocate_ui_with_layout(vec2(half, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        kit::say(ui, title, 12.5, BOLD, t.text);
                        let r = kit::text_area(ui, text_, hint, Some(half), 5);
                        self.lines.under(ui.ctx(), &r, text_, Sep::Lines, false);
                    });
                }
            });
            let (blacklist, follows) = (lines_of(&self.forms.blacklist), lines_of(&self.forms.follows));
            let dirty = blacklist != account.profile.blacklist || follows != account.profile.follows;
            ui.horizontal(|ui| {
                if ui.add(Button::new("save").small().primary().enabled(!busy && dirty)).clicked() {
                    acts.push(Do::Profile(ProfilePatch { blacklist: Some(blacklist), follows: Some(follows), ..ProfilePatch::default() }, "saved"));
                    self.stale = true;
                }
                if ui.add(Button::new("mark what is new as seen").small()).clicked() {
                    self.seen_before = now_ms();
                    acts.push(Do::Profile(ProfilePatch { follows_seen_ms: Some(self.seen_before), ..ProfilePatch::default() }, "marked as seen"));
                }
            });
        });
        if !local {
            kit::card(ui, 16.0, |ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                kit::say(ui, "password", 14.0, BOLD, t.text);
                ui.horizontal(|ui| {
                    kit::labelled(ui, "the password now", |ui| Field::new(&mut self.forms.old).password().width(240.0).show(ui));
                    kit::labelled(ui, "a new one", |ui| Field::new(&mut self.forms.new).password().width(240.0).show(ui));
                });
                if ui.add(Button::new("change the password").small().enabled(!busy && !self.forms.old.is_empty() && self.forms.new.len() >= 8)).clicked() {
                    let (old, new) = (std::mem::take(&mut self.forms.old), std::mem::take(&mut self.forms.new));
                    self.act(&ctx, false, move |b| b.change_password(&old, &new).map(|()| "password changed".to_string()).map_err(|e| e.to_string()));
                }
                kit::say(ui, "At least 8 characters.", 12.0, REGULAR, t.muted);
            });
            kit::card(ui, 16.0, |ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                kit::say(ui, "account recovery", 14.0, BOLD, t.text);
                kit::say(ui, if account.has_recovery_code { "You have a recovery code. Making a new one ends the old one." } else { "A recovery code is the way back in if the password is forgotten. It is shown once." }, 12.5, REGULAR, t.muted);
                if let Some(code) = self.forms.code.clone() {
                    ui.horizontal(|ui| {
                        let g = text::mono(ui.ctx(), &code, 15.0, BOLD, t.text, text::MONO_NORMAL, 0.0);
                        let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                        ui.painter().galley(rect.min, g, t.text);
                        if ui.add(Button::new("copy").small()).clicked() {
                            crate::clip::text(ui.ctx(), code.clone(), "code copied");
                        }
                        if ui.add(Button::new("I have kept it").small().primary()).clicked() {
                            self.forms.code = None;
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        kit::labelled(ui, "your password", |ui| Field::new(&mut self.forms.for_code).password().width(240.0).show(ui));
                    });
                    if ui.add(Button::new(if account.has_recovery_code { "make a new code" } else { "make a recovery code" }).small().enabled(!busy && !self.forms.for_code.is_empty())).clicked() {
                        let password = std::mem::take(&mut self.forms.for_code);
                        self.busy = true;
                        self.run(&ctx, move |b| Msg::Code(b.recovery_code(&password).map_err(|e| e.to_string())));
                    }
                }
            });
        }
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            kit::say(ui, "searching", 14.0, BOLD, t.text);
            for line in [
                "tag another_tag: posts with both (underscores for the spaces inside a tag)",
                "-tag: posts without it        ~tag ~other: posts with either",
                "creator:name, character:name, series:name, meta:name: tags of that kind",
                "red*: any tag that begins so        rating:safe: by rating",
                "order:score, order:random, order:size: another order",
            ] {
                kit::say(ui, line, 12.5, REGULAR, t.muted);
            }
        });
    }

    // ----------------------------------------------------- menus, dialogs
    fn menus(&mut self, ctx: &Context, acts: &mut Vec<Do>) {
        // the account pill's
        // `openAcct`: an account's pages, its recovery if it has none, the
        // settings, and signing out; a guest signs in
        let user = self.account.as_ref().and_then(|a| a.user.clone());
        let favourites = self.account.as_ref().map_or(0, |a| a.favourites.len());
        let favourites_label = if favourites > 0 { format!("favourites  {}", commas(favourites as u64)) } else { "favourites".to_string() };
        let mut sections = Vec::new();
        let mut what: Vec<Option<Do>> = Vec::new();
        if let Some(u) = &user {
            sections.push(MenuSection { title: None, items: vec![MenuItem::new("my page"), MenuItem::new("home"), MenuItem::new(&favourites_label), MenuItem::new("my collections")] });
            what.extend([Some(Do::Go(Page::User(u.id))), Some(Do::Go(Page::Home)), Some(Do::Go(Page::Favourites)), Some(Do::Go(Page::Collections))]);
            if !u.local && !self.account.as_ref().is_some_and(|a| a.has_recovery_code) {
                sections.push(MenuSection { title: None, items: vec![MenuItem::new("set up account recovery  !")] });
                what.push(Some(Do::Go(Page::Settings)));
            }
        }
        sections.push(MenuSection { title: None, items: vec![MenuItem::new("settings")] });
        what.push(Some(Do::Go(Page::Settings)));
        if user.as_ref().is_some_and(|u| !u.local) {
            sections.push(MenuSection { title: None, items: vec![MenuItem::new("sign out").danger()] });
            what.push(Some(Do::SignOut));
        } else if !self.someone {
            sections.push(MenuSection { title: None, items: vec![MenuItem::new("sign in"), MenuItem::new("sign up")] });
            what.extend([Some(Do::SignIn), Some(Do::SignUp)]);
        }
        if let Some((section, item)) = kit::context_menu(ctx, Id::unique("site-account-menu"), &sections) {
            let at = sections[..section].iter().map(|s| s.items.len()).sum::<usize>() + item;
            if let Some(Some(act)) = what.get_mut(at).map(Option::take) {
                acts.push(act);
            }
        }
        // a post's
        if let Some(post) = self.post_menu.clone() {
            let favourite = self.is_favourite(post.id);
            let title = post_name(post.id);
            let account = self.account.as_ref();
            let signed = account.is_some_and(|a| a.user.is_some());
            let approved = account.is_some_and(|a| a.approved);
            let voted = account.map_or(0, |a| if a.up.contains(&post.id) { 1 } else if a.down.contains(&post.id) { -1 } else { 0 });
            let reported = account.is_some_and(|a| a.reported.contains(&post.id));
            let listed = self.lists().then(|| self.listing.posts.iter().position(|p| p.id == post.id)).flatten();
            // what each line does, beside the lines
            let mut first = Vec::new();
            let mut what = Vec::new();
            if let Some(at) = listed {
                first.push(MenuItem::new("open"));
                what.push(Do::View(at));
            }
            first.push(MenuItem::new("open its page"));
            what.push(Do::Go(Page::Post(post.id)));
            first.push(MenuItem::new("open the picture in the browser"));
            what.push(Do::Browse(post.sha256.clone()));
            let copies = crate::clip::post_lines(&post, self.plays(&post));
            for (take, label) in &copies {
                first.push(MenuItem::new(label));
                what.push(Do::Copy(post.clone(), *take));
            }
            let mut sections = vec![MenuSection { title: Some(&title), items: first }];
            let mut more = Vec::new();
            if signed {
                let mut items = vec![MenuItem::new(if favourite { "take out of favourites" } else { "favourite" })];
                more.push(Do::Favourite(post.id, !favourite));
                if approved {
                    items.push(MenuItem::new(if voted == 1 { "take back the vote up" } else { "vote up" }));
                    more.push(Do::Vote(post.id, if voted == 1 { 0 } else { 1 }));
                    items.push(MenuItem::new(if voted == -1 { "take back the vote down" } else { "vote down" }));
                    more.push(Do::Vote(post.id, if voted == -1 { 0 } else { -1 }));
                }
                items.push(MenuItem::new("add to a collection\u{2026}"));
                more.push(Do::Dialog(Dialog::AddTo(post.id)));
                sections.push(MenuSection { title: None, items });
                let mut last = Vec::new();
                if !crate::stream::Scope::Booru.blurred(post.id) {
                    last.push(MenuItem::new("blacklist its tags\u{2026}"));
                    more.push(Do::Dialog(Dialog::Blacklist { post: post.id, tags: None, added: Vec::new() }));
                }
                if approved {
                    last.push(MenuItem::new(if reported { "take the report back\u{2026}" } else { "report\u{2026}" }).danger());
                    more.push(report_or_take_back(post.id, reported));
                }
                if !last.is_empty() {
                    sections.push(MenuSection { title: None, items: last });
                }
            } else if !self.someone {
                sections.push(MenuSection { title: None, items: vec![MenuItem::new("sign in to favourite, collect and blacklist")] });
                more.push(Do::SignIn);
            }
            what.extend(more);
            if let Some((section, item)) = kit::context_menu(ctx, Id::unique("site-post-menu"), &sections) {
                let at = sections[..section].iter().map(|s| s.items.len()).sum::<usize>() + item;
                if at < what.len() {
                    acts.push(what.swap_remove(at));
                }
            }
        }
        // a tag's
        if let Some(tag) = self.tag_menu.clone() {
            let shown = tag.replace('_', " ");
            let lower = tag.trim().to_lowercase();
            let same_tag = |t: &str| t == lower;
            let followed = self.account.as_ref().is_some_and(|a| a.profile.follows.iter().any(|f| same_tag(f)));
            let blacklisted = self.account.as_ref().is_some_and(|a| a.profile.blacklist.iter().any(|f| same_tag(f)));
            let sections = [
                MenuSection { title: Some(&shown), items: vec![MenuItem::new("search only this"), MenuItem::new("add to the search"), MenuItem::new("leave it out of the search")] },
                MenuSection { title: None, items: vec![MenuItem::new(if followed { "stop following" } else { "follow" }).enabled(self.someone), MenuItem::new(if blacklisted { "take off my blacklist" } else { "blacklist" }).danger().enabled(self.someone)] },
                MenuSection { title: None, items: vec![MenuItem::new("copy the tag")] },
            ];
            match kit::context_menu(ctx, Id::unique("site-tag-menu"), &sections) {
                Some((0, 0)) => acts.push(Do::Tag(tag, 0)),
                Some((0, 1)) => acts.push(Do::Tag(tag, 1)),
                Some((0, _)) => acts.push(Do::Tag(tag, -1)),
                Some((1, 0)) => acts.push(Do::Follow(tag)),
                Some((1, _)) => acts.push(Do::Blacklist(tag)),
                Some((2, _)) => crate::clip::text(ctx, tag, "tag copied"),
                _ => {}
            }
        }
    }

    fn dialogs(&mut self, ctx: &Context, t: &Tokens) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let busy = self.busy;
        let keep;
        match &mut dialog {
            Dialog::Collection { id, name, description, public } => {
                let head = if id.is_some() { "edit the collection" } else { "a new collection" };
                let ((save, cancel), dismissed) = kit::dialog(ctx, Id::unique("site-collection"), 460.0, head, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    kit::labelled_field(ui, "name", Field::new(name));
                    kit::labelled(ui, "what it is", |ui| kit::text_area(ui, description, "", None, 3));
                    kit::checkbox(ui, public, "public: everyone can see it");
                    ui.horizontal(|ui| (ui.add(Button::new("save").primary().enabled(!busy && !name.trim().is_empty())).clicked(), ui.add(Button::new("cancel")).clicked())).inner
                });
                if save {
                    let (id, body) = (*id, CollectionBody { name: Some(name.trim().to_string()), description: Some(description.trim().to_string()), public: Some(*public) });
                    self.act(ctx, true, move |b| {
                        match id {
                            Some(id) => b.update_collection(id, &body),
                            None => b.create_collection(&body),
                        }
                        .map(|c| format!("saved \u{201c}{}\u{201d}", c.name))
                        .map_err(|e| e.to_string())
                    });
                }
                keep = !(save || cancel || dismissed);
            }
            Dialog::AddTo(post) => {
                let post = *post;
                let me = self.account.as_ref().and_then(|a| a.user.as_ref()).map(|u| u.id);
                let mine: Vec<(u64, String, bool)> = self.collections.iter().filter(|c| Some(c.owner) == me).map(|c| (c.id, c.name.clone(), c.files.contains(&post))).collect();
                let mut new = false;
                let ((picked, close), dismissed) = kit::dialog(ctx, Id::unique("site-add-to"), 420.0, "add to a collection", |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let mut picked = None;
                    if mine.is_empty() {
                        kit::say(ui, "You have no collections yet.", 12.5, REGULAR, t.muted);
                    }
                    for (id, name, inside) in &mine {
                        let mut on = *inside;
                        if kit::checkbox(ui, &mut on, name).clicked() {
                            picked = Some((*id, on));
                        }
                    }
                    ui.horizontal(|ui| {
                        if ui.add(Button::new("+ new collection")).clicked() {
                            new = true;
                        }
                        (picked, ui.add(Button::new("done").primary()).clicked())
                    })
                    .inner
                });
                if new {
                    self.dialog = Some(Dialog::NewWith { post, name: String::new() });
                    return;
                }
                if let Some((id, on)) = picked {
                    if let Some(c) = self.collections.iter_mut().find(|c| c.id == id) {
                        c.files.retain(|f| *f != post);
                        if on {
                            c.files.push(post);
                        }
                    }
                    self.act(ctx, true, move |b| {
                        let (one, none): ([u32; 1], [u32; 0]) = ([post], []);
                        if on { b.collection_files(id, &one, &none) } else { b.collection_files(id, &none, &one) }
                    }.map(|c| format!("{} \u{201c}{}\u{201d}", if on { "added to" } else { "taken out of" }, c.name)).map_err(|e| e.to_string()));
                }
                keep = !(close || dismissed);
                if self.collections.is_empty() {
                    self.read_collections(ctx);
                }
            }
            Dialog::Report { post, reason, tags } => {
                // `reportPost`: one of the post's tags at least, when it has any
                let picked: Vec<String> = tags.iter().flatten().filter(|(_, on)| *on).map(|(t, _)| t.clone()).collect();
                let ready = tags.as_ref().is_some_and(|all| all.is_empty() || !picked.is_empty());
                let ((send, cancel), dismissed) = kit::dialog(ctx, Id::unique("site-report"), 480.0, &format!("Report post #{post}"), |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    match tags.as_mut() {
                        None => {
                            kit::say(ui, "reading the post's tags\u{2026}", 12.5, REGULAR, t.muted);
                        }
                        Some(all) => {
                            let first = if all.is_empty() { "This post has no tags to pick from. " } else { "Pick the tags that are the trouble: one at least. " };
                            kit::paragraph(ui, &format!("{first}You will not see the post again once it is reported. The staff can also remove it for everyone, or hide everything with one of its tags from you."));
                            if !all.is_empty() {
                                egui::ScrollArea::vertical().id_salt("site-report-tags").max_height(240.0).show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    for (tag, on) in all.iter_mut() {
                                        kit::checkbox(ui, on, tag);
                                    }
                                });
                            }
                        }
                    }
                    kit::labelled_field(ui, "why (optional)", Field::new(reason).hint("what is wrong with it?"));
                    let label = match picked.len() {
                        0 => "report".to_string(),
                        1 => "report (1 tag)".to_string(),
                        n => format!("report ({n} tags)"),
                    };
                    ui.horizontal(|ui| (ui.add(Button::new(&label).primary().enabled(!busy && ready)).clicked(), ui.add(Button::new("cancel")).clicked())).inner
                });
                let mut reason_cut = reason.trim().to_string();
                if let Some((cut, _)) = reason_cut.char_indices().nth(300) {
                    reason_cut.truncate(cut);
                }
                if send && ready {
                    let (post, report) = (*post, NewReport { reason: reason_cut, tags: picked });
                    self.act(ctx, true, move |b| b.report(post, Some(&report)).map(|()| "reported: thank you".to_string()).map_err(|e| e.to_string()));
                    // you will not see it again: out of the listing now
                    self.listing.posts.retain(|p| p.id != post);
                    if self.open_post().is_none() {
                        (self.viewing, self.full) = (None, false);
                    }
                }
                keep = !(send && ready || cancel || dismissed);
            }
            Dialog::Blacklist { post: _, tags, added } => {
                let had: Vec<String> = self.account.as_ref().map(|a| a.profile.blacklist.clone()).unwrap_or_default();
                let ((save, cancel), dismissed) = kit::dialog(ctx, Id::unique("site-blacklist"), 640.0, "Blacklist tags", |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    kit::paragraph(ui, "Click a tag of this post to put it on your blacklist. Posts with a blacklisted tag are left out of your listings.");
                    let half = (ui.available_width() - 12.0) / 2.0;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        // this post's tags: a click moves one across
                        ui.allocate_ui(vec2(half, 260.0), |ui| {
                            ui.set_width(half);
                            kit::say(ui, "this post's tags", 12.0, BOLD, t.muted);
                            egui::ScrollArea::vertical().id_salt("site-bl-from").max_height(240.0).show(ui, |ui| {
                                ui.set_width(half - 8.0);
                                match tags.as_ref() {
                                    None => {
                                        kit::say(ui, "reading\u{2026}", 12.5, REGULAR, t.muted);
                                    }
                                    Some(all) => {
                                        let left: Vec<&String> = all.iter().filter(|x| !had.contains(x) && !added.contains(x)).collect();
                                        if left.is_empty() {
                                            kit::say(ui, if all.is_empty() { "this post has no tags" } else { "every tag of this post is on your blacklist" }, 12.5, REGULAR, t.muted);
                                        }
                                        ui.horizontal_wrapped(|ui| {
                                            for tag in left {
                                                if ui.add(Button::new(&tag.replace('_', " ")).small()).clicked() {
                                                    added.insert(0, tag.clone());
                                                }
                                            }
                                        });
                                    }
                                }
                            });
                        });
                        // your blacklist: the new ones go back with a click
                        ui.allocate_ui(vec2(half, 260.0), |ui| {
                            ui.set_width(half);
                            kit::say(ui, "your blacklist", 12.0, BOLD, t.muted);
                            egui::ScrollArea::vertical().id_salt("site-bl-to").max_height(240.0).show(ui, |ui| {
                                ui.set_width(half - 8.0);
                                if added.is_empty() && had.is_empty() {
                                    kit::say(ui, "nothing blacklisted yet", 12.5, REGULAR, t.muted);
                                }
                                ui.horizontal_wrapped(|ui| {
                                    let mut back = None;
                                    for (i, tag) in added.iter().enumerate() {
                                        let chip = ui.add(Button::new(&tag.replace('_', " ")).small().on(true));
                                        kit::tooltip(ui, &chip, "take it off again");
                                        if chip.clicked() {
                                            back = Some(i);
                                        }
                                    }
                                    if let Some(i) = back {
                                        added.remove(i);
                                    }
                                    for tag in &had {
                                        ui.add(Button::new(&tag.replace('_', " ")).small().enabled(false));
                                    }
                                });
                            });
                        });
                    });
                    ui.horizontal(|ui| {
                        if !added.is_empty() {
                            kit::say(ui, &format!("{} to add", added.len()), 12.0, REGULAR, t.muted);
                        }
                        (ui.add(Button::new("save").primary().enabled(!busy && !added.is_empty())).clicked(), ui.add(Button::new("cancel")).clicked())
                    })
                    .inner
                });
                if save && !added.is_empty() {
                    let n = added.len();
                    let list: Vec<String> = had.iter().cloned().chain(added.iter().cloned()).collect();
                    let said = if n == 1 { "1 tag blacklisted" } else { "tags blacklisted" };
                    self.apply(Do::Profile(ProfilePatch { blacklist: Some(list), ..ProfilePatch::default() }, said), ctx);
                    // out of the post, and the search again without them
                    (self.viewing, self.full, self.stale, self.forms.loaded) = (None, false, true, false);
                    if matches!(self.page, Page::Post(_)) {
                        self.go(Page::Posts, ctx);
                    }
                }
                keep = !(save && !added.is_empty() || cancel || dismissed);
            }
            Dialog::Crop(crop) => {
                let ((apply, cancel), dismissed) = kit::dialog(ctx, Id::unique("site-crop"), 400.0, "Profile picture", |ui| {
                    ui.spacing_mut().item_spacing.y = 12.0;
                    kit::paragraph(ui, "Drag the picture into place. The circle is what people will see.");
                    // .cstage: square, rounded, on the ink colour
                    let side = ui.available_width();
                    let scale = side / Crop::STAGE;
                    let (stage, press) = ui.allocate_exact_size(vec2(side, side), Sense::click_and_drag());
                    if press.dragged() {
                        let d = press.drag_delta() / scale;
                        (crop.x, crop.y) = (crop.x + d.x, crop.y + d.y);
                        crop.fit();
                    }
                    if press.hovered() {
                        let wheel = ui.input(|i| i.smooth_scroll_delta.y);
                        if wheel != 0.0 {
                            ui.input_mut(|i| i.smooth_scroll_delta.y = 0.0);
                            let about = press.hover_pos().map(|p| (p - stage.center()) / scale);
                            crop.zoom(crop.z * (wheel * 0.0015).exp(), about);
                        }
                    }
                    let grabbing = press.dragged();
                    let _ = press.on_hover_cursor(if grabbing { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
                    let painter = ui.painter().with_clip_rect(stage);
                    painter.rect_filled(stage, kit::paint::corner(12.0), t.viewer_bg);
                    let (w, h) = crop.size();
                    let k = Crop::base(w, h) * crop.z * scale;
                    let shown = Rect::from_center_size(stage.center() + vec2(crop.x, crop.y) * scale, vec2(w * k, h * k));
                    painter.image(crop.texture.id(), shown, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    // .cring: a white ring, and the rest dimmed
                    let r = side * Crop::RING / 2.0;
                    let wide = side * 1.5;
                    painter.circle_stroke(stage.center(), r + wide / 2.0, Stroke::new(wide, kit::tokens::rgba(38, 40, 48, 0.68)));
                    painter.circle_stroke(stage.center(), r - 1.5, Stroke::new(3.0, Color32::WHITE));
                    // .czoom
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        kit::say(ui, "zoom", 13.0, REGULAR, t.text);
                        let mut z = crop.z;
                        if kit::slider(ui, &mut z, 1.0..=5.0, Some(ui.available_width())).changed() {
                            crop.zoom(z, None);
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if ui.add(Button::new("reset")).clicked() {
                            (crop.x, crop.y) = (0.0, 0.0);
                            crop.zoom(1.0, None);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let apply = ui.add(Button::new("apply").primary().enabled(!busy)).clicked();
                            (apply, ui.add(Button::new("cancel")).clicked())
                        })
                        .inner
                    })
                    .inner
                });
                if apply {
                    match crop.png() {
                        Ok(png) => self.act(ctx, true, move |b| b.set_avatar(png).map(|()| "picture set".to_string()).map_err(|e| e.to_string())),
                        Err(e) => self.say(format!("that picture could not be used: {e}"), true),
                    }
                }
                keep = !(apply || cancel || dismissed);
            }
            Dialog::NewWith { post, name } => {
                let ((make, cancel), dismissed) = kit::dialog(ctx, Id::unique("site-new-with"), 420.0, "New collection", |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    kit::say(ui, "Private until you make it public.", 12.5, REGULAR, t.muted);
                    kit::labelled_field(ui, "name", Field::new(name).hint("what is it for?"));
                    ui.horizontal(|ui| (ui.add(Button::new("make it").primary().enabled(!busy && !name.trim().is_empty())).clicked(), ui.add(Button::new("cancel")).clicked())).inner
                });
                let ready = make && !name.trim().is_empty();
                if ready {
                    let (post, body) = (*post, CollectionBody { name: Some(name.trim().to_string()), description: None, public: Some(false) });
                    self.act(ctx, true, move |b| {
                        let c = b.create_collection(&body).map_err(|e| e.to_string())?;
                        b.collection_files(c.id, &[post], &[]).map(|c| format!("added to {}", c.name)).map_err(|e| e.to_string())
                    });
                    self.collections.clear();
                }
                keep = !(ready || cancel || dismissed);
            }
            Dialog::Request { site, query, note } => {
                let ((send, cancel), dismissed) = kit::dialog(ctx, Id::unique("site-request"), 460.0, "ask for a subscription", |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    kit::labelled_field(ui, "site", Field::new(site).hint("e621.net"));
                    kit::labelled_field(ui, "what to follow there", Field::new(query).hint("tags, an artist"));
                    kit::labelled(ui, "a note for the owner", |ui| kit::text_area(ui, note, "", None, 2));
                    ui.horizontal(|ui| (ui.add(Button::new("ask").primary().enabled(!busy && !site.trim().is_empty() && !query.trim().is_empty())).clicked(), ui.add(Button::new("cancel")).clicked())).inner
                });
                if send {
                    let body = NewSubRequest { site: site.trim().to_string(), query: query.trim().to_string(), note: note.trim().to_string() };
                    self.act(ctx, true, move |b| b.create_request(&body).map(|()| "asked".to_string()).map_err(|e| e.to_string()));
                }
                keep = !(send || cancel || dismissed);
            }
            Dialog::Ask(words, what) => {
                let ((yes, no), dismissed) = kit::dialog(ctx, Id::unique("site-ask"), 440.0, "are you sure?", |ui| {
                    ui.spacing_mut().item_spacing.y = 12.0;
                    kit::paragraph(ui, words);
                    ui.horizontal(|ui| (ui.add(Button::new("yes").danger().enabled(!busy)).clicked(), ui.add(Button::new("no")).clicked())).inner
                });
                let yes = yes || !busy && kit::dialog_enter(ctx, Id::unique("site-ask"));
                if yes {
                    match what.clone() {
                        Ask::DeleteCollection(id) => {
                            self.act(ctx, true, move |b| b.delete_collection(id).map(|()| "collection deleted".to_string()).map_err(|e| e.to_string()));
                            if self.page == Page::Collection(id) {
                                self.go(Page::Collections, ctx);
                            }
                        }
                        Ask::DeleteAvatar => self.act(ctx, true, |b| b.delete_avatar().map(|()| "picture removed".to_string()).map_err(|e| e.to_string())),
                        Ask::TakeBack(id) => self.act(ctx, true, move |b| b.delete_request(id).map(|()| "request removed".to_string()).map_err(|e| e.to_string())),
                        Ask::Unreport(id) => self.act(ctx, true, move |b| b.report(id, None).map(|()| "report taken back".to_string()).map_err(|e| e.to_string())),
                    }
                }
                keep = !(yes || no || dismissed);
            }
        }
        if keep {
            self.dialog = Some(dialog);
        }
    }
}

// --------------------------------------------------------------- pieces

/// The card a listing or a picture lies in.
fn ground(ui: &Ui, rect: Rect, t: &Tokens) {
    let painter = ui.painter();
    painter.add(paint::shadow_shape(rect, RADIUS, t.shadow[1]));
    painter.add(paint::shadow_shape(rect, RADIUS, t.shadow[0]));
    painter.rect(rect, paint::corner(RADIUS), t.card, Stroke::new(1.0, t.line), StrokeKind::Inside);
}

/// A picture whole inside `rect`.
/// For a page that takes the arrow keys itself. egui moves the keyboard
/// focus with them (a button gets it, and then Space clicks that button and
/// `egui_wants_keyboard_input` stays true); unless a text field has the
/// keys, nothing is given the focus. True while a text field has them.
fn hold_keys(ctx: &Context) -> bool {
    if ctx.text_edit_focused() {
        return true;
    }
    ctx.memory_mut(|m| {
        m.move_focus(egui::FocusDirection::None);
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    false
}

/// Something that moves (a video, a GIF or any animation): `.badge.fmt`,
/// its format in a dark pill from `at` (its bottom left), a camera before
/// it for a video and a speaker after it where there is sound. `None` for
/// a still.
fn format_badge(painter: &egui::Painter, ctx: &Context, post: &Post, at: Pos2, t: &Tokens) -> Option<Rect> {
    let moving = post.is_video() || post.frames.unwrap_or(0) > 1 || post.duration.unwrap_or(0.0) > 0.0;
    if !moving {
        return None;
    }
    let name = post.extension.trim_start_matches('.').to_ascii_uppercase();
    let name = if name.is_empty() { "VIDEO".to_string() } else { name };
    let g = text::line(ctx, &name, 10.5, BOLD, Color32::WHITE, 1.2);
    let (camera, sound) = (post.is_video(), post.has_audio);
    let w = 12.0 + g.size().x + if camera { 16.0 } else { 0.0 } + if sound { 16.0 } else { 0.0 };
    let pill = Rect::from_min_max(pos2(at.x, at.y - 20.0), pos2(at.x + w, at.y));
    painter.rect_filled(pill, 6.0, Color32::from_black_alpha(165));
    let mut x = pill.left() + 6.0;
    if camera {
        kit::icon::paint(painter, &kit::icon::VIDEO, pos2(x + 6.0, pill.center().y), t.accent);
        x += 16.0;
    }
    painter.galley(pos2(x, pill.center().y - g.size().y / 2.0), g.clone(), Color32::WHITE);
    x += g.size().x + 4.0;
    if sound {
        kit::icon::paint(painter, &kit::icon::SOUND, pos2(x + 6.0, pill.center().y), t.accent);
    }
    Some(pill)
}

/// What a post is called: "post #12", or a game's or story's own number
/// ("story #5"), not the large one the booru gives it.
fn post_name(id: u32) -> String {
    match id >> 30 {
        3 => format!("story #{}", id & 0x3FFF_FFFF),
        2 => format!("game #{}", id & 0x3FFF_FFFF),
        _ => format!("post #{id}"),
    }
}

/// The deep colours a game's or story's card takes, by its title.
const ITEM_GROUNDS: [Color32; 6] = [
    Color32::from_rgb(0x3b, 0x2a, 0x5c),
    Color32::from_rgb(0x1f, 0x4a, 0x48),
    Color32::from_rgb(0x5a, 0x27, 0x38),
    Color32::from_rgb(0x22, 0x38, 0x5e),
    Color32::from_rgb(0x44, 0x45, 0x1f),
    Color32::from_rgb(0x5a, 0x33, 0x20),
];

/// What a game's or story's post is, in a small pill: its mark and word.
fn item_mark(painter: &egui::Painter, ctx: &Context, post: &Post, at: Pos2) -> Option<Rect> {
    let item = post.item.as_ref()?;
    let story = item.kind == "story";
    let g = text::line(ctx, if story { "STORY" } else { "GAME" }, 10.0, BOLD, Color32::WHITE, 1.2);
    let pill = Rect::from_min_size(at, vec2(g.size().x + 30.0, 20.0));
    painter.rect_filled(pill, 10.0, Color32::from_black_alpha(160));
    kit::icon::paint(painter, &kit::icon::Icon { size: 12.0, ..if story { kit::icon::BOOK } else { kit::icon::GAMEPAD } }, pos2(pill.left() + 11.0, pill.center().y), Color32::WHITE);
    painter.galley(pos2(pill.left() + 21.0, pill.center().y - g.size().y / 2.0), g, Color32::WHITE);
    Some(pill)
}

/// A game's or story's card where a picture would be: a colour of its
/// own, what it is, its title, who made it, and (with room) its summary
/// and numbers. Veiled (stream mode blurs it): its colour and mark alone.
fn item_card(painter: &egui::Painter, ctx: &Context, rect: Rect, post: &Post, t: &Tokens, veiled: bool, radius: f32) {
    let Some(item) = &post.item else { return };
    let story = item.kind == "story";
    let h = item.title.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    let ground = ITEM_GROUNDS[(h % 6) as usize];
    let deep = ground.lerp_to_gamma(Color32::BLACK, 0.45);
    let r = radius.min(rect.height() / 2.0);
    let r8 = r as u8;
    // its ground: the colour at the top, deeper at the foot
    painter.rect_filled(Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + r)), egui::CornerRadius { nw: r8, ne: r8, sw: 0, se: 0 }, ground);
    let mid = Rect::from_min_max(pos2(rect.left(), rect.top() + r), pos2(rect.right(), rect.bottom() - r));
    let mut mesh = egui::Mesh::default();
    for (y, c) in [(mid.top(), ground), (mid.bottom(), deep)] {
        mesh.colored_vertex(pos2(mid.left(), y), c);
        mesh.colored_vertex(pos2(mid.right(), y), c);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    painter.add(mesh);
    painter.rect_filled(Rect::from_min_max(pos2(rect.left(), rect.bottom() - r), rect.max), egui::CornerRadius { nw: 0, ne: 0, sw: r8, se: r8 }, deep);
    painter.rect_stroke(rect, r, Stroke::new(1.0, Color32::from_white_alpha(18)), StrokeKind::Inside);
    let small = rect.width() < 110.0;
    let icon = if story { kit::icon::BOOK } else { kit::icon::GAMEPAD };
    if veiled || small {
        let side = (rect.width().min(rect.height()) * 0.36).clamp(14.0, 96.0);
        kit::icon::paint(painter, &kit::icon::Icon { size: side, ..icon }, rect.center(), Color32::from_white_alpha(if veiled { 90 } else { 200 }));
        return;
    }
    let pad = (rect.width() * 0.08).clamp(10.0, 28.0);
    let inner = rect.shrink(pad);
    let top = item_mark(painter, ctx, post, inner.min).map_or(inner.top(), |p| p.bottom() + pad * 0.6);
    // the title, as large as the card is
    let size = (rect.width() / 11.0).clamp(13.0, 30.0);
    let title = text::clipped(ctx, if item.title.is_empty() { "Untitled" } else { &item.title }, size, BOLD, Color32::WHITE, 1.2, inner.width(), 4);
    painter.galley(pos2(inner.left(), top), title.clone(), Color32::WHITE);
    let mut y = top + title.size().y + size * 0.35;
    if !item.by.is_empty() {
        let by = text::clipped(ctx, &format!("by {}", item.by), (size * 0.55).max(11.0), SEMIBOLD, Color32::from_white_alpha(200), 1.3, inner.width(), 1);
        painter.galley(pos2(inner.left(), y), by.clone(), Color32::WHITE);
        y += by.size().y + size * 0.5;
    }
    // the numbers along the foot
    let foot = if story {
        format!("{} words \u{b7} {} chapter{}", commas(item.words), item.chapters.max(1), if item.chapters.max(1) == 1 { "" } else { "s" })
    } else {
        item.site.clone()
    };
    let fsize = (size * 0.5).max(10.5);
    let fg = text::clipped(ctx, &foot, fsize, SEMIBOLD, Color32::from_white_alpha(170), 1.2, inner.width(), 1);
    let foot_y = inner.bottom() - fg.size().y;
    painter.galley(pos2(inner.left(), foot_y), fg, Color32::WHITE);
    // the summary in the room between, when there is room
    let line_h = fsize * 1.25 * 1.45;
    let rows = ((foot_y - pad * 0.6 - y) / line_h).floor();
    if rows >= 1.0 && !item.summary.trim().is_empty() {
        let words = item.summary.split_whitespace().collect::<Vec<_>>().join(" ");
        let g = text::clipped(ctx, &words, fsize * 1.25, REGULAR, Color32::from_white_alpha(215), 1.45, inner.width(), rows as usize);
        painter.galley(pos2(inner.left(), y), g, Color32::WHITE);
    }
    let _ = t;
}

/// The order a post's tags are listed in: who made it, who is in it,
/// what it is from, what, then the rest, the file's own last.
fn kind_rank(tag: &str) -> usize {
    const KINDS: [&str; 8] = ["creator:", "character:", "series:", "copyright:", "species:", "meta:", "rating:", "source:"];
    match KINDS.iter().position(|k| tag.starts_with(k)) {
        Some(i) if i < 5 => i,
        Some(i) => i + 1,
        None => 5,
    }
}

fn fit(painter: &egui::Painter, texture: &egui::TextureHandle, rect: Rect) {
    let size = texture.resolution_vec2();
    if size.x > 0.0 && size.y > 0.0 {
        let scale = (rect.width() / size.x).min(rect.height() / size.y);
        painter.image(texture.id(), Rect::from_center_size(rect.center(), size * scale), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
}

/// Where a post's picture will be in `rect`, by its size when the post
/// says it, for its stand-in while it loads.
fn picture_box(post: &hyrust_client::booru::Post, rect: Rect) -> Rect {
    match (post.width, post.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => {
            let size = vec2(w as f32, h as f32);
            Rect::from_center_size(rect.center(), size * (rect.width() / size.x).min(rect.height() / size.y))
        }
        _ => Rect::from_center_size(rect.center(), rect.size() * 0.8),
    }
}

/// A picture covering `rect`, its corners rounded.
fn cover(painter: &egui::Painter, texture: &egui::TextureHandle, rect: Rect, radius: f32) {
    let size = texture.resolution_vec2();
    if size.x > 0.0 && size.y > 0.0 {
        let scale = (rect.width() / size.x).max(rect.height() / size.y);
        let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(rect.width() / (size.x * scale), rect.height() / (size.y * scale)));
        painter.add(egui::epaint::RectShape::filled(rect, paint::corner(radius), Color32::WHITE).with_texture(texture.id(), uv));
    }
}

/// A person's picture, or the first letter of their name.
fn avatar(ui: &Ui, spot: Rect, texture: Option<&egui::TextureHandle>, name: &str, t: &Tokens) {
    let painter = ui.painter();
    match texture {
        Some(texture) => cover(painter, texture, spot, spot.height() / 2.0),
        None => {
            paint::gradient(painter, spot, spot.height() / 2.0, 135.0, t.grad.0, t.grad.1);
            let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            let g = text::line(ui.ctx(), &letter, spot.height() * 0.42, 800.0, Color32::WHITE, 1.2);
            painter.galley(spot.center() - g.size() / 2.0, g, Color32::WHITE);
        }
    }
}

/// A heart about `centre`, `r` to its sides.
fn heart(painter: &egui::Painter, centre: Pos2, r: f32, ink: Color32) {
    let lobe = r * 0.55;
    painter.circle_filled(centre + vec2(-lobe * 0.9, -lobe * 0.45), lobe, ink);
    painter.circle_filled(centre + vec2(lobe * 0.9, -lobe * 0.45), lobe, ink);
    painter.add(egui::Shape::convex_polygon(vec![centre + vec2(-r * 1.02, -lobe * 0.1), centre + vec2(r * 1.02, -lobe * 0.1), centre + vec2(0.0, r * 1.05)], ink, Stroke::NONE));
}

/// `.list` layout: a post as a row, its thumbnail then what it is.
/// A post as a row (`cellInfo`): the picture, what it is, and its tags
/// (`Some(None)`: not shown, as for a blurred post; `None`: still coming).
fn list_row(ui: &mut Ui, size: egui::Vec2, post: &Post, picture: Option<(egui::TextureId, egui::Vec2)>, length: Option<&str>, tags: Option<Option<&[String]>>, t: &Tokens) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let h = paint::fade(ui.ctx(), response.id.with("h"), response.hovered(), 0.12);
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect(rect, 12.0, paint::lerp(t.card_soft, t.card_hover, h), Stroke::new(1.0, t.line), StrokeKind::Inside);
    let spot = Rect::from_min_size(rect.min + vec2(6.0, 6.0), vec2(rect.height() - 12.0, rect.height() - 12.0));
    if let Some((id, pixels)) = picture.filter(|p| p.1.x > 0.0 && p.1.y > 0.0) {
        let scale = (spot.width() / pixels.x).max(spot.height() / pixels.y);
        let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(spot.width() / (pixels.x * scale), spot.height() / (pixels.y * scale)));
        painter.add(egui::epaint::RectShape::filled(spot, paint::corner(8.0), Color32::WHITE).with_texture(id, uv));
    }
    let x = spot.right() + 14.0;
    let name = post.item.as_ref().map_or_else(|| format!("#{}", post.id), |i| i.title.clone());
    let g = text::line(ui.ctx(), &name, 14.0, BOLD, t.text, text::NORMAL);
    painter.galley(pos2(x, rect.top() + 14.0), g, t.text);
    let mut words = hover_words(post);
    if let Some(length) = length {
        words.push_str(&format!(" \u{b7} {length}"));
    }
    if let Some(when) = post.posted.as_deref().filter(|p| p.len() >= 10) {
        words.push_str(&format!(" \u{b7} {}", &when[..10]));
    }
    let g = text::line(ui.ctx(), &words, 12.5, REGULAR, t.muted, text::NORMAL);
    painter.galley(pos2(x, rect.top() + 34.0), g, t.muted);
    // its tags, creators first, at most 40
    let line = match tags {
        Some(Some(tags)) if !tags.is_empty() => {
            let mut shown: Vec<&String> = tags.iter().collect();
            shown.sort_by(|a, b| kind_rank(a).cmp(&kind_rank(b)).then_with(|| a.cmp(b)));
            let mut line = shown.iter().take(40).map(|t| t.split_once(':').map_or(t.as_str(), |(_, n)| n).replace('_', " ")).collect::<Vec<_>>().join(", ");
            if tags.len() > 40 {
                line.push_str(&format!("  +{} more", tags.len() - 40));
            }
            line
        }
        Some(Some(_)) => "no tags".to_string(),
        Some(None) => "tags not shown for a blurred post".to_string(),
        None => String::new(),
    };
    if !line.is_empty() {
        let room = rect.right() - x - 12.0;
        let g = text::line(ui.ctx(), &line, 12.0, REGULAR, t.text, text::NORMAL);
        let p = painter.with_clip_rect(Rect::from_min_max(pos2(x, rect.top()), pos2(x + room.max(0.0), rect.bottom())));
        p.galley(pos2(x, rect.top() + 56.0), g, t.text);
    }
    response
}

/// `tipMeta`: the number, then the format, pixels, size, length, sound and
/// day.
fn tip_meta(post: &Post) -> String {
    if let Some(item) = &post.item {
        return format!("{}  {}", item.title, hover_words(post));
    }
    let mut bits = vec![post.extension.trim_start_matches('.').to_uppercase()];
    if let (Some(w), Some(h)) = (post.width, post.height) {
        bits.push(format!("{w}\u{d7}{h}"));
    }
    bits.push(format!("{:.1} MB", post.size as f64 / 1_048_576.0));
    if let Some(d) = post.duration.filter(|d| *d > 0.0) {
        bits.push(format!("{}:{:02}", d as u64 / 60, d as u64 % 60));
    }
    if post.has_audio {
        bits.push("sound".to_string());
    }
    if let Some(when) = post.posted.as_deref().filter(|p| p.len() >= 10) {
        bits.push(when[..10].to_string());
    }
    bits.retain(|b| !b.is_empty());
    format!("#{}  {}", post.id, bits.join(" \u{b7} "))
}

/// What a post is, in a line: its kind, its pixels, its size.
fn hover_words(post: &Post) -> String {
    if let Some(item) = &post.item {
        let mut bits = vec![item.kind.clone()];
        // whose it is is not said of one stream mode blurs
        if !item.by.is_empty() && !crate::stream::Scope::Booru.blurred(post.id) {
            bits.push(format!("by {}", item.by));
        }
        if item.kind == "story" {
            bits.push(format!("{} words", commas(item.words)));
            bits.push(format!("{} chapter{}", item.chapters.max(1), if item.chapters.max(1) == 1 { "" } else { "s" }));
        }
        return bits.join(" \u{b7} ");
    }
    let kind = post.extension.trim_start_matches('.').to_string();
    match (post.width, post.height) {
        (Some(w), Some(h)) => format!("{kind} \u{b7} {w}\u{d7}{h} \u{b7} {}", size_words(post.size)),
        _ => format!("{kind} \u{b7} {}", size_words(post.size)),
    }
}

/// A video's length as m:ss, or GIF for a moving picture.
pub fn length_of(post: &Post) -> Option<String> {
    match post.duration {
        Some(seconds) if post.is_video() => Some(format!("{}:{:02}", seconds as u64 / 60, seconds as u64 % 60)),
        _ if post.mime == "image/gif" => Some("GIF".to_string()),
        _ => None,
    }
}

fn clip(text_: &str, most: usize) -> String {
    if text_.chars().count() <= most { text_.to_string() } else { format!("{}\u{2026}", text_.chars().take(most).collect::<String>()) }
}

fn days_ago(ms: u64) -> String {
    let days = now_ms().saturating_sub(ms) / 86_400_000;
    match days {
        0 => "today".to_string(),
        1 => "yesterday".to_string(),
        n if n < 60 => format!("{n} days ago"),
        n if n < 730 => format!("{} months ago", n / 30),
        n => format!("{} years ago", n / 365),
    }
}

/// The state colour a sync word is said in, for the frame's pill.
pub fn sync_state(site: &Site) -> (&'static str, kit::page::State) {
    match site.sync {
        Sync::Live => ("in sync", kit::page::State::Good),
        Sync::Connecting => ("connecting", kit::page::State::Waiting),
        Sync::Lost => ("out of sync", kit::page::State::Failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A post's details as the booru sends them, with only its id and one tag.
    fn detail_of(id: u32) -> PostDetail {
        serde_json::from_value(serde_json::json!({ "id": id, "sha256": "ab", "mime": "image/png", "size": 1, "extension": ".png", "tags": { "tree": 3 } })).expect("a detail")
    }

    #[test]
    fn kept_details_are_used_and_the_oldest_go() {
        let mut cache = DetailCache::default();
        cache.asked.insert(1);
        cache.keep(1, detail_of(1));
        // kept, and no longer counted as being fetched
        assert!(cache.fresh(1).is_some());
        assert!(!cache.asked.contains(&1));
        assert!(cache.fresh(2).is_none());
        for id in 2..=(DETAIL_KEPT as u32 + 5) {
            cache.keep(id, detail_of(id));
        }
        assert_eq!(cache.kept.len(), DETAIL_KEPT);
        // the first ones kept were the ones let go
        assert!(cache.fresh(1).is_none());
        assert!(cache.fresh(DETAIL_KEPT as u32 + 5).is_some());
    }

    #[test]
    fn the_cropper_takes_the_square_under_the_circle() {
        let ctx = egui::Context::default();
        let texture = ctx.load_texture("t", egui::ColorImage::filled([2, 2], Color32::WHITE), egui::TextureOptions::LINEAR);
        let mut c = Crop { picture: std::sync::Arc::new(image::RgbaImage::new(1000, 500)), texture, z: 1.0, x: 0.0, y: 0.0 };
        // at zoom 1 the short side fills the circle: the middle 500 square
        let (l, t, s) = c.source();
        assert!((l - 250.0).abs() < 0.01 && t.abs() < 0.01 && (s - 500.0).abs() < 0.01);
        // it cannot be dragged up or down, only as far as the picture goes sideways
        (c.x, c.y) = (1000.0, 50.0);
        c.fit();
        let k = Crop::base(1000.0, 500.0);
        assert!((c.x - 250.0 * k).abs() < 0.01 && c.y == 0.0);
        assert!(c.source().0.abs() < 0.01);
        // zoom 2 about the middle: a 250 square
        (c.x, c.y) = (0.0, 0.0);
        c.zoom(2.0, None);
        assert!((c.source().2 - 250.0).abs() < 0.01);
        assert!(c.png().is_ok_and(|png| png.starts_with(&[0x89, b'P', b'N', b'G'])));
    }

    /// Only travel aimed at the controls wakes them: a stir, a wander
    /// across the picture or a zigzag does not; a deliberate move does.
    #[test]
    fn only_an_aimed_move_wakes() {
        let button = Rect::from_min_size(pos2(1580.0, 16.0), vec2(104.0, 34.0));
        let start = std::time::Instant::now();
        let frame = |n: u32| start + std::time::Duration::from_millis(16 * u64::from(n));
        let run = |steps: &[(Pos2, egui::Vec2)]| {
            let mut aim = Aim::default();
            steps.iter().enumerate().any(|(n, (at, d))| aim.feel(Some(*at), *d, &[button], frame(n as u32)))
        };
        // towards the button, 12 points a frame from the middle
        let from = pos2(800.0, 500.0);
        let way = (button.center() - from).normalized() * 12.0;
        let toward: Vec<(Pos2, egui::Vec2)> = (1..=8).map(|i| (from + way * i as f32, way)).collect();
        assert!(run(&toward));
        // the same distance across the bottom of the picture
        let across: Vec<(Pos2, egui::Vec2)> = (1..=8).map(|i| (pos2(400.0 + 12.0 * i as f32, 900.0), vec2(12.0, 0.0))).collect();
        assert!(!run(&across));
        // a hand bumping the mouse: small moves back and forth
        let jitter: Vec<(Pos2, egui::Vec2)> = (1..=40).map(|i| (pos2(800.0, 500.0), if i % 2 == 0 { way } else { -way })).collect();
        assert!(!run(&jitter));
        // resting on it
        assert!(run(&[(button.center(), egui::Vec2::ZERO)]));
    }

    #[test]
    fn a_post_says_how_long_it_is() {
        let post = |duration, mime: &str| Post { id: 1, item: None, sha256: String::new(), extension: String::new(), mime: mime.into(), size: 0, width: None, height: None, duration, up: 0, down: 0, posted: None, frames: None, has_audio: false, colour: None };
        assert_eq!(length_of(&post(Some(72.4), "video/mp4")).as_deref(), Some("1:12"));
        assert_eq!(length_of(&post(None, "image/gif")).as_deref(), Some("GIF"));
        assert_eq!(length_of(&post(None, "image/png")), None);
    }

    #[test]
    fn a_kick_or_ban_is_known_by_its_words() {
        assert_eq!(kept_out_words("api error 403: You are banned from this Hyrust for good."), Some("You are banned from this Hyrust for good."));
        assert!(kept_out_words("api error 403: approval needed").is_none());
        assert!(kept_out_words("api error 500: You are banned").is_none());
    }

    #[test]
    fn tags_are_in_order_numbers_by_value() {
        let got = sorted_tags(vec!["B".into(), "page_10".into(), "a".into(), "page_9".into(), "a".into()]);
        assert_eq!(got, ["a", "b", "page_9", "page_10"]);
    }

    #[test]
    fn lists_are_one_tag_a_line() {
        assert_eq!(lines_of(" Gore \n\n creator:Someone\n"), vec!["gore".to_string(), "creator:someone".to_string()]);
        assert_eq!(clip("abcdef", 3), "abc\u{2026}");
    }
}
