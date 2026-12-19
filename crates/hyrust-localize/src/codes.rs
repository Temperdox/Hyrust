//! The control codes in a game's text, and keeping them out of the
//! model's hands.
//!
//! The text being Japanese, a backslash with Latin letters or a symbol
//! after it is a code whether or not it is known here; so are `%1` and a
//! tag of Latin letters (`<br>`, `<WordWrap>`). What a code is for decides
//! what is done with it ([`Role`]): the engine's own codes and those of
//! the message plugins most games use (Yanfly's Message Core for MV,
//! VisuStella's for MZ) are known by name, and one that is not known is
//! kept exactly as it was.
//!
//! A line is [`mask`]ed before it is asked for: the codes at its ends,
//! and those that have nothing to do with the words (a name box, a face,
//! a window setting), are taken off and put back as they were; a pause is
//! taken out and put back at the same sentence break; and a code that
//! belongs to the words (a name or number the game fills in, a colour
//! around a word) becomes a numbered marker, `{1}`, that the model moves
//! with the words. The model never sees a backslash.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Value, json};

/// What a code is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Shows a name over the message: what it holds is text for the player.
    NameBox,
    /// Stands for a word or number the game fills in.
    Word,
    /// A small picture in the line.
    Icon,
    /// Changes how the text after it looks: colour, size, font.
    Style,
    /// A wait, or how fast the text comes.
    Pause,
    /// Sets something about the whole message: its face, its window.
    Setting,
    /// Anything else, and every code not known here: kept where it is.
    Other,
}

/// One code found in a text.
#[derive(Clone, Debug)]
pub struct Code {
    pub at: Range<usize>,
    pub role: Role,
    /// Is it one of the codes known by name?
    pub known: bool,
    /// Does it start with a backslash (not `%1` or a tag)?
    pub back: bool,
}

fn re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\\([A-Za-z]+)\[[^\]\n]*\]|\\([A-Za-z]+)<[^>\n]*>|\\([{}.|!><^$\\])|\\([A-Za-z]+)|(%\d)|<(/?[A-Za-z][A-Za-z0-9 _]*)(?::[^<>\n]*)?>").unwrap_or_else(|_| unreachable!()))
}

/// A marker, as it is written and as a model may write it back.
fn marker_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[{｛]\s*(\d+)\s*[}｝]").unwrap_or_else(|_| unreachable!()))
}

/// Where a sentence ends.
fn break_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"[。．！？!?…‥.]+[」』）)"'”’]*"#).unwrap_or_else(|_| unreachable!()))
}

/// The codes with no bracket that are known: a longer run of letters that
/// starts with one is that code and then text (`\G` and a word after it).
const BARE: [&str; 5] = ["LASTGAINOBJ", "FR", "FB", "FI", "G"];

/// The codes of `s`, in order.
pub fn find(s: &str) -> Vec<Code> {
    re().captures_iter(s)
        .filter_map(|c| {
            let all = c.get(0)?;
            let up = |i: usize| c.get(i).map(|m| m.as_str().to_ascii_uppercase());
            let mut at = all.range();
            let (role, known) = if let Some(n) = up(1) {
                match n.as_str() {
                    "V" | "N" | "P" | "NC" | "NI" | "NW" | "NA" | "NS" | "NT" | "NE" | "AC" | "AN" | "PC" | "PN" | "II" | "IW" | "IA" | "IS" | "IT" => (Role::Word, true),
                    "C" | "FS" | "OC" | "OW" => (Role::Style, true),
                    "I" => (Role::Icon, true),
                    "W" => (Role::Pause, true),
                    "AF" | "PF" | "MSGPOSX" | "MSGPOSY" | "MSGWIDTH" | "MSGROWS" | "AUTOEVENT" | "AUTOACTOR" | "AUTOPARTY" | "AUTOENEMY" => (Role::Setting, true),
                    "PX" | "PY" => (Role::Other, true),
                    n if n.ends_with("NAME") || n.ends_with("QUANTITY") => (Role::Word, true),
                    _ => (Role::Other, false),
                }
            } else if let Some(n) = up(2) {
                match n.as_str() {
                    "N" | "NC" | "NR" | "ND" | "NDC" | "NDR" | "NT" | "NTC" | "NTR" => (Role::NameBox, true),
                    "FN" => (Role::Style, true),
                    _ => (Role::Other, false),
                }
            } else if let Some(sym) = c.get(3) {
                match sym.as_str() {
                    "{" | "}" => (Role::Style, true),
                    "$" => (Role::Setting, true),
                    "\\" => (Role::Other, true),
                    _ => (Role::Pause, true),
                }
            } else if let Some(n) = up(4) {
                match BARE.iter().find(|b| n.starts_with(**b)) {
                    Some(b) => {
                        at.end = at.start + 1 + b.len();
                        (if matches!(*b, "G" | "LASTGAINOBJ") { Role::Word } else { Role::Style }, true)
                    }
                    None => (Role::Other, false),
                }
            } else if c.get(5).is_some() {
                (Role::Word, true)
            } else {
                match up(6)?.trim_start_matches('/').trim() {
                    "B" | "I" | "LEFT" | "CENTER" | "RIGHT" | "COLORLOCK" => (Role::Style, true),
                    "WORDWRAP" | "POSITION" | "COORDINATES" | "DIMENSIONS" | "OFFSET" | "AUTO" => (Role::Setting, true),
                    "BR" | "LINE BREAK" => (Role::Other, true),
                    _ => (Role::Other, false),
                }
            };
            Some(Code { at, role, known, back: all.as_str().starts_with('\\') })
        })
        .collect()
}

/// `s` without its codes: what is left is what the player reads.
pub fn plain(s: &str) -> String {
    without(s, |_| true)
}

/// `s` without the codes that say nothing to a reader (a name box, a
/// pause, a colour): the ones that stand for a word stay.
pub fn for_reading(s: &str) -> String {
    without(s, |c| matches!(c.role, Role::NameBox | Role::Style | Role::Pause | Role::Setting)).trim().to_string()
}

/// A translation with the punctuation of Japanese writing made that of
/// the language it is now in: the ellipsis a Japanese font draws as dots
/// in the middle of the line becomes three full stops, and full-width
/// marks and spaces become plain ones. What a code holds is left alone.
pub fn tidy(s: &str) -> String {
    static DOTS: OnceLock<Regex> = OnceLock::new();
    let dots = DOTS.get_or_init(|| Regex::new("[\u{2026}\u{22EF}\u{2025}]+|[\u{30FB}\u{FF65}]{2,}").unwrap_or_else(|_| unreachable!()));
    let plain = |text: &str| -> String {
        dots.replace_all(text, "...")
            .chars()
            .map(|c| match c {
                '\u{3000}' => ' ',
                '\u{3002}' => '.',
                '\u{3001}' => ',',
                '\u{300C}' | '\u{300D}' | '\u{300E}' | '\u{300F}' => '"',
                '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
                c => c,
            })
            .collect()
    };
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    for c in find(s) {
        out.push_str(&plain(&s[last..c.at.start]));
        out.push_str(&s[c.at.clone()]);
        last = c.at.end;
    }
    out.push_str(&plain(&s[last..]));
    out
}

fn without(s: &str, which: impl Fn(&Code) -> bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    for c in find(s) {
        if which(&c) {
            out.push_str(&s[last..c.at.start]);
            last = c.at.end;
        }
    }
    out.push_str(&s[last..]);
    out
}

/// A code as it is compared: letters alike, and a name box without the
/// name it shows.
fn norm(raw: &str, role: Role) -> String {
    let up = raw.to_ascii_uppercase();
    match (role, up.find('<')) {
        (Role::NameBox, Some(at)) => format!("{}<>", &up[..at]),
        _ => up,
    }
}

/// A code's name without what it holds, for a list: `\AA[ ]`, `\F`.
fn shape(raw: &str) -> String {
    if raw.starts_with('\\') {
        match raw.find(['[', '<']).filter(|at| *at > 1) {
            Some(at) => format!("{}{}", &raw[..at], if raw[at..].starts_with('[') { "[ ]" } else { "< >" }),
            None => raw.to_string(),
        }
    } else {
        match raw.find(':') {
            Some(at) => format!("{}>", raw[..at].trim_end()),
            None => raw.to_string(),
        }
    }
}

/// The codes of `s` that are not known by name, as they are listed, each
/// with whether it holds Japanese.
pub fn unknown(s: &str) -> Vec<(String, bool)> {
    find(s).iter().filter(|c| !c.known).map(|c| (shape(&s[c.at.clone()]), crate::rpgm::japanese(&s[c.at.clone()]))).collect()
}

/// The markers written in `s`, in order.
pub fn markers_in(s: &str) -> Vec<String> {
    marker_re().find_iter(s).map(|m| m.as_str().to_string()).collect()
}

/// A code that became a marker.
#[derive(Clone, Debug)]
pub struct Mark {
    pub n: usize,
    pub raw: String,
    pub role: Role,
}

impl Mark {
    /// What it stands for, in words for the model.
    fn said(&self) -> &'static str {
        let up = self.raw.to_ascii_uppercase();
        match self.role {
            Role::Word if up.starts_with("\\V[") => "a number or word the game fills in",
            Role::Word if up == "\\G" => "the name of the game's money",
            Role::Word if up.starts_with('%') => "a name or number the game fills in",
            Role::Word => "a name the game fills in",
            Role::Icon => "a small picture shown at this place",
            Role::Style if up == "\\C[0]" => "the colour goes back to normal from here",
            Role::Style if up.starts_with("\\C[") => "the text changes colour from here",
            Role::Style if up == "\\{" => "the text gets bigger from here",
            Role::Style if up == "\\}" => "the text gets smaller from here",
            Role::Style => "the look of the text changes from here",
            _ if up == "<BR>" || up == "<LINE BREAK>" => "a line break",
            _ => "something the game does or shows at this place",
        }
    }
}

/// A line as the model is given it, with what was taken off.
#[derive(Clone, Debug, Default)]
pub struct Masked {
    /// The words, with a marker where a code belongs to them. Empty when
    /// the line is codes and nothing else.
    pub text: String,
    pub marks: Vec<Mark>,
    /// The names its name boxes show.
    pub names: Vec<String>,
    lead: String,
    trail: String,
    /// The codes taken off, as they are compared.
    stripped: Vec<String>,
    /// The pauses taken out of the words: the sentence break each came
    /// after (counted from one), and the code.
    pauses: Vec<(usize, String)>,
    breaks: usize,
    /// `{3}` written in the text itself: not a marker.
    literal: BTreeSet<usize>,
}

/// Take the codes of `source` out of the model's way.
pub fn mask(source: &str) -> Masked {
    let codes = find(source);
    let edge = |c: &Code| !matches!(c.role, Role::Word | Role::Icon);
    // the codes before the first word and after the last
    let (mut a, mut pos) = (0, 0);
    while a < codes.len() && edge(&codes[a]) && source[pos..codes[a].at.start].trim().is_empty() {
        pos = codes[a].at.end;
        a += 1;
    }
    let (mut b, mut end) = (codes.len(), source.len());
    while b > a && edge(&codes[b - 1]) && source[codes[b - 1].at.end..end].trim().is_empty() {
        end = codes[b - 1].at.start;
        b -= 1;
    }
    // a colour that starts at the edge and ends among the words stays with
    // the words: its other half is a marker there
    if codes[a..b].iter().any(|c| c.role == Role::Style) {
        if let Some(i) = codes[..a].iter().position(|c| c.role == Role::Style) {
            a = i;
        }
        if let Some(i) = codes[b..].iter().rposition(|c| c.role == Role::Style) {
            b += i + 1;
        }
    }
    let pos = if a == 0 { 0 } else { codes[a - 1].at.end };
    let end = if b == codes.len() { source.len() } else { codes[b].at.start };
    // the space between an edge's codes and the words goes with the codes
    let pos = if a == 0 { 0 } else { pos + (source[pos..end].len() - source[pos..end].trim_start().len()) };
    let end = if b == codes.len() { source.len() } else { pos + source[pos..end].trim_end().len() };

    let literal: BTreeSet<usize> = marker_re().captures_iter(source).filter_map(|c| c[1].parse().ok()).collect();
    let mut m = Masked { lead: source[..pos].to_string(), trail: source[end..].to_string(), names: crate::rpgm::tag_names(source), literal, ..Masked::default() };
    let key = |c: &Code| norm(&source[c.at.clone()], c.role);
    m.stripped = codes[..a].iter().chain(&codes[b..]).map(key).collect();
    let mut next = m.literal.last().copied().unwrap_or(0) + 1;
    let mut out = String::new();
    let mut last = pos;
    for c in &codes[a..b] {
        out.push_str(&source[last..c.at.start]);
        last = c.at.end;
        let raw = &source[c.at.clone()];
        match c.role {
            Role::NameBox | Role::Setting => {
                m.lead.push_str(raw);
                m.stripped.push(key(c));
            }
            Role::Pause => {
                // put back only where a sentence ends: anywhere else its
                // place among the words of another language is not known
                let said = out.trim_end();
                if break_re().find_iter(said).last().is_some_and(|b| b.end() == said.len()) {
                    m.pauses.push((break_re().find_iter(said).count(), raw.to_string()));
                }
                m.stripped.push(key(c));
            }
            role => {
                m.marks.push(Mark { n: next, raw: raw.to_string(), role });
                out.push_str(&format!("{{{next}}}"));
                next += 1;
            }
        }
    }
    out.push_str(&source[last..end]);
    m.text = out.trim().to_string();
    m.breaks = break_re().find_iter(&m.text).count();
    m
}

impl Masked {
    /// What each marker of the line stands for, for the model.
    pub fn markers(&self) -> Value {
        Value::Object(self.marks.iter().map(|m| (format!("{{{}}}", m.n), json!(m.said()))).collect())
    }

    /// The model's `answer` with the codes back in it. Err when a marker
    /// that stands for a word is missing or doubled, or a code was written
    /// by hand; a colour whose markers did not come back right is dropped,
    /// and noted.
    pub fn restore(&self, answer: &str) -> Result<(String, Option<String>), String> {
        let t = answer.trim();
        if t.is_empty() {
            return Err("no translation came back".into());
        }
        if let Some(c) = find(t).iter().find(|c| c.back) {
            return Err(format!("a code was written ({}): only the markers stand for codes, and the line must have no backslash", &t[c.at.clone()]));
        }
        let mark = |n: usize| self.marks.iter().find(|m| m.n == n);
        let mut seen: BTreeMap<usize, usize> = BTreeMap::new();
        let mut styles = Vec::new();
        for c in marker_re().captures_iter(t) {
            let n: usize = c[1].parse().unwrap_or(0);
            match mark(n) {
                Some(m) => {
                    *seen.entry(n).or_default() += 1;
                    if m.role == Role::Style {
                        styles.push(n);
                    }
                }
                None if self.literal.contains(&n) => {}
                None => return Err(format!("{{{n}}} is not a marker of this line")),
            }
        }
        for m in self.marks.iter().filter(|m| m.role != Role::Style) {
            if seen.get(&m.n) != Some(&1) {
                return Err(format!("the marker {{{}}} ({}) must be in the line exactly once", m.n, m.said()));
            }
        }
        let styled = styles == self.marks.iter().filter(|m| m.role == Role::Style).map(|m| m.n).collect::<Vec<_>>();
        // the pauses, where the same sentence ends
        let mut body = t.to_string();
        if !self.pauses.is_empty() {
            let ends: Vec<usize> = break_re().find_iter(t).map(|b| b.end()).collect();
            if ends.len() == self.breaks {
                for (k, raw) in self.pauses.iter().rev() {
                    body.insert_str(ends[k - 1], raw);
                }
            }
        }
        let mut body = marker_re()
            .replace_all(&body, |c: &regex::Captures| match c[1].parse().ok().and_then(mark) {
                Some(m) if styled || m.role != Role::Style => m.raw.clone(),
                Some(_) => String::new(),
                None => c[0].to_string(),
            })
            .into_owned();
        if !styled {
            body = body.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
        }
        let note = (!styled).then(|| "the colour or size of some words was dropped: its markers did not come back in their places".to_string());
        Ok((format!("{}{}{}", self.lead, body.trim(), self.trail), note))
    }

    /// A translation written with the codes themselves (as they were asked
    /// for once), as an answer with markers: for [`Masked::restore`]. Err
    /// when it has a code the line does not.
    pub fn from_raw(&self, raw: &str) -> Result<String, String> {
        let mut used = vec![false; self.marks.len()];
        let mut stripped = self.stripped.clone();
        let mut out = String::new();
        let mut last = 0;
        for c in find(raw) {
            let code = &raw[c.at.clone()];
            let key = norm(code, c.role);
            out.push_str(&raw[last..c.at.start]);
            last = c.at.end;
            if let Some(i) = self.marks.iter().enumerate().position(|(i, m)| !used[i] && norm(&m.raw, m.role) == key) {
                used[i] = true;
                out.push_str(&format!("{{{}}}", self.marks[i].n));
            } else if let Some(i) = stripped.iter().position(|s| *s == key) {
                stripped.swap_remove(i);
            } else if c.back {
                return Err(format!("control codes changed ({code} is not in the line)"));
            } else {
                out.push_str(code);
            }
        }
        out.push_str(&raw[last..]);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_told_apart_by_what_they_are_for() {
        let roles = |s: &str| find(s).iter().map(|c| (s[c.at.clone()].to_string(), c.role, c.known)).collect::<Vec<_>>();
        assert_eq!(
            roles("\\AA[1]\\F\\N<アキ>\\C[2]\\n[1]\\C[0]は%1を\\I[5]\\.\\$<br><WordWrap>"),
            [
                ("\\AA[1]".to_string(), Role::Other, false),
                ("\\F".to_string(), Role::Other, false),
                ("\\N<アキ>".to_string(), Role::NameBox, true),
                ("\\C[2]".to_string(), Role::Style, true),
                ("\\n[1]".to_string(), Role::Word, true),
                ("\\C[0]".to_string(), Role::Style, true),
                ("%1".to_string(), Role::Word, true),
                ("\\I[5]".to_string(), Role::Icon, true),
                ("\\.".to_string(), Role::Pause, true),
                ("\\$".to_string(), Role::Setting, true),
                ("<br>".to_string(), Role::Other, true),
                ("<WordWrap>".to_string(), Role::Setting, true),
            ]
        );
        // a known code and then a word in Latin letters
        assert_eq!(roles("\\GOLDです"), [("\\G".to_string(), Role::Word, true)]);
        assert_eq!(unknown("\\AA[1]\\F\\pic<絵>\\N<アキ><Foo: 1>"), [("\\AA[ ]".to_string(), false), ("\\F".to_string(), false), ("\\pic< >".to_string(), true), ("<Foo>".to_string(), false)]);
        assert_eq!(plain("\\N<アキ>\\C[2]Yes\\C[0]"), "Yes");
        assert_eq!(for_reading("\\N<アキ>\\C[2]\\N[1]\\C[0]です\\!"), "\\N[1]です");
    }

    #[test]
    fn japanese_punctuation_becomes_plain_in_a_translation() {
        assert_eq!(tidy("(\u{2026}But honestly,"), "(...But honestly,");
        assert_eq!(tidy("Huh\u{2026}\u{2026}\u{FF01}\u{FF1F}\u{3000}\u{300C}No\u{300D}\u{3002}"), "Huh...!? \"No\".");
        assert_eq!(tidy("\u{30FB}\u{30FB}\u{30FB}Fine. \u{22EF}"), "...Fine. ...");
        // a name box's name and a code's own text are not the words
        assert_eq!(tidy("\\N<\u{30A2}\u{30AD}\u{FF01}>\\C[2]Yes\u{FF01}\\C[0]"), "\\N<\u{30A2}\u{30AD}\u{FF01}>\\C[2]Yes!\\C[0]");
        // one dot between two names is a name's own
        assert_eq!(tidy("John\u{30FB}Smith"), "John\u{30FB}Smith");
    }

    #[test]
    fn the_codes_at_the_ends_come_off_and_go_back_as_they_were() {
        let m = mask("\\AA[1]\\F\\N<アキ>「もう帰った？」\\^");
        assert_eq!((m.text.as_str(), m.marks.len(), m.names.clone()), ("「もう帰った？」", 0, vec!["アキ".to_string()]));
        assert_eq!(m.restore("\"Home already?\"").unwrap(), ("\\AA[1]\\F\\N<アキ>\"Home already?\"\\^".to_string(), None));
        // a name box on a line of its own, and one among the words
        assert_eq!(mask("\\N<アキ>\nはい").restore("Yes").unwrap().0, "\\N<アキ>\nYes");
        assert_eq!(mask("はい\\N<アキ>です").restore("Yes it is").unwrap().0, "\\N<アキ>Yes it is");
        // nothing but codes: nothing to ask
        assert!(mask("\\N<アキ>\\|").text.is_empty());
        // no code at all
        assert_eq!(mask(" はい ").restore(" Yes ").unwrap().0, "Yes");
        // the model may not write a code itself
        assert!(m.restore("\\N<Aki>\"Home already?\"").is_err());
    }

    #[test]
    fn a_code_among_the_words_is_a_marker_that_moves_with_them() {
        let m = mask("\\N[1]は\\C[2]薬草\\C[0]を\\V[3]個持っている。");
        assert_eq!(m.text, "{1}は{2}薬草{3}を{4}個持っている。");
        assert_eq!(m.markers()["{1}"], "a name the game fills in");
        assert_eq!(m.restore("{1} has {4} {2}herbs{3}.").unwrap(), ("\\N[1] has \\V[3] \\C[2]herbs\\C[0].".to_string(), None));
        // a model's own way of writing a marker
        assert_eq!(m.restore("{ 1 } has ｛4｝ {2}herbs{3}.").unwrap().0, "\\N[1] has \\V[3] \\C[2]herbs\\C[0].");
        // a colour that did not come back right is dropped, and the words kept
        let (text, note) = m.restore("{1} has {4} herbs{3}.").unwrap();
        assert_eq!(text, "\\N[1] has \\V[3] herbs.");
        assert!(note.unwrap().contains("colour"));
        assert_eq!(m.restore("{1} has {4} {3}herbs{2}.").unwrap().0, "\\N[1] has \\V[3] herbs.");
        // a name or number that did not is asked for again
        assert!(m.restore("They have {4} {2}herbs{3}.").is_err());
        assert!(m.restore("{1} {1} has {4} {2}herbs{3}.").is_err());
        assert!(m.restore("{1} has {4} {2}herbs{3} {7}.").is_err());
        // a colour for the whole line is not the model's to keep
        let m = mask("\\C[2]全部赤い。\\C[0]");
        assert_eq!((m.text.as_str(), m.restore("All red.").unwrap().0.as_str()), ("全部赤い。", "\\C[2]All red.\\C[0]"));
        // one that starts at the edge and ends among the words stays whole
        assert_eq!(mask("\\C[2]アキ\\C[0]は来た。").text, "{1}アキ{2}は来た。");
        // braces of the text's own are not markers
        let m = mask("{1}と\\V[1]");
        assert_eq!((m.text.as_str(), m.restore("{1} and {2}").unwrap().0.as_str()), ("{1}と{2}", "{1} and \\V[1]"));
    }

    #[test]
    fn a_pause_goes_back_where_the_same_sentence_ends() {
        let m = mask("えっ……\\.本当に？\\|うそだ。");
        assert_eq!(m.text, "えっ……本当に？うそだ。");
        assert_eq!(m.restore("Huh... Really? No way.").unwrap().0, "Huh...\\. Really?\\| No way.");
        // the sentences do not match: the words without the pauses
        assert_eq!(m.restore("Huh, really? No way.").unwrap().0, "Huh, really? No way.");
        // a pause inside a sentence has no place in another language
        assert_eq!(mask("もう\\.帰った。").restore("Home already.").unwrap().0, "Home already.");
    }

    #[test]
    fn a_translation_written_with_the_codes_is_read_as_one_with_markers() {
        let m = mask("\\F\\N<アキ>\\V[1]個\\.ある。");
        assert_eq!(m.from_raw("\\F \\N<AKI>There are \\v[1].").unwrap(), " There are {1}.");
        assert_eq!(m.restore(&m.from_raw("There are \\V[1]. \\F \\N<AKI>").unwrap()).unwrap().0, "\\F\\N<アキ>There are \\V[1].");
        assert!(m.from_raw("There are \\V[2].").is_err());
        assert!(m.restore(&m.from_raw("There are some.").unwrap()).is_err());
    }
}
