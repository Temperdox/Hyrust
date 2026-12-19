//! Stream mode (`streamMode.ts`): blur pictures, or leave files out
//! entirely, so the app can be shown on a stream or a shared screen
//! without showing what is in it. It is about this screen, not the
//! library, so it is kept with the app's settings.
//!
//! The lists live in profiles: each has a name, a blur list and a hide
//! list, written in e621's search syntax, a line an entry. Any number of
//! profiles can be in use at once, and each has its own switch for each of
//! its lists, so one can blur while another only hides. Which files a list catches is the
//! server's to say (`POST /files/match`); until it has, every file counts
//! as caught, so nothing shows early.
//!
//! Each view keeps its own ([`Scope`]): the files, the booru, Nexus's
//! games and Vellum's stories, whose ids are apart. Every page that draws
//! a picture or a name asks its scope's `blurred` and `hidden`.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};

use eframe::egui::{self, Context};
use hyrust_client::Client;
use serde::{Deserialize, Serialize};

/// How long an answer stands before the server is asked again, so a file
/// tagged since is caught.
const STALE: Duration = Duration::from_secs(30);

/// How long what was caught before a change stands in for the new list's
/// answer; after it, everything is caught as for any answer not in.
const HOLD: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub blur: Vec<String>,
    pub hide: Vec<String>,
    /// Whether this profile's blur list is used while it is ticked: each
    /// profile's own switch, so one can blur while another only hides.
    pub blur_on: bool,
    /// The same for its hide list.
    pub hide_on: bool,
}

impl Default for Profile {
    /// Both lists used: a profile kept before each had its own switches
    /// goes on as it did.
    fn default() -> Self {
        Self { id: String::new(), name: String::new(), blur: Vec::new(), hide: Vec::new(), blur_on: true, hide_on: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mode {
    /// Blur is in force: stream mode is not paused and a profile in use has
    /// its blur switch on. Worked out by [`Mode::sound`], never set.
    pub enabled: bool,
    /// Hide is in force, likewise.
    pub hide_enabled: bool,
    /// How strong the blur is, 4 to 60 (the web page's pixels).
    pub strength: u32,
    /// From before each profile had its own switches: which of the two
    /// switches the status pill turned back on. Read once, by `sound`.
    #[serde(skip_serializing)]
    pub resume: [bool; 2],
    /// Stream mode is off as a whole (the status pill's switch): the
    /// profiles keep their own switches for when it is back on.
    pub paused: bool,
    /// Whether the blur and hide switches are the profiles' own yet. Kept
    /// from before, there were two for all profiles (`enabled`,
    /// `hide_enabled`): `sound` hands them to the profiles once.
    pub per_profile: bool,
    /// The ids of the profiles in use.
    pub active: Vec<String>,
    /// Every profile, in the order they were made. Never empty.
    #[serde(rename = "profile")]
    pub profiles: Vec<Profile>,
}

impl Default for Mode {
    fn default() -> Self {
        Self { enabled: false, hide_enabled: false, strength: 28, resume: [true, false], paused: false, per_profile: false, active: vec!["default".to_string()], profiles: vec![Profile { id: "default".to_string(), name: "default".to_string(), blur: vec!["*".to_string()], ..Profile::default() }] }
    }
}

/// Whether a line is nothing but exclusions (`-tag`, `-( … )`). Such a
/// line turns its list round: everything is caught but what it names.
fn spares_only(line: &str) -> bool {
    let items = parse(line);
    !items.is_empty() && items.iter().all(|it| it.op == Some('-'))
}

/// One list's patterns cleaned up, as they are kept and shown: whitespace
/// collapsed, empty ones dropped, each once. `*` catches all that the
/// other lines catch, so it stands for them; the lines of nothing but
/// exclusions stay beside it, since they still spare. Each pattern is one
/// line.
pub fn clean<S: AsRef<str>>(patterns: &[S]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in patterns {
        let line = p.as_ref().to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() && !out.contains(&line) {
            out.push(line);
        }
    }
    if out.iter().any(|p| p == "*") {
        let mut kept = vec!["*".to_string()];
        kept.extend(out.into_iter().filter(|p| spares_only(p)));
        kept
    } else {
        out
    }
}

/// One list as the lines that are asked of the server. A list with lines
/// of nothing but exclusions catches everything but what those lines name,
/// whatever its other lines say (`*` and `-a`, or `-a` and `-b` on two
/// lines): they become the one line `-a -b`, which is just that.
fn told(list: &[String]) -> Vec<String> {
    let list = clean(list);
    let spare: Vec<&str> = list.iter().filter(|l| spares_only(l)).map(String::as_str).collect();
    if spare.is_empty() { list } else { vec![spare.join(" ")] }
}

/// The lists of several profiles together: a file any of them catches is
/// caught, so one that catches everything (`*`) is all there is to ask.
fn together(lists: impl Iterator<Item = Vec<String>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in lists.flatten() {
        if !out.contains(&line) {
            out.push(line);
        }
    }
    if out.iter().any(|p| p == "*") { vec!["*".to_string()] } else { out }
}

impl Mode {
    /// As it may be kept: a profile always there, only real ones in use.
    pub fn sound(mut self) -> Self {
        self.profiles.retain(|p| !p.id.is_empty());
        if self.profiles.is_empty() {
            (self.profiles, self.active) = (Self::default().profiles, Self::default().active);
        }
        let profiles = &self.profiles;
        self.active.retain(|id| profiles.iter().any(|p| p.id == *id));
        self.active.dedup();
        self.strength = self.strength.clamp(4, 60);
        if self.resume == [false, false] {
            self.resume = [true, false];
        }
        if !self.per_profile {
            // the two switches there were for all profiles become each profile's own:
            // what was on stays on, and what the pill would have turned back on waits for it
            let was_on = self.enabled || self.hide_enabled;
            let [blur, hide] = if was_on { [self.enabled, self.hide_enabled] } else { self.resume };
            for p in &mut self.profiles {
                (p.blur_on, p.hide_on) = (p.blur_on && blur, p.hide_on && hide);
            }
            (self.paused, self.per_profile) = (!was_on, true);
        }
        self.enabled = !self.paused && self.used().any(|p| p.blur_on);
        self.hide_enabled = !self.paused && self.used().any(|p| p.hide_on);
        self
    }

    fn used(&self) -> impl Iterator<Item = &Profile> {
        self.profiles.iter().filter(|p| self.active.contains(&p.id))
    }

    /// The blur lists of the profiles in use, together: those of the
    /// profiles whose own blur switch is on.
    pub fn patterns(&self) -> Vec<String> {
        together(self.used().filter(|p| p.blur_on).map(|p| told(&p.blur)))
    }

    /// The hide lists of the profiles in use, together: those of the
    /// profiles whose own hide switch is on.
    pub fn hide_patterns(&self) -> Vec<String> {
        together(self.used().filter(|p| p.hide_on).map(|p| told(&p.hide)))
    }

    pub fn on(&self) -> bool {
        self.enabled || self.hide_enabled
    }

    /// The status pill's switch: everything off if anything is on,
    /// otherwise back on. The profiles keep their own switches throughout,
    /// so it comes back as it was.
    pub fn toggled(&self) -> Self {
        let now = self.clone().sound();
        Self { paused: now.on(), ..now }.sound()
    }

    /// A new, empty profile that is not in use yet. Gives its id.
    pub fn add_profile(&mut self) -> String {
        let mut n = self.profiles.len() + 1;
        while self.profiles.iter().any(|p| p.name == format!("profile {n}")) {
            n += 1;
        }
        let mut id = format!("p{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()));
        while self.profiles.iter().any(|p| p.id == id) {
            id.push('x');
        }
        self.profiles.push(Profile { id: id.clone(), name: format!("profile {n}"), ..Profile::default() });
        id
    }
}

/// The tags a list's lines name, less those a line only excludes
/// (`-tag`, or anything inside `-( … )`): what `tagQuery.ts`'s `parse`
/// finds, walked the way `useHiddenTag` walks it.
fn named(lines: &[String]) -> Vec<String> {
    let count = |s: &str, c: char| s.chars().filter(|x| *x == c).count();
    let mut out = Vec::new();
    for line in lines {
        // whether each open group is one that excludes
        let mut groups: Vec<bool> = Vec::new();
        for word in line.split_whitespace() {
            let mut raw = word;
            // an opening bracket at the front that the word's own closing ones do not account for
            loop {
                let (not, rest) = match raw.strip_prefix('-').or_else(|| raw.strip_prefix('~')) {
                    Some(rest) if rest.starts_with('(') => (raw.starts_with('-'), rest),
                    _ => (false, raw),
                };
                let Some(inner) = rest.strip_prefix('(') else { break };
                if count(raw, '(') <= count(raw, ')') {
                    break;
                }
                groups.push(not || groups.last().copied().unwrap_or(false));
                raw = inner;
            }
            let mut closing = 0;
            while raw.ends_with(')') && count(raw, ')') > count(raw, '(') {
                closing += 1;
                raw = &raw[..raw.len() - 1];
            }
            if !raw.is_empty() {
                let excluded = raw.len() > 1 && raw.starts_with('-');
                let tag = if raw.len() > 1 && (raw.starts_with('-') || raw.starts_with('~')) { &raw[1..] } else { raw };
                if !excluded && !groups.last().copied().unwrap_or(false) {
                    out.push(tag.to_lowercase().replace('_', " "));
                }
            }
            for _ in 0..closing {
                groups.pop();
            }
        }
    }
    out.sort();
    out.dedup();
    out.retain(|t| t != "*");
    out
}

/// Whether `text` is `pattern`, where `*` in the pattern is anything.
fn like(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = text.strip_prefix(first) else { return false };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else { return rest.is_empty() };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// What one list catches on one server.
#[derive(Default)]
struct Caught {
    /// The server and the list this is the answer for.
    key: String,
    asked: Option<Instant>,
    busy: bool,
    ids: Option<HashSet<u32>>,
    /// What was caught before the list was changed while the app was showing
    /// it, and since when: it stays so until the new answer is in (for
    /// [`HOLD`] at most), so switching stream mode on or saving a list does
    /// not blur or empty the page for the moment the asking takes.
    held: Option<(Held, Instant)>,
}

/// What a list caught before it changed.
enum Held {
    /// It was off, or empty.
    Nothing,
    Ids(HashSet<u32>),
}

impl Caught {
    /// What stands in for the answer, while it does.
    fn standing(&self) -> Option<&Held> {
        self.held.as_ref().filter(|h| h.1.elapsed() < HOLD).map(|h| &h.0)
    }

    /// A list went from `old` to `new` (each: on, its lines): if the new one
    /// has to be asked for, what the old one caught is held until then.
    /// Whether something is held now.
    fn hold(&mut self, old: &(bool, Vec<String>), new: &(bool, Vec<String>)) -> bool {
        let asked = |l: &(bool, Vec<String>)| l.0 && !l.1.is_empty() && l.1[0] != "*";
        if !asked(new) {
            self.held = None;
        } else if !old.0 || old.1.is_empty() {
            self.held = Some((Held::Nothing, Instant::now()));
        } else if old.1[0] == "*" {
            // everything was caught, and stays so
            self.held = None;
        } else if let Some(ids) = &self.ids {
            self.held = Some((Held::Ids(ids.clone()), Instant::now()));
        }
        // (an old list whose own answer was not in yet: what is held for it goes on)
        self.standing().is_some()
    }
}

#[derive(Default)]
struct Live {
    mode: Mode,
    blur: Caught,
    hide: Caught,
    /// The tags the hide lists name, while hiding is on.
    hidden_tags: Vec<String>,
    /// The tags the blur lists name, while blurring is on.
    blurred_tags: Vec<String>,
    /// Counts each change to what is hidden: a page shows its files again.
    hide_epoch: u64,
    /// Counts each change to the blur's strength: blurred copies are made again.
    veil_epoch: u64,
    /// Whether the kept settings have been put in: nothing is held for that
    /// first time, when there is no page yet to keep as it was.
    loaded: bool,
}

/// What a stream mode is about: each keeps its own switches and profiles,
/// and what its lists catch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The management view's files.
    Files,
    Booru,
    /// Nexus's games.
    Nexus,
    /// Vellum's stories.
    Vellum,
}

/// The scope of the view that is open.
static SHOWING: AtomicUsize = AtomicUsize::new(0);

pub fn showing() -> Scope {
    Scope::ALL[SHOWING.load(Ordering::Relaxed)]
}

pub fn show(scope: Scope) {
    SHOWING.store(scope as usize, Ordering::Relaxed);
}

impl Scope {
    pub const ALL: [Scope; 4] = [Scope::Files, Scope::Booru, Scope::Nexus, Scope::Vellum];

    fn live(self) -> &'static RwLock<Live> {
        static LIVE: OnceLock<[RwLock<Live>; 4]> = OnceLock::new();
        &LIVE.get_or_init(|| std::array::from_fn(|_| RwLock::new(Live { mode: Mode::default().sound(), ..Live::default() })))[self as usize]
    }

    /// What it blurs and hides, in a word.
    pub fn things(self) -> &'static str {
        match self {
            Scope::Files => "files",
            Scope::Booru => "posts",
            Scope::Nexus => "games",
            Scope::Vellum => "stories",
        }
    }

    pub fn mode(self) -> Mode {
        self.live().read().expect("stream mode").mode.clone()
    }

    pub fn set(self, mode: Mode) {
        let mode = mode.sound();
        let mut live = self.live().write().expect("stream mode");
        let live = &mut *live;
        let (old_blur, new_blur) = ((live.mode.enabled, live.mode.patterns()), (mode.enabled, mode.patterns()));
        let (old_hide, new_hide) = ((live.mode.hide_enabled, live.mode.hide_patterns()), (mode.hide_enabled, mode.hide_patterns()));
        // a list changed under a page that is showing: what it caught stays
        // so until the new answer is in, and the page is drawn again then
        let waits = live.loaded && old_hide != new_hide && live.hide.hold(&old_hide, &new_hide);
        if live.loaded && old_blur != new_blur {
            live.blur.hold(&old_blur, &new_blur);
        }
        live.loaded = true;
        if old_hide != new_hide && !waits {
            live.hide_epoch += 1;
        }
        if mode.strength != live.mode.strength {
            live.veil_epoch += 1;
        }
        live.hidden_tags = if mode.hide_enabled { named(&mode.hide_patterns()) } else { Vec::new() };
        live.blurred_tags = if mode.enabled { named(&mode.patterns()) } else { Vec::new() };
        live.mode = mode;
    }

    /// (what is hidden, how strongly a picture is blurred): each counts its changes.
    pub fn epochs(self) -> (u64, u64) {
        let live = self.live().read().expect("stream mode");
        (live.hide_epoch, live.veil_epoch)
    }

    /// Whether the picture (and the words) of this one are to be blurred now.
    pub fn blurred(self, id: u32) -> bool {
        let live = self.live().read().expect("stream mode");
        live.mode.enabled && caught(true, &live.mode.patterns(), &live.blur, id)
    }

    /// Whether this one is to be left out of view entirely now.
    pub fn hidden(self, id: u32) -> bool {
        let live = self.live().read().expect("stream mode");
        live.mode.hide_enabled && caught(true, &live.mode.hide_patterns(), &live.hide, id)
    }

    /// Whether this one's name is not to be said: blurred or hidden.
    pub fn covered(self, id: u32) -> bool {
        self.blurred(id) || self.hidden(id)
    }

    /// Whether a tag is one the hide lists name, while hiding is on: such a
    /// tag is not offered as a suggestion, so typing on a shared screen does
    /// not spell out what was hidden. A tag written without a namespace
    /// covers that tag under any namespace.
    pub fn hidden_tag(self, tag: &str) -> bool {
        names(&self.live().read().expect("stream mode").hidden_tags, tag)
    }

    /// Whether a list of tags is to leave this one out: the hide or blur
    /// lists name it, or everything is hidden or blurred.
    pub fn covered_tag(self, tag: &str) -> bool {
        let live = self.live().read().expect("stream mode");
        let all = |on: bool, patterns: Vec<String>| on && patterns.first().is_some_and(|p| p == "*");
        names(&live.hidden_tags, tag) || names(&live.blurred_tags, tag) || all(live.mode.enabled, live.mode.patterns()) || all(live.mode.hide_enabled, live.mode.hide_patterns())
    }

    /// Whether hiding is settled: off, everything, or the server's answer in.
    /// Until it is, every post counts as hidden, so a listing waits for it.
    pub fn hide_ready(self) -> bool {
        let live = self.live().read().expect("stream mode");
        let patterns = live.mode.hide_patterns();
        !live.mode.hide_enabled || patterns.is_empty() || patterns[0] == "*" || live.hide.ids.is_some() || live.hide.standing().is_some()
    }

    /// Something changed on the server: what the lists catch is asked
    /// again at once, not when the answer has gone stale.
    pub fn look_again(self) {
        let mut live = self.live().write().expect("stream mode");
        (live.blur.asked, live.hide.asked) = (None, None);
    }
}

pub fn mode() -> Mode {
    showing().mode()
}

pub fn set(mode: Mode) {
    showing().set(mode);
}

/// [`Scope::hidden_tag`] of the view that is open.
pub fn hidden_tag(tag: &str) -> bool {
    showing().hidden_tag(tag)
}

/// Whether any of the tags a list names is `tag`.
fn names(list: &[String], tag: &str) -> bool {
    if list.is_empty() {
        return false;
    }
    let full = tag.to_lowercase().replace('_', " ");
    let sub = full.split_once(':').map_or(full.as_str(), |(_, sub)| sub);
    list.iter().any(|t| like(t, &full) || (!t.contains(':') && like(t, sub)))
}

fn caught(on: bool, patterns: &[String], caught: &Caught, id: u32) -> bool {
    if !on || patterns.is_empty() {
        return false;
    }
    if patterns[0] == "*" {
        return true;
    }
    // what was caught before a change, while its answer is asked for
    match caught.standing() {
        Some(Held::Nothing) => return false,
        Some(Held::Ids(ids)) => return ids.contains(&id),
        None => {}
    }
    // everything, until the answer is here
    caught.ids.as_ref().is_none_or(|ids| ids.contains(&id))
}

/// Asks a server which of its files a list's lines catch.
pub type Finder = std::sync::Arc<dyn Fn(&[String]) -> Result<Vec<u32>, String> + Send + Sync>;

/// Keep what the management view's, Nexus's and Vellum's lists catch on
/// `server` up to date. Called every frame of any of the three; asks only
/// for one that is on, when a list changed or its answer has gone stale.
pub fn tick(client: &Client, server: &str, ctx: &Context) {
    let files = client.clone();
    Scope::Files.tick_with(server, ctx, std::sync::Arc::new(move |lines: &[String]| files.match_files(lines).map_err(|e| e.to_string())));
    let games = client.clone();
    Scope::Nexus.tick_with(server, ctx, line_finder(move |tag| game_ids(&games, tag)));
    let stories = client.clone();
    Scope::Vellum.tick_with(server, ctx, line_finder(move |tag| story_ids(&stories, tag)));
}

/// A tag of a line as Nexus's and Vellum's searches take it: `None` for a
/// `system:` one, which is about files.
fn term(tag: &str) -> Option<Vec<String>> {
    let tag = tag.trim().replace('_', " ");
    if tag.starts_with("system:") {
        return None;
    }
    Some(if tag == "*" { Vec::new() } else { vec![tag] })
}

/// A search the server says makes no sense finds nothing; one that could
/// not be made is an error (which leaves everything caught).
fn nothing_if_refused<T: Default>(got: hyrust_client::Result<T>) -> Result<T, String> {
    match got {
        Err(hyrust_client::ClientError::Api { status: 400 | 422, .. }) => Ok(T::default()),
        got => got.map_err(|e| e.to_string()),
    }
}

/// How many one page of a search gives at most.
const PAGE: usize = 2000;

/// A list's tag as words to look for in a title, as a view's search box
/// does: a plain word or words (`summer_grove`), not a tag with a namespace
/// (`engine:renpy`) nor a wildcard.
fn title_words(tag: &str) -> Option<String> {
    let words = tag.trim().replace('_', " ");
    (!words.is_empty() && !words.contains(':') && !words.contains('*')).then_some(words)
}

/// The games with a tag, and those a plain word finds by title or developer
/// as Nexus's search box does: a game is known by its name more than by
/// its tags.
fn game_ids(client: &Client, tag: &str) -> Result<Vec<u32>, String> {
    let Some(terms) = term(tag) else { return Ok(Vec::new()) };
    let all = |ask: hyrust_api_types::GameSearch| -> Result<Vec<u32>, String> {
        let mut out = Vec::new();
        loop {
            let ask = hyrust_api_types::GameSearch { offset: out.len(), limit: Some(PAGE), ..ask.clone() };
            let got = nothing_if_refused(client.games(&ask).map(|l| l.games))?;
            let n = got.len();
            out.extend(got.iter().map(|g| g.id as u32));
            if n < PAGE {
                return Ok(out);
            }
        }
    };
    let mut out = all(hyrust_api_types::GameSearch { terms, ..Default::default() })?;
    if let Some(text) = title_words(tag) {
        out.extend(all(hyrust_api_types::GameSearch { text, ..Default::default() })?);
    }
    Ok(out)
}

/// Every story a search finds.
pub fn all_stories(client: &Client, terms: &[String]) -> Result<Vec<hyrust_api_types::StoryCard>, String> {
    let mut out = Vec::new();
    loop {
        let ask = hyrust_api_types::StorySearch { terms: terms.to_vec(), offset: out.len(), limit: Some(PAGE), ..Default::default() };
        let got = nothing_if_refused(client.stories(&ask).map(|l| l.stories))?;
        let n = got.len();
        out.extend(got);
        if n < PAGE {
            return Ok(out);
        }
    }
}

/// The stories with a tag. A story's rating is kept apart from its tags,
/// so `rating:explicit` finds those rated so as well.
fn story_ids(client: &Client, tag: &str) -> Result<Vec<u32>, String> {
    let Some(terms) = term(tag) else { return Ok(Vec::new()) };
    let mut out: Vec<u32> = all_stories(client, &terms)?.iter().map(|s| s.id as u32).collect();
    if let Some(rating) = tag.strip_prefix("rating:") {
        out.extend(all_stories(client, &[])?.iter().filter(|s| crate::vellum::rated(&s.rating, rating)).map(|s| s.id as u32));
    }
    // a plain word finds a story by its title or author as well (not by its summary)
    if let Some(text) = title_words(tag) {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        let mut at = 0;
        loop {
            let ask = hyrust_api_types::StorySearch { text: text.clone(), offset: at, limit: Some(PAGE), ..Default::default() };
            let got = nothing_if_refused(client.stories(&ask).map(|l| l.stories))?;
            at += got.len();
            out.extend(got.iter().filter(|s| titled(&s.title, &s.author, &words)).map(|s| s.id as u32));
            if got.len() < PAGE {
                break;
            }
        }
    }
    Ok(out)
}

/// Whether a title or its author has every one of the words (in lower case).
fn titled(title: &str, author: &str, words: &[String]) -> bool {
    let hay = format!("{title} {author}").to_lowercase();
    words.iter().all(|w| hay.contains(w.as_str()))
}

/// The booru's way of asking (the web booru's `matchLine`): each tag a
/// line names is one `/api/ids` search, and the line is worked out here,
/// so a tag the booru does not know finds nothing without spoiling the
/// rest of the line.
pub fn booru_finder(booru: hyrust_client::booru::Booru) -> Finder {
    line_finder(move |tag| booru.ids(tag).map_err(|e| e.to_string()))
}

/// A way of asking made of one search for each tag: `ask` gives what has
/// it, and the lines are worked out here.
fn line_finder(ask: impl Fn(&str) -> Result<Vec<u32>, String> + Send + Sync + 'static) -> Finder {
    std::sync::Arc::new(move |lines: &[String]| {
        let mut cache: std::collections::HashMap<String, HashSet<u32>> = std::collections::HashMap::new();
        let mut failed = None;
        let mut ids = |tag: &str| -> HashSet<u32> {
            cache
                .entry(tag.to_string())
                .or_insert_with(|| match ask(tag) {
                    Ok(found) => found.into_iter().collect(),
                    Err(e) => {
                        failed = Some(e);
                        HashSet::new()
                    }
                })
                .clone()
        };
        let mut caught = HashSet::new();
        for line in lines {
            caught.extend(match_line(line, &mut ids));
        }
        // a search that could not be made leaves everything caught
        match failed {
            Some(e) => Err(e),
            None => Ok(caught.into_iter().collect()),
        }
    })
}

/// One piece of a query line: a tag or a group in brackets, with what is
/// in front of it (`-` not, `~` any of these, nothing: all of these).
#[derive(Debug)]
pub struct Item {
    pub op: Option<char>,
    pub node: Node,
}

#[derive(Debug)]
pub enum Node {
    Tag(String),
    Group(Vec<Item>),
}

/// A line's words, the brackets split off (`qTokens`).
fn tokens(line: &str) -> Vec<String> {
    let count = |s: &str, c: char| s.chars().filter(|x| *x == c).count();
    let mut out = Vec::new();
    for word in line.split_whitespace() {
        let mut raw = word;
        loop {
            let mark = raw.chars().next().filter(|c| *c == '-' || *c == '~');
            let rest = if mark.is_some() { &raw[1..] } else { raw };
            if !rest.starts_with('(') || count(raw, '(') <= count(raw, ')') {
                break;
            }
            out.push(format!("{}(", mark.map(String::from).unwrap_or_default()));
            raw = &rest[1..];
        }
        let mut trail = 0;
        while raw.ends_with(')') && count(raw, ')') > count(raw, '(') {
            trail += 1;
            raw = &raw[..raw.len() - 1];
        }
        if !raw.is_empty() {
            out.push(raw.to_string());
        }
        out.extend(std::iter::repeat_n(")".to_string(), trail));
    }
    out
}

/// A line as pieces (`qParse`): at most ten groups deep, an empty group dropped.
pub fn parse(line: &str) -> Vec<Item> {
    fn items(t: &[String], i: &mut usize, depth: usize) -> Vec<Item> {
        let mut out = Vec::new();
        while *i < t.len() {
            let x = &t[*i];
            *i += 1;
            if x == ")" {
                if depth > 0 {
                    return out;
                }
                continue;
            }
            if x == "(" || x == "-(" || x == "~(" {
                let op = (x.len() == 2).then(|| x.chars().next().unwrap_or('-'));
                let inner = items(t, i, depth + 1);
                if depth + 1 > 10 {
                    out.extend(inner);
                } else if !inner.is_empty() {
                    out.push(Item { op, node: Node::Group(inner) });
                }
                continue;
            }
            let first = x.chars().next();
            let (op, tag) = match first {
                Some(c @ ('-' | '~')) if x.len() > 1 => (Some(c), &x[1..]),
                _ => (None, x.as_str()),
            };
            out.push(Item { op, node: Node::Tag(tag.to_string()) });
        }
        out
    }
    let t = tokens(line);
    items(&t, &mut 0, 0)
}

/// Whether working a line out needs every post (`qNeedsAll`): a group of
/// nothing but exclusions takes them from everything.
fn needs_all(items: &[Item]) -> bool {
    (!items.is_empty() && items.iter().all(|it| it.op == Some('-'))) || items.iter().any(|it| matches!(&it.node, Node::Group(inner) if needs_all(inner)))
}

/// The posts a line catches (`qEval`): at the top a line catches what any
/// of its plain pieces catch, less what its `-` pieces catch; inside a
/// group the plain pieces must all match, `~` pieces any one of them.
fn match_line(line: &str, ids: &mut dyn FnMut(&str) -> HashSet<u32>) -> HashSet<u32> {
    let items = parse(line);
    let all = if needs_all(&items) { ids("*") } else { HashSet::new() };
    fn node(n: &Node, ids: &mut dyn FnMut(&str) -> HashSet<u32>, all: &HashSet<u32>) -> HashSet<u32> {
        match n {
            Node::Tag(tag) => ids(tag),
            Node::Group(list) => group(list, ids, all),
        }
    }
    fn group(list: &[Item], ids: &mut dyn FnMut(&str) -> HashSet<u32>, all: &HashSet<u32>) -> HashSet<u32> {
        let mut acc: Option<HashSet<u32>> = None;
        let and = |acc: &mut Option<HashSet<u32>>, s: HashSet<u32>| {
            *acc = Some(match acc.take() {
                None => s,
                Some(a) => a.intersection(&s).copied().collect(),
            });
        };
        for it in list.iter().filter(|it| it.op.is_none()) {
            let s = node(&it.node, ids, all);
            and(&mut acc, s);
        }
        let ors: Vec<&Item> = list.iter().filter(|it| it.op == Some('~')).collect();
        if !ors.is_empty() {
            let mut any = HashSet::new();
            for it in ors {
                any.extend(node(&it.node, ids, all));
            }
            and(&mut acc, any);
        }
        let mut out = acc.unwrap_or_else(|| all.clone());
        for it in list.iter().filter(|it| it.op == Some('-')) {
            let not = node(&it.node, ids, all);
            out.retain(|id| !not.contains(id));
        }
        out
    }
    let plain: Vec<&Item> = items.iter().filter(|it| it.op != Some('-')).collect();
    let mut caught: HashSet<u32> = if plain.is_empty() { all.clone() } else { HashSet::new() };
    for it in plain {
        caught.extend(node(&it.node, ids, &all));
    }
    for it in items.iter().filter(|it| it.op == Some('-')) {
        let not = node(&it.node, ids, &all);
        caught.retain(|id| !not.contains(id));
    }
    caught
}

impl Scope {
    /// [`tick`] for one scope, with any way of asking: the booru's view uses
    /// [`booru_finder`].
    pub fn tick_with(self, server: &str, ctx: &Context, find: Finder) {
        let (mode, blur_key, hide_key, due) = {
            let live = self.live().read().expect("stream mode");
            let due = |c: &Caught, key: &str| c.key != key || (!c.busy && c.asked.is_none_or(|at| at.elapsed() >= STALE));
            let key = |on: bool, patterns: Vec<String>| if on && !patterns.is_empty() && patterns[0] != "*" { format!("{server}\n{}", patterns.join("\n")) } else { String::new() };
            let (blur_key, hide_key) = (key(live.mode.enabled, live.mode.patterns()), key(live.mode.hide_enabled, live.mode.hide_patterns()));
            let due = [due(&live.blur, &blur_key), due(&live.hide, &hide_key)];
            (live.mode.clone(), blur_key, hide_key, due)
        };
        if mode.on() {
            ctx.request_repaint_after(STALE);
        }
        // what was held for too long is let go: everything counts as caught then
        let over = |c: &Caught| c.held.as_ref().is_some_and(|h| h.1.elapsed() >= HOLD);
        let waiting = {
            let live = self.live().read().expect("stream mode");
            (over(&live.blur) || over(&live.hide), live.blur.held.is_some() || live.hide.held.is_some())
        };
        if waiting.0 {
            let mut live = self.live().write().expect("stream mode");
            if over(&live.blur) {
                live.blur.held = None;
            }
            if over(&live.hide) {
                live.hide.held = None;
                live.hide_epoch += 1;
            }
        } else if waiting.1 {
            ctx.request_repaint_after(HOLD);
        }
        for (hide, key, due) in [(false, blur_key, due[0]), (true, hide_key, due[1])] {
            if !due {
                continue;
            }
            let mut live = self.live().write().expect("stream mode");
            let slot = if hide { &mut live.hide } else { &mut live.blur };
            if slot.key != key {
                *slot = Caught { key: key.clone(), held: slot.held.take(), ..Caught::default() };
            }
            if key.is_empty() || slot.busy {
                // nothing to ask: the list is off, empty, or everything
                slot.asked = Some(Instant::now());
                continue;
            }
            slot.busy = true;
            let lines = if hide { mode.hide_patterns() } else { mode.patterns() };
            let (find, ctx) = (find.clone(), ctx.clone());
            std::thread::spawn(move || {
                let found = find(&lines);
                let mut live = self.live().write().expect("stream mode");
                let live = &mut *live;
                let slot = if hide { &mut live.hide } else { &mut live.blur };
                // an answer for a list that has changed since is dropped
                if slot.key == key {
                    (slot.busy, slot.asked) = (false, Some(Instant::now()));
                    let held = slot.held.take().is_some();
                    // one that could not be had leaves everything caught
                    match found {
                        Ok(ids) => {
                            let ids: HashSet<u32> = ids.into_iter().collect();
                            if slot.ids.as_ref() != Some(&ids) {
                                slot.ids = Some(ids);
                                if hide {
                                    live.hide_epoch += 1;
                                }
                            }
                        }
                        Err(_) if held && hide => live.hide_epoch += 1,
                        Err(_) => {}
                    }
                }
                ctx.request_repaint();
            });
        }
    }

    /// A picture as stream mode shows it: small and smeared, to be drawn
    /// over the place the picture would have had. Made from a thumbnail on
    /// the thread that decoded it.
    pub fn veil(self, image: &egui::ColorImage) -> egui::ColorImage {
        const LONG: f32 = 64.0;
        let strength = self.live().read().expect("stream mode").mode.strength as f32;
        let [w, h] = image.resolution();
        let k = LONG / w.max(h).max(1) as f32;
        let (sw, sh) = (((w as f32 * k).round() as u32).max(2), ((h as f32 * k).round() as u32).max(2));
        let Some(whole) = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(w as u32, h as u32, image.as_raw()) else { return image.clone() };
        let small = image::imageops::resize(&whole, sw, sh, image::imageops::FilterType::Triangle);
        // the web page's blur is in pixels of a cell some 200 across
        let smeared = image::imageops::blur(&small, (strength / 200.0 * LONG).max(0.5));
        egui::ColorImage::from_rgba_unmultiplied([sw as usize, sh as usize], smeared.as_raw())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The web booru's line rules: a line catches any of its plain pieces
    /// less its `-` pieces; in a group all plain pieces must match and one
    /// `~` piece; a group of exclusions takes them from everything.
    #[test]
    fn lines_are_worked_out_as_the_web_booru_does() {
        let by = |tag: &str| -> HashSet<u32> {
            match tag {
                "cat" => [1, 2, 3].into(),
                "dog" => [3, 4].into(),
                "red" => [2, 4, 5].into(),
                "*" => [1, 2, 3, 4, 5, 6].into(),
                _ => HashSet::new(),
            }
        };
        let m = |line: &str| {
            let mut ids = by;
            let mut v: Vec<u32> = match_line(line, &mut ids).into_iter().collect();
            v.sort();
            v
        };
        assert_eq!(m("cat"), [1, 2, 3]);
        assert_eq!(m("cat dog"), [1, 2, 3, 4]);
        assert_eq!(m("cat -red"), [1, 3]);
        assert_eq!(m("(cat dog)"), [3]);
        assert_eq!(m("(cat ~dog ~red)"), [2, 3]);
        assert_eq!(m("-cat"), [4, 5, 6]);
        assert_eq!(m("(-cat -red)"), [6]);
        assert_eq!(m("cat unknown_tag"), [1, 2, 3]);
        assert_eq!(m("-(cat red) dog"), [3, 4]);
    }

    #[test]
    fn lists_are_cleaned_and_a_profile_is_always_there() {
        assert_eq!(clean(&["  Rating:Explicit   Gore ", "", "rating:explicit gore", "x"]), vec!["rating:explicit gore".to_string(), "x".to_string()]);
        assert_eq!(clean(&["a", "*", "b"]), vec!["*".to_string()]);
        let mode = Mode { profiles: Vec::new(), active: vec!["gone".to_string()], strength: 900, resume: [false, false], ..Mode::default() }.sound();
        assert_eq!((mode.profiles.len(), mode.active.clone(), mode.strength, mode.resume), (1, vec!["default".to_string()], 60, [true, false]));
        // the pill turns everything off, and back on as it was
        let on = Mode { enabled: true, hide_enabled: true, ..Mode::default() };
        let off = on.toggled();
        let back = off.toggled();
        assert!(!off.on() && back.enabled && back.hide_enabled);
        // only the profiles in use count
        let mut two = Mode::default();
        let id = two.add_profile();
        two.profiles[1].hide = vec!["secret".to_string()];
        assert!(two.hide_patterns().is_empty());
        two.active.push(id);
        assert_eq!(two.hide_patterns(), vec!["secret".to_string()]);
    }

    /// The blur and hide switches are each profile's own. The two there
    /// were for all profiles are handed to the profiles once; the pill
    /// switches the whole off and back on as it was.
    #[test]
    fn the_switches_are_each_profiles_own() {
        let two = |enabled: bool, hide_enabled: bool, resume: [bool; 2]| {
            let mut m = Mode { enabled, hide_enabled, resume, ..Mode::default() };
            let id = m.add_profile();
            m.active.push(id);
            m.sound()
        };
        let switches = |m: &Mode| m.profiles.iter().map(|p| (p.blur_on, p.hide_on)).collect::<Vec<_>>();
        // as kept before: hide was on for all, blur off
        let mut m = two(false, true, [true, false]);
        assert_eq!((switches(&m), m.paused, m.enabled, m.hide_enabled), (vec![(false, true), (false, true)], false, false, true));
        // blur for the second profile only: the first still does not blur
        m.profiles[1].blur_on = true;
        let m = m.sound();
        assert_eq!((switches(&m), m.enabled, m.hide_enabled), (vec![(false, true), (true, true)], true, true));
        assert!(m.patterns().is_empty(), "the second profile's blur list is empty, the first's is off");
        // the pill: all off, then back as it was
        let off = m.toggled();
        assert!(off.paused && !off.on() && switches(&off) == switches(&m));
        assert_eq!(off.toggled(), m);
        // handed over once only: sound again changes nothing
        assert_eq!(m.clone().sound(), m);
        // stream mode was off: the profiles get what the pill would have turned back on, and wait for it
        let was_off = two(false, false, [false, true]);
        assert_eq!((switches(&was_off), was_off.paused, was_off.on()), (vec![(false, true), (false, true)], true, false));
        assert!(was_off.toggled().hide_enabled && !was_off.toggled().enabled);
        // a new install: off, and the pill blurs everything
        let fresh = Mode::default().sound();
        assert!(!fresh.on() && fresh.toggled().enabled && !fresh.toggled().hide_enabled);
        // a switch counts only for a profile in use
        let mut unused = two(true, false, [true, false]);
        unused.active.clear();
        assert!(!unused.sound().on());
    }

    /// A line of nothing but `-tags` turns its list round: everything but
    /// those is caught, whatever the list's other lines say, and `*` beside
    /// it no longer swallows it. Another profile's `*` still catches all.
    #[test]
    fn a_line_of_exclusions_catches_everything_but_them() {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(clean(&["*", "-Safe_Tag", "cat"]), list(&["*", "-safe_tag"]));
        assert_eq!(told(&list(&["*", "-safe_tag"])), list(&["-safe_tag"]));
        assert_eq!(told(&list(&["-a", "cat -dog", "-( b c )"])), list(&["-a -( b c )"]));
        assert_eq!(told(&list(&["cat -dog", "fox"])), list(&["cat -dog", "fox"]));
        assert!(spares_only("-a -( b ~c )") && !spares_only("a -b") && !spares_only("*") && !spares_only(""));
        // worked out: 1 a, 2 b, 3 a+b, 4 neither
        let by = |tag: &str| -> HashSet<u32> {
            match tag {
                "a" => [1, 3].into(),
                "b" => [2, 3].into(),
                "*" => [1, 2, 3, 4].into(),
                _ => HashSet::new(),
            }
        };
        let caught = |lines: &[&str]| {
            let mut ids = by;
            let mut v: Vec<u32> = told(&list(lines)).iter().flat_map(|l| match_line(l, &mut ids)).collect();
            v.sort();
            v.dedup();
            v
        };
        assert_eq!(caught(&["-a"]), [2, 4]);
        assert_eq!(caught(&["*", "-a"]), [2, 4]);
        assert_eq!(caught(&["-a", "-b"]), [4]);
        assert_eq!(caught(&["-a -b"]), [4]);
        assert_eq!(caught(&["-( a b )"]), [1, 2, 4]);
        assert_eq!(caught(&["b", "-a"]), [2, 4]);
        // two profiles: one's `*` catches what the other spares, until its own blur switch is off
        let mut mode = Mode::default();
        let second = mode.add_profile();
        mode.active.push(second);
        mode.profiles[1].blur = list(&["-a"]);
        assert_eq!(mode.patterns(), list(&["*"]));
        mode.profiles[0].blur_on = false;
        assert_eq!(mode.patterns(), list(&["-a"]));
    }

    /// Each profile has its own blur and hide switch: with both profiles
    /// ticked, one can blur while the other only hides. A profile kept
    /// before the switches were there has both on.
    #[test]
    fn each_profile_blurs_and_hides_by_its_own_switch() {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut mode = Mode::default();
        let second = mode.add_profile();
        mode.active.push(second);
        (mode.profiles[0].blur, mode.profiles[0].hide) = (list(&["*"]), list(&["secret"]));
        (mode.profiles[1].blur, mode.profiles[1].hide) = (list(&["rating:explicit"]), list(&["gore"]));
        assert_eq!((mode.patterns(), mode.hide_patterns()), (list(&["*"]), list(&["secret", "gore"])));
        // the first no longer blurs: only the second's blur list counts, both still hide
        mode.profiles[0].blur_on = false;
        assert_eq!((mode.patterns(), mode.hide_patterns()), (list(&["rating:explicit"]), list(&["secret", "gore"])));
        mode.profiles[1].hide_on = false;
        assert_eq!(mode.hide_patterns(), list(&["secret"]));
        // a switch that is off keeps its list
        assert_eq!(mode.clone().sound().profiles[0].blur, list(&["*"]));
        // as kept before: no switches written, both on; and a switch that is off is kept off
        let old: Mode = toml::from_str("active = [\"a\"]\n[[profile]]\nid = \"a\"\nname = \"a\"\nblur = [\"x\"]\nhide = [\"y\"]\n").expect("an old stream mode");
        assert!(old.profiles[0].blur_on && old.profiles[0].hide_on);
        assert_eq!((old.patterns(), old.hide_patterns()), (list(&["x"]), list(&["y"])));
        let kept: Mode = toml::from_str(&toml::to_string(&mode).expect("written")).expect("read back");
        assert_eq!(kept, mode);
        assert!(!kept.profiles[0].blur_on && kept.profiles[0].hide_on && !kept.profiles[1].hide_on);
    }

    #[test]
    fn the_tags_a_hide_list_names_leave_out_what_it_only_excludes() {
        let lines = ["secret_thing -spared ( rating:explicit ( ~species:dragon ~wolf ) ) -( never mind ) name_(series) *".to_string(), "(a b)".to_string()];
        assert_eq!(named(&lines), ["a", "b", "name (series)", "rating:explicit", "secret thing", "species:dragon", "wolf"].map(String::from).to_vec());
        assert!(like("*dragon*", "red dragon rider") && like("species:*", "species:wolf") && like("wolf", "wolf"));
        assert!(!like("wolf", "wolves") && !like("a*b", "a") && like("a*b", "ab"));
    }

    /// Each view's stream mode is its own: what Nexus's lists catch says
    /// nothing of the story or file with the same number. Until the answer
    /// is here everything is caught.
    #[test]
    fn each_scope_catches_its_own() {
        let with = |blur: &[&str], hide: &[&str]| {
            let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
            let mut m = Mode { enabled: !blur.is_empty(), hide_enabled: !hide.is_empty(), ..Mode::default() };
            (m.profiles[0].blur, m.profiles[0].hide) = (list(blur), list(hide));
            m
        };
        Scope::Nexus.set(with(&["engine:unity"], &["secret_thing"]));
        assert!(Scope::Nexus.blurred(7) && Scope::Nexus.hidden(7) && !Scope::Nexus.hide_ready());
        assert!(!Scope::Vellum.covered(7));
        let ctx = Context::default();
        let until = |ready: &dyn Fn() -> bool| {
            let from = Instant::now();
            while !ready() {
                assert!(from.elapsed() < Duration::from_secs(5), "no answer came");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let finder = line_finder(|tag| Ok(match tag { "engine:unity" => vec![7, 8], "secret_thing" => vec![9], _ => Vec::new() }));
        Scope::Nexus.tick_with("server", &ctx, finder);
        until(&|| Scope::Nexus.hide_ready() && !Scope::Nexus.blurred(1));
        assert!(Scope::Nexus.blurred(7) && Scope::Nexus.blurred(8) && !Scope::Nexus.blurred(9));
        assert!(Scope::Nexus.hidden(9) && !Scope::Nexus.hidden(7) && Scope::Nexus.covered(9));
        // the tags the lists name are left out of a list of tags
        assert!(Scope::Nexus.hidden_tag("secret thing") && !Scope::Nexus.hidden_tag("engine:unity"));
        assert!(Scope::Nexus.covered_tag("engine:unity") && Scope::Nexus.covered_tag("secret thing") && !Scope::Nexus.covered_tag("puzzle"));
        // everything blurred: every tag; another scope still untouched
        Scope::Nexus.set(with(&["*"], &[]));
        assert!(Scope::Nexus.blurred(1) && !Scope::Nexus.hidden(1) && Scope::Nexus.covered_tag("puzzle"));
        assert!(!Scope::Vellum.covered(1) && !Scope::Vellum.covered_tag("puzzle"));
        Scope::Nexus.set(Mode::default());
        assert!(!Scope::Nexus.covered(7));
    }

    /// Switching stream mode on, or changing a list, under a page that is
    /// showing: what was caught stays so until the new answer is in, so the
    /// page is not emptied or blurred for the moment the asking takes.
    #[test]
    fn a_change_keeps_what_was_caught_until_the_answer() {
        let with = |paused: bool, blur: &[&str], hide: &[&str]| {
            let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
            let mut m = Mode { paused, per_profile: true, ..Mode::default() };
            (m.profiles[0].blur, m.profiles[0].hide, m.profiles[0].hide_on) = (list(blur), list(hide), true);
            m
        };
        let ctx = Context::default();
        let until = |ready: &dyn Fn() -> bool| {
            let from = Instant::now();
            while !ready() {
                assert!(from.elapsed() < Duration::from_secs(5), "no answer came");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let finder = || line_finder(|tag| Ok(match tag { "a" => vec![1, 2], "b" => vec![3], "c" => vec![2], _ => Vec::new() }));
        // as the app opens: the kept settings, switched off
        Scope::Booru.set(with(true, &["a"], &["b"]));
        Scope::Booru.tick_with("server", &ctx, finder());
        let seen = Scope::Booru.epochs().0;
        // switched on: nothing is caught, and no page is asked to load, until the answer is in
        Scope::Booru.set(with(false, &["a"], &["b"]));
        assert!(!Scope::Booru.blurred(1) && !Scope::Booru.hidden(3) && Scope::Booru.hide_ready());
        assert_eq!(Scope::Booru.epochs().0, seen);
        Scope::Booru.tick_with("server", &ctx, finder());
        until(&|| Scope::Booru.hidden(3));
        assert!(Scope::Booru.blurred(1) && Scope::Booru.blurred(2) && !Scope::Booru.blurred(3) && !Scope::Booru.hidden(1));
        assert!(Scope::Booru.epochs().0 > seen);
        // a list changed: the old answer stands until the new one
        Scope::Booru.set(with(false, &["c"], &["b"]));
        assert!(Scope::Booru.blurred(1) && Scope::Booru.blurred(2));
        Scope::Booru.tick_with("server", &ctx, finder());
        until(&|| !Scope::Booru.blurred(1));
        assert!(Scope::Booru.blurred(2) && Scope::Booru.hidden(3));
        // switched off, and everything: at once
        Scope::Booru.set(with(true, &["c"], &["b"]));
        assert!(!Scope::Booru.covered(2) && !Scope::Booru.covered(3));
        Scope::Booru.set(with(false, &["*"], &[]));
        assert!(Scope::Booru.blurred(9) && !Scope::Booru.hidden(9));
        Scope::Booru.set(Mode::default());
    }

    /// A plain word of a list looks in titles too; a namespaced tag and a
    /// wildcard do not.
    #[test]
    fn a_plain_word_looks_in_titles() {
        assert_eq!(title_words("summer_grove"), Some("summer grove".to_string()));
        assert_eq!((title_words("engine:renpy"), title_words("*"), title_words("*grove*"), title_words(" ")), (None, None, None, None));
        let words = vec!["summer".to_string(), "grove".to_string()];
        assert!(titled("The Summer Grove", "someone", &words) && titled("Grove", "Summer", &words) && !titled("Grove", "someone", &words));
    }

    /// A search that could not be made leaves everything caught; a line
    /// about files (`system:`) means nothing to games and stories.
    #[test]
    fn a_search_that_fails_is_not_an_empty_answer() {
        assert!(line_finder(|_| Err("offline".to_string()))(&["a".to_string()]).is_err());
        assert_eq!(term("system:inbox"), None);
        assert_eq!(term("*"), Some(Vec::new()));
        assert_eq!(term("visual_novel"), Some(vec!["visual novel".to_string()]));
        let refused: hyrust_client::Result<Vec<u32>> = Err(hyrust_client::ClientError::Api { status: 400, message: String::new() });
        assert_eq!(nothing_if_refused(refused), Ok(Vec::new()));
        let down: hyrust_client::Result<Vec<u32>> = Err(hyrust_client::ClientError::Api { status: 502, message: String::new() });
        assert!(nothing_if_refused(down).is_err());
    }

    #[test]
    fn a_storys_rating_answers_a_rating_line() {
        use crate::vellum::rated;
        assert!(rated("Explicit", "explicit") && rated("Adult", "explicit") && rated("Explicit", "e") && rated("Teen And Up Audiences", "teen"));
        assert!(!rated("Mature", "explicit") && !rated("Not Rated", "*") && rated("Mature", "*"));
    }
}
