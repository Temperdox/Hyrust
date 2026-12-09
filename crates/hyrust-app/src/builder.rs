//! The booru's search builder (`index.html`, "search builder"): a search
//! line for stream mode's lists made of pieces (a tag; "all of", "any of"
//! and "not" around others), shown as the line it makes and in words, with
//! how many posts it catches, and added to the blur or the hide list. The
//! booru draws the pieces as Blockly blocks; here they are a nested list
//! edited in place. The line is written and read back exactly as there
//! (`pzEmit`, `pzLine`, `pzTop`), so the two give the same lines.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Id, Layout, Margin, Sense, Stroke, Ui};

use crate::kit::text::{BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::Tokens;
use crate::kit::{self, Button, Field};
use crate::stream::{Finder, Item, Node};
use crate::suggest::{Sep, Suggest};

/// A piece: `{t:'tag',v}` or `{t:'all'|'any'|'not',k:[...]}`.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Tag(String),
    All(Vec<Piece>),
    Any(Vec<Piece>),
    Not(Vec<Piece>),
}

/// `pzNorm`: lower case, no leading - or ~, underscores for spaces.
fn norm(v: &str) -> String {
    v.trim().to_lowercase().trim_start_matches(['-', '~']).split_whitespace().collect::<Vec<_>>().join("_")
}

/// `pzPre`: a prefix, with brackets if what it goes on has one already.
fn pre(op: char, c: &str) -> String {
    if c.starts_with(['-', '~']) { format!("{op}( {c} )") } else { format!("{op}{c}") }
}

/// `pzEmit`
fn emit(n: &Piece) -> String {
    match n {
        Piece::Tag(v) => norm(v),
        Piece::Not(k) => {
            let c = k.first().map(emit).unwrap_or_default();
            if c.is_empty() { c } else { pre('-', &c) }
        }
        Piece::All(k) | Piece::Any(k) => {
            let cs: Vec<String> = k.iter().map(emit).filter(|c| !c.is_empty()).collect();
            match cs.len() {
                0 => String::new(),
                1 => cs[0].clone(),
                _ if matches!(n, Piece::Any(_)) => format!("( {} )", cs.iter().map(|c| pre('~', c)).collect::<Vec<_>>().join(" ")),
                _ => format!("( {} )", cs.join(" ")),
            }
        }
    }
}

/// `pzLine`: at the top of a line every item counts on its own and a
/// -item spares, so "any of" needs no brackets there, nor "all of" made of
/// one piece and some "not"s.
pub fn line(root: Option<&Piece>) -> String {
    let plain = |c: &str| !c.is_empty() && !c.starts_with(['-', '~']);
    let top = |n: &Piece| match n {
        Piece::Any(k) => {
            let cs: Vec<String> = k.iter().map(emit).filter(|c| !c.is_empty()).collect();
            if cs.len() > 1 && cs.iter().all(|c| plain(c)) { cs.join(" ") } else { emit(n) }
        }
        _ => emit(n),
    };
    let Some(r) = root else { return String::new() };
    if let Piece::All(k) = r {
        let kept: Vec<&Piece> = k.iter().filter(|c| !emit(c).is_empty()).collect();
        let pos: Vec<&&Piece> = kept.iter().filter(|c| !matches!(c, Piece::Not(_))).collect();
        let nots: Vec<&&Piece> = kept.iter().filter(|c| matches!(c, Piece::Not(_))).collect();
        if kept.len() > 1 && pos.len() <= 1 {
            let p = pos.first().map(|p| top(p)).unwrap_or_default();
            if pos.is_empty() || plain(&p) {
                return std::iter::once(p).chain(nots.iter().map(|n| emit(n))).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
            }
        }
    }
    top(r)
}

fn node(it: &Item) -> Option<Piece> {
    match &it.node {
        Node::Tag(tag) => Some(Piece::Tag(tag.clone())),
        Node::Group(items) => group(items),
    }
}

fn join(mut parts: Vec<Piece>) -> Option<Piece> {
    match parts.len() {
        0 => None,
        1 => parts.pop(),
        _ => Some(Piece::All(parts)),
    }
}

/// `pzGroup`: inside a group plain items are all needed, ~ items any one,
/// - items none.
fn group(items: &[Item]) -> Option<Piece> {
    let mut ors: Vec<Piece> = items.iter().filter(|it| it.op == Some('~')).filter_map(node).collect();
    let mut parts: Vec<Piece> = items.iter().filter(|it| it.op.is_none()).filter_map(node).collect();
    if !ors.is_empty() {
        parts.push(if ors.len() == 1 { ors.remove(0) } else { Piece::Any(ors) });
    }
    parts.extend(items.iter().filter(|it| it.op == Some('-')).filter_map(node).map(|n| Piece::Not(vec![n])));
    join(parts)
}

/// `pzTop`: a line read back into pieces.
pub fn read(line: &str) -> Option<Piece> {
    let items = crate::stream::parse(line);
    let pos: Vec<Piece> = items.iter().filter(|it| it.op != Some('-')).filter_map(node).collect();
    let mut parts = if pos.len() > 1 { vec![Piece::Any(pos)] } else { pos };
    parts.extend(items.iter().filter(|it| it.op == Some('-')).filter_map(node).map(|n| Piece::Not(vec![n])));
    join(parts)
}

// ---- the search in words (`pzSay`, `pzSentence`) ----

fn tags(names: &[String], conj: &str) -> String {
    let b: Vec<String> = names.iter().map(|n| format!("<b>{}</b>", esc(n))).collect();
    match b.len() {
        0 | 1 => b.concat(),
        n => format!("{} {conj} {}", b[..n - 1].join(", "), b[n - 1]),
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn is_tag(n: &Piece) -> bool {
    matches!(n, Piece::Tag(v) if !norm(v).contains('*'))
}

fn kids(n: &Piece) -> Vec<&Piece> {
    match n {
        Piece::Tag(_) => Vec::new(),
        Piece::All(k) | Piece::Any(k) | Piece::Not(k) => k.iter().filter(|c| !emit(c).is_empty()).collect(),
    }
}

fn names(cs: &[&Piece]) -> Vec<String> {
    cs.iter()
        .map(|c| match c {
            Piece::Tag(v) => norm(v),
            _ => String::new(),
        })
        .collect()
}

fn say(n: &Piece, nested: bool) -> String {
    if let Piece::Tag(v) = n {
        let v = norm(v);
        if v == "*" {
            return "of any kind".to_string();
        }
        if !v.contains('*') {
            return format!("tagged <b>{}</b>", esc(&v));
        }
        // the two common wildcards in words; anything else as written
        let word = v.strip_suffix('*').filter(|w| !w.is_empty() && !w.contains('*'));
        let inside = v.strip_prefix('*').and_then(|w| w.strip_suffix('*')).filter(|w| !w.is_empty() && !w.contains('*'));
        return match (word, inside) {
            (Some(w), _) => format!("with a tag that has a word starting with <b>{}</b>", esc(w)),
            (_, Some(w)) => format!("with a tag containing <b>{}</b>", esc(w)),
            _ => format!("with a tag like <b>{}</b>", esc(&v)),
        };
    }
    let ks = kids(n);
    if let Piece::Not(_) = n {
        let Some(c) = ks.first() else { return String::new() };
        if let Piece::Not(_) = c {
            return kids(c).first().map(|k| say(k, nested)).unwrap_or_default();
        }
        let cs: Vec<&Piece> = if let Piece::Tag(_) = c { vec![*c] } else { kids(c) };
        if cs.iter().all(|c| is_tag(c)) && (!matches!(c, Piece::All(_)) || cs.len() == 1) {
            return format!("not tagged {}", tags(&names(&cs), "or"));
        }
        if cs.iter().all(|c| is_tag(c)) {
            return format!("not tagged both {}", tags(&names(&cs), "and"));
        }
        return format!("not {}", say(c, true));
    }
    if ks.len() == 1 && !(matches!(n, Piece::All(_)) && matches!(ks[0], Piece::Not(_))) {
        return say(ks[0], nested);
    }
    if let Piece::Any(_) = n {
        return if ks.iter().all(|c| is_tag(c)) {
            format!("tagged {}{}", if nested { "either " } else { "" }, tags(&names(&ks), "or"))
        } else {
            format!("either {}", ks.iter().map(|c| say(c, true)).collect::<Vec<_>>().join(", or "))
        };
    }
    // all of: what it needs, then "excluding posts tagged …" for its "not" pieces
    let pos: Vec<&Piece> = ks.iter().copied().filter(|c| !matches!(c, Piece::Not(_))).collect();
    let (mut banned, mut other) = (Vec::new(), Vec::new());
    let mut out = if !pos.is_empty() && pos.iter().all(|c| is_tag(c)) {
        format!("tagged {}{}", if nested && pos.len() > 1 { "both " } else { "" }, tags(&names(&pos), "and"))
    } else {
        pos.iter().map(|c| say(c, true)).collect::<Vec<_>>().join(", and ")
    };
    if out == "of any kind" {
        out.clear();
    }
    for g in ks.iter().filter(|c| matches!(c, Piece::Not(_))) {
        let Some(c) = kids(g).first().copied() else { continue };
        if is_tag(c) || (matches!(c, Piece::Any(_)) && kids(c).iter().all(|k| is_tag(k))) {
            banned.extend(names(&if let Piece::Tag(_) = c { vec![c] } else { kids(c) }));
        } else {
            other.push(say(c, true));
        }
    }
    let neg = std::iter::once(if banned.is_empty() { String::new() } else { format!("tagged {}", tags(&banned, "or")) }).chain(other).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", or ");
    if neg.is_empty() {
        return out;
    }
    if out.is_empty() {
        format!("{} excluding posts {neg}", if nested { "any post" } else { "every post" })
    } else {
        format!("{out}{} excluding posts {neg}", if out.contains(',') { "," } else { "" })
    }
}

/// `pzSentence`: "Catches posts tagged a, but …", in the notice markup.
pub fn sentence(root: Option<&Piece>) -> String {
    let Some(r) = root.filter(|r| !emit(r).is_empty()) else { return String::new() };
    // a search that is only a "not" reads as everything excluding it
    let wrapped;
    let r = match r {
        Piece::Not(_) if !matches!(kids(r).first(), Some(Piece::Not(_))) => {
            wrapped = Piece::All(vec![r.clone()]);
            &wrapped
        }
        _ => r,
    };
    let s = say(r, false);
    if s == "of any kind" {
        "Catches every post.".to_string()
    } else if s.starts_with("every post") {
        format!("Catches {s}.")
    } else {
        format!("Catches posts {s}.")
    }
}

/// What a press in the builder asks of the stream card.
pub enum Add {
    Blur(String),
    Hide(String),
}

pub struct Builder {
    root: Option<Piece>,
    /// The line field; typing in it reads the line back into pieces.
    typed: String,
    shown: String,
    /// The count: the line it is for, and when it was last changed.
    count: Option<(String, Result<usize, String>)>,
    waiting: Option<(String, Instant)>,
    asked: Option<String>,
    tx: Sender<(String, Result<usize, String>)>,
    rx: Receiver<(String, Result<usize, String>)>,
}

impl Builder {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self { root: None, typed: String::new(), shown: String::new(), count: None, waiting: None, asked: None, tx, rx }
    }

    pub fn ui(&mut self, ui: &mut Ui, t: &Tokens, suggest: &mut Suggest, finder: Option<Finder>) -> Option<Add> {
        let mut add = None;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "search builder", 14.0, BOLD, t.text);
            crate::keys::wrapped(ui, "Build a line from pieces: press + to put one into a group. \"all of\" needs every piece in it, \"any of\" one of them, \"not\" holds one piece. The line underneath is the search; type or paste a line there to see it as pieces.", 12.5, t.muted);
            // the root block, "catch posts that are"
            let mut root = self.root.take();
            let changed = slot(ui, t, suggest, &mut root, "catch posts that are", Id::unique("pz-root"));
            self.root = root;
            let made = line(self.root.as_ref());
            if changed || made != self.shown && self.typed == self.shown {
                (self.typed, self.shown) = (made.clone(), made.clone());
            }
            // .pz-out: the line, typed or made, and its count
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let count = match &self.count {
                    _ if self.shown.is_empty() => String::new(),
                    _ if self.shown == "*" => "catches every post".to_string(),
                    Some((l, Ok(n))) if *l == self.shown => format!("catches {} post{}", crate::search::commas(*n as u64), if *n == 1 { "" } else { "s" }),
                    Some((l, Err(_))) if *l == self.shown => "could not count".to_string(),
                    _ => "counting\u{2026}".to_string(),
                };
                let room = ui.available_width() - 160.0;
                let r = Field::new(&mut self.typed).hint("the search appears here").width(room.max(120.0)).id(Id::unique("pz-line")).show(ui);
                suggest.under(ui.ctx(), &r, &mut self.typed, Sep::Lines, true);
                if r.changed() {
                    self.root = read(&self.typed);
                    self.shown = self.typed.trim().to_string();
                }
                kit::say(ui, &count, 12.5, REGULAR, t.muted);
            });
            let words = sentence(self.root.as_ref());
            if !words.is_empty() {
                let g = crate::notices::rich(ui.ctx(), &words, 13.0, REGULAR, t.text_soft, t, Some(ui.available_width()));
                let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                ui.painter().galley(r.min, g, t.text_soft);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let some = !self.shown.is_empty();
                if ui.add(Button::new("add to blur list").enabled(some)).clicked() {
                    add = Some(Add::Blur(self.shown.clone()));
                }
                if ui.add(Button::new("add to hide list").enabled(some)).clicked() {
                    add = Some(Add::Hide(self.shown.clone()));
                }
                if ui.add(Button::new("clear").enabled(self.root.is_some() || !self.typed.is_empty())).clicked() {
                    (self.root, self.typed, self.shown) = (None, String::new(), String::new());
                }
            });
        });
        self.count(ui.ctx(), finder);
        add
    }

    /// `pzCount`: 350 ms after the line last changed, how many posts it catches.
    fn count(&mut self, ctx: &egui::Context, finder: Option<Finder>) {
        while let Ok(got) = self.rx.try_recv() {
            self.count = Some(got);
        }
        let line = self.shown.clone();
        if line.is_empty() || line == "*" || self.count.as_ref().is_some_and(|(l, _)| *l == line) {
            self.waiting = None;
            return;
        }
        match &self.waiting {
            Some((l, at)) if *l == line => {
                let left = Duration::from_millis(350).saturating_sub(at.elapsed());
                if !left.is_zero() {
                    ctx.request_repaint_after(left);
                    return;
                }
            }
            _ => {
                self.waiting = Some((line, Instant::now()));
                ctx.request_repaint_after(Duration::from_millis(350));
                return;
            }
        }
        let Some(finder) = finder else { return };
        self.waiting = None;
        // asked once a line
        if self.asked.as_deref() == Some(line.as_str()) {
            return;
        }
        self.asked = Some(line.clone());
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let got = finder(std::slice::from_ref(&line)).map(|ids| ids.len());
            let _ = tx.send((line, got));
            ctx.request_repaint();
        });
    }
}

/// A slot that holds one piece (the root, or "not"): its piece, or the
/// buttons that put one in. Gives whether anything changed.
fn slot(ui: &mut Ui, t: &Tokens, suggest: &mut Suggest, piece: &mut Option<Piece>, title: &str, id: Id) -> bool {
    let mut changed = false;
    block(ui, t, t.accent, |ui| {
        kit::say(ui, title, 12.5, BOLD, t.text);
        match piece {
            Some(p) => {
                let (c, remove) = piece_ui(ui, t, suggest, p, id.with(0));
                changed |= c;
                if remove {
                    *piece = None;
                    changed = true;
                }
            }
            None => {
                if let Some(new) = adders(ui) {
                    *piece = Some(new);
                    changed = true;
                }
            }
        }
    });
    changed
}

/// The four kinds of piece, to put one in.
fn adders(ui: &mut Ui) -> Option<Piece> {
    let mut made = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (label, piece) in [("+ tag", Piece::Tag(String::new())), ("+ all of", Piece::All(Vec::new())), ("+ any of", Piece::Any(Vec::new())), ("+ not", Piece::Not(Vec::new()))] {
            if ui.add(Button::new(label).small()).clicked() {
                made = Some(piece);
            }
        }
    });
    made
}

/// A block: a tinted box with a bright edge on its left, as the booru's
/// pieces are a dark fill of their colour with a bright edge.
fn block(ui: &mut Ui, t: &Tokens, colour: egui::Color32, contents: impl FnOnce(&mut Ui)) {
    let fill = kit::tokens::mix(colour, 0.14, t.card);
    egui::Frame::NONE.fill(fill).stroke(Stroke::new(1.0, kit::tokens::mix(colour, 0.6, t.card))).corner_radius(kit::paint::corner(10.0)).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        contents(ui);
    });
}

/// One piece, edited in place: gives whether it changed and whether its
/// cross was pressed.
fn piece_ui(ui: &mut Ui, t: &Tokens, suggest: &mut Suggest, piece: &mut Piece, id: Id) -> (bool, bool) {
    let (mut changed, mut remove) = (false, false);
    let cross = |ui: &mut Ui| {
        let r = ui.add(Button::new("\u{d7}").small());
        kit::tooltip(ui, &r, "take this piece out");
        r.clicked()
    };
    let any = matches!(piece, Piece::Any(_));
    match piece {
        Piece::Tag(v) => {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                kit::say(ui, "tag", 12.5, SEMIBOLD, t.text);
                let r = Field::new(v).hint("a tag, or a wildcard").width((ui.available_width() - 44.0).max(80.0)).id(id).show(ui);
                suggest.under(ui.ctx(), &r, v, Sep::Space, false);
                changed |= r.changed();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| remove = cross(ui));
            });
        }
        Piece::Not(k) => {
            let colour = kit::tokens::STATE_DEAD;
            block(ui, t, colour, |ui| {
                ui.horizontal(|ui| {
                    kit::say(ui, "not", 12.5, BOLD, t.text);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| remove = cross(ui));
                });
                let mut one = k.pop();
                // its one piece, or the buttons that put it in
                match &mut one {
                    Some(p) => {
                        let (c, out) = piece_ui(ui, t, suggest, p, id.with(0));
                        changed |= c;
                        if out {
                            one = None;
                            changed = true;
                        }
                    }
                    None => {
                        if let Some(new) = adders(ui) {
                            one = Some(new);
                            changed = true;
                        }
                    }
                }
                k.extend(one);
            });
        }
        Piece::All(k) | Piece::Any(k) => {
            let (title, colour) = if any { ("any of", kit::tokens::STATE_CHECKING) } else { ("all of", t.accent) };
            block(ui, t, colour, |ui| {
                ui.horizontal(|ui| {
                    kit::say(ui, title, 12.5, BOLD, t.text);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| remove = cross(ui));
                });
                let mut out = None;
                for (i, p) in k.iter_mut().enumerate() {
                    let (c, gone) = piece_ui(ui, t, suggest, p, id.with(i + 1));
                    changed |= c;
                    if gone {
                        out = Some(i);
                    }
                }
                if let Some(i) = out {
                    k.remove(i);
                    changed = true;
                }
                if let Some(new) = adders(ui) {
                    k.push(new);
                    changed = true;
                }
            });
        }
    }
    (changed, remove)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(v: &str) -> Piece {
        Piece::Tag(v.to_string())
    }

    #[test]
    fn lines_are_written_as_the_booru_writes_them() {
        // any of at the top needs no brackets
        assert_eq!(line(Some(&Piece::Any(vec![tag("a"), tag("b")]))), "a b");
        // all of: brackets
        assert_eq!(line(Some(&Piece::All(vec![tag("a"), tag("b")]))), "( a b )");
        // one piece and some nots: written plainly
        assert_eq!(line(Some(&Piece::All(vec![tag("a"), Piece::Not(vec![tag("c")])]))), "a -c");
        // any of inside all of
        assert_eq!(line(Some(&Piece::All(vec![tag("rating:explicit"), Piece::Any(vec![tag("species:dragon"), tag("species:wolf")])]))), "( rating:explicit ( ~species:dragon ~species:wolf ) )");
        assert_eq!(norm("  -Big Cat "), "big_cat");
    }

    #[test]
    fn lines_read_back_into_the_same_pieces() {
        for l in ["a b", "( a b )", "a -c", "( rating:explicit ( ~species:dragon ~species:wolf ) )", "-c"] {
            assert_eq!(line(read(l).as_ref()), l, "{l}");
        }
    }

    #[test]
    fn the_search_is_said_in_words() {
        assert_eq!(sentence(Some(&Piece::Any(vec![tag("a"), tag("b")]))), "Catches posts tagged <b>a</b> or <b>b</b>.");
        assert_eq!(sentence(Some(&Piece::All(vec![tag("a"), Piece::Not(vec![tag("c")])]))), "Catches posts tagged <b>a</b> excluding posts tagged <b>c</b>.");
        assert_eq!(sentence(Some(&Piece::Not(vec![tag("c")]))), "Catches every post excluding posts tagged <b>c</b>.");
        assert_eq!(sentence(Some(&tag("*"))), "Catches every post.");
        assert_eq!(sentence(Some(&tag("dragon*"))), "Catches posts with a tag that has a word starting with <b>dragon</b>.");
    }
}
