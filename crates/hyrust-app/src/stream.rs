//! Stream mode (`streamMode.ts`): blur pictures, or leave files out
//! entirely, so the app can be shown on a stream or a shared screen
//! without showing what is in it. It is about this screen, not the
//! library, so it is kept with the app's settings.
//!
//! The lists live in profiles: each has a name, a blur list and a hide
//! list, written in e621's search syntax, a line an entry. Any number of
//! profiles can be in use at once. Which files a list catches is the
//! server's to say (`POST /files/match`); until it has, every file counts
//! as caught, so nothing shows early.
//!
//! The state is one for the whole app, as the volume is: every page that
//! draws a picture asks [`blurred`] and [`hidden`].

use std::collections::HashSet;
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};

use eframe::egui::{self, Context};
use hyrust_client::Client;
use serde::{Deserialize, Serialize};

/// How long an answer stands before the server is asked again, so a file
/// tagged since is caught.
const STALE: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub blur: Vec<String>,
    pub hide: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mode {
    /// Blur: the picture shows blurred.
    pub enabled: bool,
    /// Hide: the file is left out entirely.
    pub hide_enabled: bool,
    /// How strong the blur is, 4 to 60 (the web page's pixels).
    pub strength: u32,
    /// Which switches the status pill turns back on: blur, hide.
    pub resume: [bool; 2],
    /// The ids of the profiles in use.
    pub active: Vec<String>,
    /// Every profile, in the order they were made. Never empty.
    #[serde(rename = "profile")]
    pub profiles: Vec<Profile>,
}

impl Default for Mode {
    fn default() -> Self {
        Self { enabled: false, hide_enabled: false, strength: 28, resume: [true, false], active: vec!["default".to_string()], profiles: vec![Profile { id: "default".to_string(), name: "default".to_string(), blur: vec!["*".to_string()], hide: Vec::new() }] }
    }
}

/// Patterns cleaned up: whitespace collapsed, empty ones dropped, each
/// once, and `*` alone wins. Each pattern is one line.
pub fn clean<S: AsRef<str>>(patterns: &[S]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in patterns {
        let line = p.as_ref().to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() && !out.contains(&line) {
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
        self
    }

    fn used(&self) -> impl Iterator<Item = &Profile> {
        self.profiles.iter().filter(|p| self.active.contains(&p.id))
    }

    /// The blur lists of the profiles in use, together.
    pub fn patterns(&self) -> Vec<String> {
        clean(&self.used().flat_map(|p| &p.blur).collect::<Vec<_>>())
    }

    /// The hide lists of the profiles in use, together.
    pub fn hide_patterns(&self) -> Vec<String> {
        clean(&self.used().flat_map(|p| &p.hide).collect::<Vec<_>>())
    }

    pub fn on(&self) -> bool {
        self.enabled || self.hide_enabled
    }

    /// The status pill's switch: everything off if anything is on,
    /// otherwise back to whatever was on before.
    pub fn toggled(&self) -> Self {
        if self.on() {
            Self { enabled: false, hide_enabled: false, resume: [self.enabled, self.hide_enabled], ..self.clone() }
        } else {
            Self { enabled: self.resume[0], hide_enabled: self.resume[1], ..self.clone() }
        }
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
        self.profiles.push(Profile { id: id.clone(), name: format!("profile {n}"), blur: Vec::new(), hide: Vec::new() });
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
}

#[derive(Default)]
struct Live {
    mode: Mode,
    blur: Caught,
    hide: Caught,
    /// The tags the hide lists name, while hiding is on.
    hidden_tags: Vec<String>,
    /// Counts each change to what is hidden: a page shows its files again.
    hide_epoch: u64,
    /// Counts each change to the blur's strength: blurred copies are made again.
    veil_epoch: u64,
}

fn live() -> &'static RwLock<Live> {
    static LIVE: OnceLock<RwLock<Live>> = OnceLock::new();
    LIVE.get_or_init(RwLock::default)
}

pub fn mode() -> Mode {
    live().read().expect("stream mode").mode.clone()
}

pub fn set(mode: Mode) {
    let mode = mode.sound();
    let mut live = live().write().expect("stream mode");
    if (mode.hide_enabled, mode.hide_patterns()) != (live.mode.hide_enabled, live.mode.hide_patterns()) {
        live.hide_epoch += 1;
    }
    if mode.strength != live.mode.strength {
        live.veil_epoch += 1;
    }
    live.hidden_tags = if mode.hide_enabled { named(&mode.hide_patterns()) } else { Vec::new() };
    live.mode = mode;
}

/// (what is hidden, how strongly a picture is blurred): each counts its changes.
pub fn epochs() -> (u64, u64) {
    let live = live().read().expect("stream mode");
    (live.hide_epoch, live.veil_epoch)
}

fn caught(on: bool, patterns: &[String], caught: &Caught, id: u32) -> bool {
    if !on || patterns.is_empty() {
        return false;
    }
    if patterns[0] == "*" {
        return true;
    }
    // everything, until the answer is here
    caught.ids.as_ref().is_none_or(|ids| ids.contains(&id))
}

/// Whether a file's picture is to be blurred now.
pub fn blurred(id: u32) -> bool {
    let live = live().read().expect("stream mode");
    live.mode.enabled && caught(true, &live.mode.patterns(), &live.blur, id)
}

/// Whether a file is to be left out of view entirely now.
pub fn hidden(id: u32) -> bool {
    let live = live().read().expect("stream mode");
    live.mode.hide_enabled && caught(true, &live.mode.hide_patterns(), &live.hide, id)
}

/// Whether a tag is one the hide lists name, while hiding is on: such a
/// tag is not offered as a suggestion, so typing on a shared screen does
/// not spell out what was hidden. A tag written without a namespace
/// covers that tag under any namespace.
pub fn hidden_tag(tag: &str) -> bool {
    let live = live().read().expect("stream mode");
    if live.hidden_tags.is_empty() {
        return false;
    }
    let full = tag.to_lowercase().replace('_', " ");
    let sub = full.split_once(':').map_or(full.as_str(), |(_, sub)| sub);
    live.hidden_tags.iter().any(|t| like(t, &full) || (!t.contains(':') && like(t, sub)))
}

/// Asks a server which of its files a list's lines catch.
pub type Finder = std::sync::Arc<dyn Fn(&[String]) -> Result<Vec<u32>, String> + Send + Sync>;

/// Keep what the lists catch on `server` up to date. Called every frame
/// of the management view; asks only when a list changed or its answer
/// has gone stale.
pub fn tick(client: &Client, server: &str, ctx: &Context) {
    let client = client.clone();
    tick_with(server, ctx, std::sync::Arc::new(move |lines: &[String]| client.match_files(lines).map_err(|e| e.to_string())));
}

/// Whether hiding is settled: off, everything, or the server's answer in.
/// Until it is, every post counts as hidden, so a listing waits for it.
pub fn hide_ready() -> bool {
    let live = live().read().expect("stream mode");
    let patterns = live.mode.hide_patterns();
    !live.mode.hide_enabled || patterns.is_empty() || patterns[0] == "*" || live.hide.ids.is_some()
}

/// The booru's way of asking (the web booru's `matchLine`): each tag a
/// line names is one `/api/ids` search, and the line is worked out here,
/// so a tag the booru does not know finds nothing without spoiling the
/// rest of the line.
pub fn booru_finder(booru: hyrust_client::booru::Booru) -> Finder {
    std::sync::Arc::new(move |lines: &[String]| {
        let mut cache: std::collections::HashMap<String, HashSet<u32>> = std::collections::HashMap::new();
        let mut failed = None;
        let mut ids = |tag: &str| -> HashSet<u32> {
            cache
                .entry(tag.to_string())
                .or_insert_with(|| match booru.ids(tag) {
                    Ok(found) => found.into_iter().collect(),
                    Err(e) => {
                        failed = Some(e.to_string());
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

/// [`tick`] with any way of asking: the booru's view uses
/// [`booru_finder`].
pub fn tick_with(server: &str, ctx: &Context, find: Finder) {
    let (mode, blur_key, hide_key, due) = {
        let live = live().read().expect("stream mode");
        let due = |c: &Caught, key: &str| c.key != key || (!c.busy && c.asked.is_none_or(|at| at.elapsed() >= STALE));
        let key = |on: bool, patterns: Vec<String>| if on && !patterns.is_empty() && patterns[0] != "*" { format!("{server}\n{}", patterns.join("\n")) } else { String::new() };
        let (blur_key, hide_key) = (key(live.mode.enabled, live.mode.patterns()), key(live.mode.hide_enabled, live.mode.hide_patterns()));
        let due = [due(&live.blur, &blur_key), due(&live.hide, &hide_key)];
        (live.mode.clone(), blur_key, hide_key, due)
    };
    if mode.on() {
        ctx.request_repaint_after(STALE);
    }
    for (hide, key, due) in [(false, blur_key, due[0]), (true, hide_key, due[1])] {
        if !due {
            continue;
        }
        let mut live = live().write().expect("stream mode");
        let slot = if hide { &mut live.hide } else { &mut live.blur };
        if slot.key != key {
            *slot = Caught { key: key.clone(), ..Caught::default() };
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
            let mut live = self::live().write().expect("stream mode");
            let live = &mut *live;
            let slot = if hide { &mut live.hide } else { &mut live.blur };
            // an answer for a list that has changed since is dropped
            if slot.key == key {
                (slot.busy, slot.asked) = (false, Some(Instant::now()));
                // one that could not be had leaves everything caught
                if let Ok(ids) = found {
                    let ids: HashSet<u32> = ids.into_iter().collect();
                    if slot.ids.as_ref() != Some(&ids) {
                        slot.ids = Some(ids);
                        if hide {
                            live.hide_epoch += 1;
                        }
                    }
                }
            }
            ctx.request_repaint();
        });
    }
}

/// A picture as stream mode shows it: small and smeared, to be drawn
/// over the place the picture would have had. Made from a thumbnail on
/// the thread that decoded it.
pub fn veil(image: &egui::ColorImage) -> egui::ColorImage {
    const LONG: f32 = 64.0;
    let strength = live().read().expect("stream mode").mode.strength as f32;
    let [w, h] = image.resolution();
    let k = LONG / w.max(h).max(1) as f32;
    let (sw, sh) = (((w as f32 * k).round() as u32).max(2), ((h as f32 * k).round() as u32).max(2));
    let Some(whole) = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(w as u32, h as u32, image.as_raw()) else { return image.clone() };
    let small = image::imageops::resize(&whole, sw, sh, image::imageops::FilterType::Triangle);
    // the web page's blur is in pixels of a cell some 200 across
    let smeared = image::imageops::blur(&small, (strength / 200.0 * LONG).max(0.5));
    egui::ColorImage::from_rgba_unmultiplied([sw as usize, sh as usize], smeared.as_raw())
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

    #[test]
    fn the_tags_a_hide_list_names_leave_out_what_it_only_excludes() {
        let lines = ["secret_thing -spared ( rating:explicit ( ~species:dragon ~wolf ) ) -( never mind ) name_(series) *".to_string(), "(a b)".to_string()];
        assert_eq!(named(&lines), ["a", "b", "name (series)", "rating:explicit", "secret thing", "species:dragon", "wolf"].map(String::from).to_vec());
        assert!(like("*dragon*", "red dragon rider") && like("species:*", "species:wolf") && like("wolf", "wolf"));
        assert!(!like("wolf", "wolves") && !like("a*b", "a") && like("a*b", "ab"));
    }
}
