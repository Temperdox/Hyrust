//! A chapter on its way in: BBCode and Markdown turned into HTML, the HTML
//! cut down to a reader's tags, lines of repeated punctuation made scene
//! breaks, and colours that cannot be read on the reader's dark page
//! dropped. [`reader_html`] does all of it, in that order, so no pass is
//! forgotten at one of the places a chapter comes in (old Vellum's lesson).

use std::sync::LazyLock;

use regex::{Captures, Regex};
use scraper::{Html, Node};

/// The scene break a line of repeated punctuation becomes.
pub const SCENE_BREAK: &str = "<div class=\"scene-break\" role=\"separator\">\u{2766}</div>";

/// Everything a chapter body goes through before it is kept.
pub fn reader_html(raw: &str) -> String {
    stylize_rules(&sanitize(&normalize_markup(raw)))
}

/// A chapter already made reader HTML elsewhere (old Vellum's, on
/// import): cut down to a reader's tags and its scene breaks made, but
/// not read for BBCode and Markdown again, which would take a story's own
/// asterisks for emphasis.
pub fn kept_html(html: &str) -> String {
    stylize_rules(&sanitize(html))
}

/// Words in a chapter: its text's runs of non-space, tags left out.
pub fn word_count(html: &str) -> u64 {
    text_of(html).split_whitespace().count() as u64
}

/// The text of some HTML, tags left out and entities read.
pub fn text_of(html: &str) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());
    html_escape::decode_html_entities(&TAG.replace_all(html, " ")).into_owned()
}

// --------------------------------------------------------- BBCode, Markdown

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}

/// A web address a link may have: http, https, or one on the same site.
fn safe_url(u: &str) -> String {
    let u = u.trim();
    let lower = u.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        u.replace('"', "%22").replace('<', "%3C").replace('>', "%3E")
    } else {
        "#".into()
    }
}

fn safe_colour(c: &str) -> String {
    static OK: LazyLock<Regex> = LazyLock::new(|| re(r"^(#[0-9a-fA-F]{3,8}|[a-zA-Z]+|rgba?\([\d,\s.%]+\))$"));
    let c = c.trim();
    if OK.is_match(c) { c.into() } else { "inherit".into() }
}

fn bb_size(n: &str) -> String {
    match n.trim().parse::<i64>() {
        Ok(v) if v <= 7 => match v {
            1 => ".72em",
            2 => ".85em",
            4 => "1.15em",
            5 => "1.4em",
            6 => "1.7em",
            7 => "2em",
            _ => "1em",
        }
        .into(),
        Ok(v) => format!("{}px", v.clamp(8, 64)),
        Err(_) => "1em".into(),
    }
}

const BB_SIMPLE: [(&str, &str, &str); 15] = [
    ("b", "<strong>", "</strong>"),
    ("i", "<em>", "</em>"),
    ("u", "<u>", "</u>"),
    ("s", "<s>", "</s>"),
    ("strike", "<s>", "</s>"),
    ("del", "<s>", "</s>"),
    ("sub", "<sub>", "</sub>"),
    ("sup", "<sup>", "</sup>"),
    ("center", "<div style=\"text-align:center\">", "</div>"),
    ("right", "<div style=\"text-align:right\">", "</div>"),
    ("left", "<div style=\"text-align:left\">", "</div>"),
    ("quote", "<blockquote>", "</blockquote>"),
    ("code", "<code>", "</code>"),
    ("pre", "<pre>", "</pre>"),
    ("spoiler", "<span class=\"spoiler\">", "</span>"),
];

fn bbcode_once(s: &str) -> String {
    static SIMPLE: LazyLock<Vec<(Regex, String)>> = LazyLock::new(|| {
        BB_SIMPLE.iter().map(|(t, o, c)| (re(&format!(r"(?is)\[{t}\](.*?)\[/{t}\]")), format!("{o}${{1}}{c}"))).collect()
    });
    static COLOUR: LazyLock<Regex> = LazyLock::new(|| re(r"(?is)\[color=(#?[0-9a-zA-Z(),.%\s]+?)\](.*?)\[/color\]"));
    static SIZE: LazyLock<Regex> = LazyLock::new(|| re(r"(?is)\[size=([^\]]+)\](.*?)\[/size\]"));
    static URL_NAMED: LazyLock<Regex> = LazyLock::new(|| re(r"(?is)\[url=([^\]]+)\](.*?)\[/url\]"));
    static URL: LazyLock<Regex> = LazyLock::new(|| re(r"(?is)\[url\](.*?)\[/url\]"));
    // pictures are not kept (a reader never fetches from the web): the
    // tag goes, its address with it
    static IMG: LazyLock<Regex> = LazyLock::new(|| re(r"(?is)\[img\](.*?)\[/img\]"));
    let mut s = s.to_string();
    for (r, to) in SIMPLE.iter() {
        s = r.replace_all(&s, to.as_str()).into_owned();
    }
    s = COLOUR.replace_all(&s, |c: &Captures| format!("<span style=\"color:{}\">{}</span>", safe_colour(&c[1]), &c[2])).into_owned();
    s = SIZE.replace_all(&s, |c: &Captures| format!("<span style=\"font-size:{}\">{}</span>", bb_size(&c[1]), &c[2])).into_owned();
    s = URL_NAMED.replace_all(&s, |c: &Captures| format!("<a href=\"{}\">{}</a>", safe_url(&c[1]), &c[2])).into_owned();
    s = URL.replace_all(&s, |c: &Captures| format!("<a href=\"{}\">{}</a>", safe_url(&c[1]), &c[1])).into_owned();
    IMG.replace_all(&s, "").into_owned()
}

fn bbcode(s: &str) -> String {
    static LIST: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\[/?list[^\]]*\]"));
    static ITEM: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\[\*\]\s?"));
    static HR: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\[hr\]"));
    static BR: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\[br\]"));
    let mut s = s.to_string();
    // nested tags come undone from the inside out, a round at a time
    for _ in 0..6 {
        let n = bbcode_once(&s);
        if n == s {
            break;
        }
        s = n;
    }
    s = LIST.replace_all(&s, |c: &Captures| if c[0].starts_with("[/") { "</ul>" } else { "<ul>" }).into_owned();
    s = ITEM.replace_all(&s, "<li>").into_owned();
    s = HR.replace_all(&s, "<hr>").into_owned();
    BR.replace_all(&s, "<br>").into_owned()
}

fn md_blocks(s: &str) -> String {
    static RULE: LazyLock<Regex> = LazyLock::new(|| re(r"^([*\-_]\s*){3,}$"));
    static HEAD: LazyLock<Regex> = LazyLock::new(|| re(r"^(#{1,4})\s+(.*)$"));
    let mut out = Vec::new();
    for line in s.split('\n') {
        let st = line.trim();
        // a line with markup in it is HTML already: left alone
        if line.contains('<') {
            out.push(line.to_string());
        } else if RULE.is_match(st) {
            out.push("<hr>".into());
        } else if let Some(c) = HEAD.captures(st) {
            let h = (c[1].len() + 1).min(6);
            out.push(format!("<h{h}>{}</h{h}>", &c[2]));
        } else if let Some(rest) = st.strip_prefix('>') {
            out.push(format!("<blockquote>{}</blockquote>", rest.strip_prefix(' ').unwrap_or(rest)));
        } else {
            out.push(line.to_string());
        }
    }
    out.join("\n")
}

/// `re`'s matches replaced by `to`, where `keep(before, after)` (the
/// characters either side of the match) allows it: the look-arounds the
/// `regex` crate does not have.
fn replace_where(text: &str, re: &Regex, keep: impl Fn(Option<char>, Option<char>) -> bool, to: impl Fn(&Captures) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut at = 0;
    while let Some(c) = re.captures_at(text, at) {
        let m = c.get(0).unwrap();
        let before = text[..m.start()].chars().next_back();
        let after = text[m.end()..].chars().next();
        if keep(before, after) {
            out.push_str(&text[last..m.start()]);
            out.push_str(&to(&c));
            last = m.end();
            at = m.end();
        } else {
            // try again one character on
            at = m.start() + text[m.start()..].chars().next().map_or(1, char::len_utf8);
        }
        if at >= text.len() {
            break;
        }
    }
    out.push_str(&text[last..]);
    out
}

fn md_inline(t: &str) -> String {
    static STRONG: LazyLock<Regex> = LazyLock::new(|| re(r"\*\*(\S(?:[^\n]*?\S)?)\*\*"));
    static STRONG_U: LazyLock<Regex> = LazyLock::new(|| re(r"__(\S(?:[^\n]*?\S)?)__"));
    static EM: LazyLock<Regex> = LazyLock::new(|| re(r"\*([^\s*](?:[^*\n]*?[^\s*])?)\*"));
    static EM_U: LazyLock<Regex> = LazyLock::new(|| re(r"_([^\s_](?:[^_\n]*?[^\s_])?)_"));
    static STRIKE: LazyLock<Regex> = LazyLock::new(|| re(r"~~(\S(?:[^\n]*?\S)?)~~"));
    static CODE: LazyLock<Regex> = LazyLock::new(|| re(r"`([^`]+)`"));
    static LINK: LazyLock<Regex> = LazyLock::new(|| re(r"\[([^\]]+)\]\((https?://[^)\s]+)\)"));
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut t = STRONG.replace_all(t, "<strong>${1}</strong>").into_owned();
    t = replace_where(&t, &STRONG_U, |b, a| !word(b) && !word(a), |c| format!("<strong>{}</strong>", &c[1]));
    t = replace_where(&t, &EM, |b, a| b != Some('*') && a != Some('*'), |c| format!("<em>{}</em>", &c[1]));
    t = replace_where(&t, &EM_U, |b, a| !word(b) && !word(a), |c| format!("<em>{}</em>", &c[1]));
    t = STRIKE.replace_all(&t, "<s>${1}</s>").into_owned();
    t = CODE.replace_all(&t, "<code>${1}</code>").into_owned();
    LINK.replace_all(&t, |c: &Captures| format!("<a href=\"{}\">{}</a>", safe_url(&c[2]), &c[1])).into_owned()
}

/// BBCode (`[i]`, `[b]`, `[color=]`, `[url=]`, ...) and Markdown made HTML,
/// from any site or file. Markdown inside tags is left alone.
pub fn normalize_markup(s: &str) -> String {
    if !s.contains(['[', '*', '_', '#', '~', '`', '>']) {
        return s.to_string();
    }
    static TAG: LazyLock<Regex> = LazyLock::new(|| re(r"<[^>]+>"));
    let blocks = md_blocks(&bbcode(s));
    let mut out = String::with_capacity(blocks.len());
    let mut last = 0;
    for m in TAG.find_iter(&blocks) {
        out.push_str(&md_inline(&blocks[last..m.start()]));
        out.push_str(m.as_str());
        last = m.end();
    }
    out.push_str(&md_inline(&blocks[last..]));
    out
}

// ------------------------------------------------------------ the HTML kept

/// Elements kept as they are.
const KEPT: [&str; 26] = [
    "p", "br", "hr", "div", "span", "blockquote", "h1", "h2", "h3", "h4", "h5", "h6", "ul", "ol", "li", "pre", "code", "strong", "em", "u", "s", "sub", "sup", "small", "a", "center",
];
/// Elements renamed to one kept.
const RENAMED: [(&str, &str); 5] = [("b", "strong"), ("i", "em"), ("strike", "s"), ("del", "s"), ("ins", "u")];
/// Elements dropped with all they hold: code, frames, pictures, forms.
const DROPPED: [&str; 18] = [
    "script", "style", "iframe", "frame", "frameset", "object", "embed", "noscript", "template", "head", "title", "svg", "math", "img", "picture", "video", "audio", "canvas",
];
const VOID: [&str; 2] = ["br", "hr"];
const CLASSES: [&str; 2] = ["scene-break", "spoiler"];
/// Style properties kept (a colour only when it can be read).
const STYLES: [&str; 6] = ["color", "font-weight", "font-style", "text-decoration", "text-align", "font-size"];

/// The HTML cut down to a reader's tags: known elements kept (`b` as
/// `strong` and so on), unknown ones unwrapped to their text, code,
/// frames, pictures and forms dropped with what they hold; attributes
/// kept only for a link's web address, a known class, and a few style
/// properties.
pub fn sanitize(html: &str) -> String {
    let doc = Html::parse_fragment(html);
    let mut out = String::with_capacity(html.len());
    for child in doc.root_element().children() {
        write_node(child, &mut out);
    }
    out
}

fn write_node(node: ego_tree::NodeRef<'_, Node>, out: &mut String) {
    match node.value() {
        Node::Text(t) => out.push_str(&html_escape::encode_text(&t[..])),
        Node::Element(e) => {
            let name = e.name().to_ascii_lowercase();
            if DROPPED.contains(&name.as_str()) || name == "form" || name == "button" || name == "select" || name == "textarea" || name == "input" {
                return;
            }
            let kept = RENAMED.iter().find(|(from, _)| *from == name).map(|(_, to)| *to).or_else(|| KEPT.iter().find(|k| **k == name).copied());
            let Some(kept) = kept else {
                for c in node.children() {
                    write_node(c, out);
                }
                return;
            };
            // `center` is a div standing in the middle
            let (tag, mut style) = if kept == "center" { ("div", "text-align:center".to_string()) } else { (kept, String::new()) };
            let mut attrs = String::new();
            if let Some(s) = e.attr("style") {
                let cleaned = clean_style(s);
                if !cleaned.is_empty() {
                    style = if style.is_empty() { cleaned } else { format!("{style};{cleaned}") };
                }
            }
            if !style.is_empty() {
                attrs.push_str(&format!(" style=\"{}\"", html_escape::encode_double_quoted_attribute(&style)));
            }
            if let Some(class) = e.attr("class") {
                let ours: Vec<&str> = class.split_whitespace().filter(|c| CLASSES.contains(c)).collect();
                if !ours.is_empty() {
                    attrs.push_str(&format!(" class=\"{}\"", ours.join(" ")));
                }
                if ours.contains(&"scene-break") {
                    attrs.push_str(" role=\"separator\"");
                }
            }
            if tag == "a" {
                let href = safe_url(e.attr("href").unwrap_or(""));
                if href == "#" {
                    // a link to nowhere is its text
                    for c in node.children() {
                        write_node(c, out);
                    }
                    return;
                }
                attrs.push_str(&format!(" href=\"{}\"", html_escape::encode_double_quoted_attribute(&href)));
            }
            out.push('<');
            out.push_str(tag);
            out.push_str(&attrs);
            out.push('>');
            if VOID.contains(&tag) {
                return;
            }
            for c in node.children() {
                write_node(c, out);
            }
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
        }
        _ => {
            for c in node.children() {
                write_node(c, out);
            }
        }
    }
}

// ------------------------------------------------------------- colours

/// The reader's lightest ground (old Vellum's midnight `--ink-void`).
const READER_GROUND: (u8, u8, u8) = (0x0e, 0x15, 0x26);
/// WCAG's floor for large text.
const LEAST_CONTRAST: f64 = 3.0;

fn parse_colour(v: &str) -> Option<(u8, u8, u8)> {
    static RGB: LazyLock<Regex> = LazyLock::new(|| re(r"^rgba?\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})"));
    let v = v.trim().to_ascii_lowercase();
    let hex = |s: &str| u8::from_str_radix(s, 16).ok();
    if let Some(h) = v.strip_prefix('#') {
        if h.len() == 3 && h.is_ascii() {
            let d: Vec<u8> = h.chars().filter_map(|c| hex(&format!("{c}{c}"))).collect();
            return (d.len() == 3).then(|| (d[0], d[1], d[2]));
        }
        if h.len() >= 6 && h.is_ascii() {
            return Some((hex(&h[0..2])?, hex(&h[2..4])?, hex(&h[4..6])?));
        }
        return None;
    }
    if let Some(c) = RGB.captures(&v) {
        let n = |i: usize| c[i].parse::<u32>().ok().map(|x| x.min(255) as u8);
        return Some((n(1)?, n(2)?, n(3)?));
    }
    Some(match v.as_str() {
        "black" => (0, 0, 0),
        "white" => (255, 255, 255),
        "gray" | "grey" => (128, 128, 128),
        "silver" => (192, 192, 192),
        "dimgray" | "dimgrey" => (105, 105, 105),
        "darkgray" | "darkgrey" => (169, 169, 169),
        "navy" => (0, 0, 128),
        "maroon" => (128, 0, 0),
        "purple" => (128, 0, 128),
        "darkslategray" | "darkslategrey" => (47, 79, 79),
        _ => return None,
    })
}

fn luminance((r, g, b): (u8, u8, u8)) -> f64 {
    let chan = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * chan(r) + 0.7152 * chan(g) + 0.0722 * chan(b)
}

fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
    let (la, lb) = (luminance(a) + 0.05, luminance(b) + 0.05);
    la.max(lb) / la.min(lb)
}

/// A colour that can be read on the reader's page; one not understood is
/// left as the author chose it.
pub fn readable(value: &str) -> bool {
    parse_colour(value).is_none_or(|c| contrast(c, READER_GROUND) >= LEAST_CONTRAST)
}

/// A style attribute with only what a reader keeps: grounds always go
/// (the reader gives the page), a colour only when it cannot be read.
pub fn clean_style(style: &str) -> String {
    let mut kept = Vec::new();
    for decl in style.split(';') {
        let Some((prop, value)) = decl.split_once(':') else { continue };
        let (prop, value) = (prop.trim().to_ascii_lowercase(), value.trim());
        if !STYLES.contains(&prop.as_str()) || value.is_empty() || value.contains(['(', '\\', '<', '>', '"']) && prop != "color" {
            continue;
        }
        if prop == "color" && (!readable(value) || value.contains(['\\', '<', '>', '"', ';'])) {
            continue;
        }
        kept.push(format!("{prop}:{value}"));
    }
    kept.join(";")
}

// --------------------------------------------------------- scene breaks

/// Characters a line of which, and nothing else, is a scene break.
const RULE_CHARS: &str = "=-_~*#+\u{2014}\u{2013}\u{2500}\u{2501}\u{b7}\u{2022}\u{b0}";

/// A fragment of a paragraph that is only a divider: four or more of one
/// character from [`RULE_CHARS`], spaced or not. A mix (`-=-=-=`) might be
/// art, so it stays.
fn is_rule(fragment: &str) -> bool {
    let text = text_of(fragment).replace('\u{a0}', " ");
    let mut chars = text.chars().filter(|c| !c.is_whitespace());
    let Some(first) = chars.next() else { return false };
    if !RULE_CHARS.contains(first) {
        return false;
    }
    let mut n = 1;
    for c in chars {
        if c != first {
            return false;
        }
        n += 1;
    }
    n >= 4
}

/// Lines of repeated punctuation inside paragraphs made scene breaks; a
/// paragraph without one is kept byte for byte.
pub fn stylize_rules(html: &str) -> String {
    static PARA: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)<p[^>]*>(.*?)</p>"));
    static BREAKS: LazyLock<Regex> = LazyLock::new(|| re(r"(?:<br\s*/?>\s*)+"));
    if !html.chars().any(|c| RULE_CHARS.contains(c)) {
        return html.to_string();
    }
    PARA.replace_all(html, |c: &Captures| {
        let parts: Vec<&str> = BREAKS.split(&c[1]).collect();
        if !parts.iter().any(|p| is_rule(p)) {
            return c[0].to_string();
        }
        let (mut out, mut buf) = (String::new(), Vec::new());
        let flush = |out: &mut String, buf: &mut Vec<&str>| {
            let body = buf.join("<br>");
            if !body.trim().is_empty() {
                out.push_str(&format!("<p>{}</p>", body.trim()));
            }
            buf.clear();
        };
        for p in parts {
            if is_rule(p) {
                flush(&mut out, &mut buf);
                out.push_str(SCENE_BREAK);
            } else {
                buf.push(p);
            }
        }
        flush(&mut out, &mut buf);
        out
    })
    .into_owned()
}

/// Plain text made paragraphs: blank lines part them when the text has
/// any; when it has none, every line is one (old Vellum's rule: a file of
/// one line a paragraph read as one paragraph is unreadable).
pub fn text_to_html(text: &str) -> String {
    static BLANK: LazyLock<Regex> = LazyLock::new(|| re(r"\n[ \t]*\n"));
    static PARTS: LazyLock<Regex> = LazyLock::new(|| re(r"\n[ \t]*\n+"));
    let t = text.replace("\r\n", "\n").replace('\r', "\n");
    let parts: Vec<&str> = if BLANK.is_match(&t) { PARTS.split(&t).collect() } else { t.split('\n').collect() };
    parts
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(|p| format!("<p>{}</p>", html_escape::encode_text(p).replace('\n', "<br>")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_frames_pictures_and_events_never_reach_a_reader() {
        let raw = r#"<p onclick="x()">Hi <b>there</b><script>alert(1)</script></p><iframe src="https://x.invalid"></iframe><img src="https://x.invalid/a.png"><a href="javascript:alert(1)">link</a><a href="https://example.com/a" target="_blank">ok</a>"#;
        let out = reader_html(raw);
        assert_eq!(out, "<p>Hi <strong>there</strong></p>link<a href=\"https://example.com/a\">ok</a>");
    }

    #[test]
    fn unknown_elements_keep_their_text() {
        assert_eq!(sanitize("<article><section><p>a</p></section> b</article>"), "<p>a</p> b");
    }

    #[test]
    fn bbcode_and_markdown_become_html() {
        assert_eq!(normalize_markup("[b]bold[/b] and [i]it[/i]"), "<strong>bold</strong> and <em>it</em>");
        assert_eq!(normalize_markup("**bold** and *it* and _it_"), "<strong>bold</strong> and <em>it</em> and <em>it</em>");
        // inside a word, underscores are the word's
        assert_eq!(normalize_markup("snake_case_name"), "snake_case_name");
        assert_eq!(normalize_markup("[url=https://a.example/x]here[/url]"), "<a href=\"https://a.example/x\">here</a>");
        assert_eq!(normalize_markup("[url=javascript:x]here[/url]"), "<a href=\"#\">here</a>");
        assert_eq!(normalize_markup("[b][i]both[/i][/b]"), "<strong><em>both</em></strong>");
    }

    #[test]
    fn a_line_of_one_repeated_mark_is_a_scene_break() {
        let out = stylize_rules("<p>before<br>* * * *<br>after</p><p>-=-=-=-=</p>");
        assert_eq!(out, format!("<p>before</p>{SCENE_BREAK}<p>after</p><p>-=-=-=-=</p>"));
        assert_eq!(stylize_rules("<p>===</p>"), "<p>===</p>");
    }

    #[test]
    fn colours_that_cannot_be_read_on_the_dark_page_go() {
        assert_eq!(clean_style("color: #000000; font-weight: bold; background: white"), "font-weight:bold");
        assert_eq!(clean_style("color:#f4a9c9"), "color:#f4a9c9");
        assert_eq!(clean_style("color: rgb(10, 10, 10)"), "");
        assert_eq!(clean_style("position:fixed;color:weird"), "color:weird");
        let out = reader_html("<p><span style=\"color:black\">dark</span></p>");
        assert_eq!(out, "<p><span>dark</span></p>");
    }

    #[test]
    fn text_becomes_paragraphs() {
        assert_eq!(text_to_html("one\ntwo\n\nthree"), "<p>one<br>two</p><p>three</p>");
        assert_eq!(text_to_html("one\ntwo"), "<p>one</p><p>two</p>");
        assert_eq!(text_to_html("a < b"), "<p>a &lt; b</p>");
    }

    #[test]
    fn words_are_counted_without_tags() {
        assert_eq!(word_count("<p>one <em>two</em></p><p>three&nbsp;four</p>"), 4);
    }
}
