//! Vellum, the stories app: the fourth face of a Hyrust, on the management
//! view's connection as Nexus is, in a light purple.
//!
//! Its pages: the library (stories as cards, with a search, the site,
//! favourites and unread, sorting), authors, tags, and settings (the
//! reader's look everywhere, moving from old Vellum). A story opens in the
//! reader: its chapters one at a time, set out by the reader look laid
//! together from three levels (everywhere, the author's, the story's),
//! where you stopped kept as you read; at the end of the last chapter its
//! summary, its tags to change, and more like it.
//!
//! The text comes from the server already cut down to a reader's tags
//! (`hyrust-vellum`); [`blocks_of`] reads that small HTML into paragraphs
//! of styled runs.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Align, Color32, Context, FontFamily, FontId, Galley, Id, Rect, Sense, Stroke, TextureHandle, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{ChapterText, GameTag, ReaderLook, Story, StoryAuthor, StoryBody, StoryCard, StoryList, StoryProgress, StorySearch, StorySort, VellumImport, VellumImportBody};
use hyrust_client::Client;

use crate::keys::{note, wrapped};
use crate::kit::text::{BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::Tokens;
use crate::kit::{self, Button, Field, MenuItem, MenuSection};
use crate::search::commas;
use crate::stream::Scope;
use crate::suggest::{Sep, Suggest};

/// A story card in the library: as wide as this at least, this tall.
const CARD_MIN_W: f32 = 320.0;
const CARD_H: f32 = 244.0;
/// The coloured band across a story card's top.
const CARD_BAND: f32 = 52.0;
const GAP: f32 = 14.0;

const SORTS: [(&str, StorySort, bool); 7] = [
    ("Newest saved", StorySort::Added, true),
    ("Newest published", StorySort::Published, true),
    ("Highest score", StorySort::Score, true),
    ("Title", StorySort::Title, false),
    ("Author", StorySort::Author, false),
    ("Longest", StorySort::Words, true),
    ("Series order", StorySort::Series, false),
];
const SITES: [(&str, &str); 5] = [("All", ""), ("AO3", "ao3"), ("SoFurry", "sofurry"), ("FA", "furaffinity"), ("Inkbunny", "inkbunny")];
const FILTERS: [&str; 3] = ["All", "Favourites", "Unread"];
const FONTS: [(&str, &str); 5] = [("serif", "Palatino"), ("georgia", "Georgia"), ("charter", "Charter"), ("times", "Times"), ("sans", "Sans")];
const THEMES: [(&str, &str); 3] = [("midnight", "Midnight"), ("slate", "Slate"), ("ink", "Ink")];
const SCOPES: [&str; 3] = ["This story", "Author", "Everywhere"];

fn site_said(site: &str) -> &str {
    match site {
        "ao3" => "AO3",
        "sofurry" => "SoFurry",
        "furaffinity" => "FurAffinity",
        "inkbunny" => "Inkbunny",
        "file" => "File",
        other => other,
    }
}

enum Msg {
    Listed(StorySearch, Result<StoryList, String>),
    /// The authors, and every story.
    Authors(Result<(Vec<StoryAuthor>, Wrote), String>),
    Tags(String, Result<Vec<GameTag>, String>),
    Avatar(String, Option<egui::ColorImage>),
    Opened(Result<Box<(hyrust_api_types::StoryToRead, ReaderLook)>, String>),
    Chapter(u64, Result<ChapterText, String>),
    Similar(u64, Result<Vec<StoryCard>, String>),
    /// The story as it is after a change made here.
    Story(Result<Story, String>),
    /// A card's mark changed from the library.
    Marked(Result<Story, String>),
    Everywhere(Result<ReaderLook, String>),
    Imported(Result<VellumImport, String>),
    /// Something pressed was done (or not): said on the page.
    Said(Result<String, String>),
    Deleted(u64, Result<(), String>),
    /// Where you are kept (or not): nothing to show.
    Kept,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    Library,
    Authors,
    Tags,
    Settings,
}

// ------------------------------------------------------------- the text

/// A run of text in one style.
#[derive(Clone, Debug, Default, PartialEq)]
struct Run {
    text: String,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    small: bool,
    code: bool,
    colour: Option<Color32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockKind {
    Para,
    Heading(u8),
    Quote,
    Item,
    /// A scene break or a rule.
    Break,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Block {
    kind: BlockKind,
    centre: bool,
    right: bool,
    runs: Vec<Run>,
}

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" | "#39" => '\'',
        "nbsp" => '\u{a0}',
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => n.parse().ok()?,
            };
            char::from_u32(code)?
        }
    })
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find(';').filter(|e| *e <= 10).and_then(|e| entity(&after[..e]).map(|c| (c, e))) {
            Some((c, e)) => {
                out.push(c);
                rest = &after[e + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// An attribute's value in a tag as the server writes them (`name="..."`).
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let at = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let end = tag[at..].find('"')?;
    Some(&tag[at..at + end])
}

fn colour_of(style: &str) -> Option<Color32> {
    let value = style.split(';').find_map(|d| d.split_once(':').filter(|(p, _)| p.trim() == "color").map(|(_, v)| v.trim().to_ascii_lowercase()))?;
    if let Some(h) = value.strip_prefix('#') {
        let hex = |s: &str| u8::from_str_radix(s, 16).ok();
        return match h.len() {
            3 => {
                let d: Vec<u8> = h.chars().filter_map(|c| hex(&format!("{c}{c}"))).collect();
                (d.len() == 3).then(|| Color32::from_rgb(d[0], d[1], d[2]))
            }
            6 | 8 => Some(Color32::from_rgb(hex(&h[0..2])?, hex(&h[2..4])?, hex(&h[4..6])?)),
            _ => None,
        };
    }
    if let Some(inner) = value.strip_prefix("rgb(").or_else(|| value.strip_prefix("rgba(")) {
        let n: Vec<u8> = inner.trim_end_matches(')').split(',').take(3).filter_map(|v| v.trim().parse::<f32>().ok().map(|x| x.clamp(0.0, 255.0) as u8)).collect();
        return (n.len() == 3).then(|| Color32::from_rgb(n[0], n[1], n[2]));
    }
    Some(match value.as_str() {
        "red" => Color32::from_rgb(0xff, 0x6b, 0x6b),
        "blue" => Color32::from_rgb(0x7a, 0xa2, 0xff),
        "green" => Color32::from_rgb(0x6b, 0xd6, 0x8a),
        "yellow" | "gold" => Color32::from_rgb(0xf0, 0xd0, 0x60),
        "orange" => Color32::from_rgb(0xff, 0xa8, 0x5a),
        "purple" | "violet" => Color32::from_rgb(0xc3, 0x9b, 0xff),
        "pink" => Color32::from_rgb(0xff, 0x9f, 0xc8),
        "white" => Color32::WHITE,
        "gray" | "grey" | "silver" => Color32::from_gray(0xb0),
        _ => return None,
    })
}

/// The chapter's HTML (a reader's tags only) read into blocks of runs.
pub(crate) fn blocks_of(html: &str) -> Vec<Block> {
    #[derive(Clone, Default)]
    struct Style {
        run: Run,
        centre: bool,
        right: bool,
        kind: Option<BlockKind>,
    }
    let mut blocks: Vec<Block> = Vec::new();
    let mut stack: Vec<(String, Style)> = Vec::new();
    let mut current: Option<Block> = None;
    let style_now = |stack: &[(String, Style)]| stack.last().map(|(_, s)| s.clone()).unwrap_or_default();
    let flush = |current: &mut Option<Block>, blocks: &mut Vec<Block>| {
        if let Some(mut b) = current.take() {
            // white space at the ends of a block is not shown
            if let Some(first) = b.runs.first_mut() {
                first.text = first.text.trim_start().to_string();
            }
            if let Some(last) = b.runs.last_mut() {
                last.text = last.text.trim_end().to_string();
            }
            b.runs.retain(|r| !r.text.is_empty());
            if !b.runs.is_empty() || b.kind == BlockKind::Break {
                blocks.push(b);
            }
        }
    };
    let mut rest = html;
    while !rest.is_empty() {
        let (text, tag) = match rest.find('<') {
            Some(0) => {
                let end = rest.find('>').map_or(rest.len(), |e| e + 1);
                let tag = &rest[..end];
                rest = &rest[end..];
                ("", Some(tag))
            }
            Some(i) => {
                let t = &rest[..i];
                rest = &rest[i..];
                (t, None)
            }
            None => {
                let t = rest;
                rest = "";
                (t, None)
            }
        };
        if !text.is_empty() {
            let s = style_now(&stack);
            let text = unescape(text);
            // text outside any block: a paragraph of its own
            if current.is_none() {
                if text.trim().is_empty() {
                    continue;
                }
                current = Some(Block { kind: s.kind.unwrap_or(BlockKind::Para), centre: s.centre, right: s.right, runs: Vec::new() });
            }
            let squeezed: String = {
                let mut out = String::with_capacity(text.len());
                let mut space = false;
                for c in text.chars() {
                    if c.is_whitespace() && c != '\u{a0}' {
                        if !space {
                            out.push(' ');
                        }
                        space = true;
                    } else {
                        out.push(c);
                        space = false;
                    }
                }
                out
            };
            if let Some(b) = current.as_mut() {
                b.runs.push(Run { text: squeezed, ..s.run });
            }
            continue;
        }
        let Some(tag) = tag else { continue };
        let closing = tag.starts_with("</");
        let name: String = tag.trim_start_matches(['<', '/']).chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        let block_kind = match name.as_str() {
            "p" | "div" | "pre" => Some(BlockKind::Para),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Some(BlockKind::Heading(name[1..].parse().unwrap_or(3))),
            "blockquote" => Some(BlockKind::Quote),
            "li" => Some(BlockKind::Item),
            _ => None,
        };
        if closing {
            if let Some(i) = stack.iter().rposition(|(n, _)| *n == name) {
                stack.truncate(i);
            }
            if block_kind.is_some() {
                flush(&mut current, &mut blocks);
            }
            continue;
        }
        if name == "br" {
            if let Some(b) = current.as_mut() {
                b.runs.push(Run { text: "\n".into(), ..style_now(&stack).run });
            }
            continue;
        }
        if name == "hr" {
            flush(&mut current, &mut blocks);
            blocks.push(Block { kind: BlockKind::Break, centre: true, right: false, runs: Vec::new() });
            continue;
        }
        let mut s = style_now(&stack);
        let style = attr(tag, "style").unwrap_or("");
        if let Some(c) = colour_of(style) {
            s.run.colour = Some(c);
        }
        if style.contains("text-align:center") {
            s.centre = true;
        }
        if style.contains("text-align:right") {
            s.right = true;
        }
        if style.contains("font-weight:bold") || style.contains("font-weight:7") || style.contains("font-weight:8") || style.contains("font-weight:9") {
            s.run.bold = true;
        }
        if style.contains("font-style:italic") {
            s.run.italic = true;
        }
        match name.as_str() {
            "strong" => s.run.bold = true,
            "em" => s.run.italic = true,
            "u" => s.run.underline = true,
            "s" => s.run.strike = true,
            "small" | "sub" | "sup" => s.run.small = true,
            "code" => s.run.code = true,
            _ => {}
        }
        if attr(tag, "class").is_some_and(|c| c.split(' ').any(|c| c == "scene-break")) {
            flush(&mut current, &mut blocks);
            blocks.push(Block { kind: BlockKind::Break, centre: true, right: false, runs: Vec::new() });
            // what the break holds (its ornament) is drawn by the reader
            let end = format!("</{name}>");
            rest = rest.find(&end).map_or("", |e| &rest[e + end.len()..]);
            continue;
        }
        if let Some(kind) = block_kind {
            flush(&mut current, &mut blocks);
            let kind = if kind == BlockKind::Para { s.kind.unwrap_or(BlockKind::Para) } else { kind };
            s.kind = Some(kind);
            current = Some(Block { kind, centre: s.centre, right: s.right, runs: Vec::new() });
        }
        stack.push((name, s));
    }
    flush(&mut current, &mut blocks);
    blocks
}

// ------------------------------------------------------------ the look

/// A reader page: its ground, its text, its quieter text.
pub(crate) fn page_colours(theme: &str) -> (Color32, Color32, Color32) {
    match theme {
        "slate" => (Color32::from_rgb(0x17, 0x21, 0x2c), Color32::from_rgb(0xe6, 0xec, 0xf2), Color32::from_rgb(0x9d, 0xac, 0xbd)),
        "ink" => (Color32::from_rgb(0x08, 0x0a, 0x0e), Color32::from_rgb(0xdc, 0xe0, 0xe8), Color32::from_rgb(0x8a, 0x92, 0xa3)),
        _ => (Color32::from_rgb(0x10, 0x13, 0x19), Color32::from_rgb(0xe9, 0xed, 0xf7), Color32::from_rgb(0xa3, 0xb3, 0xd6)),
    }
}

/// Dialogue (between double quotes): old Vellum's warm `--speech`.
const SPEECH: Color32 = Color32::from_rgb(0xef, 0xd9, 0xa2);

/// The font files of each reader font, as found on Windows: regular,
/// bold, italic, bold italic. Charter is not on Windows: Georgia, as old
/// Vellum's own fallback.
fn font_files(font: &str) -> Option<[&'static str; 4]> {
    Some(match font {
        "serif" => ["pala.ttf", "palab.ttf", "palai.ttf", "palabi.ttf"],
        "georgia" | "charter" => ["georgia.ttf", "georgiab.ttf", "georgiai.ttf", "georgiaz.ttf"],
        "times" => ["times.ttf", "timesbd.ttf", "timesi.ttf", "timesbi.ttf"],
        _ => return None,
    })
}

/// The reader's fonts, added once on first need; a font missing from
/// this computer falls back to the app's own.
pub(crate) fn install_fonts(ctx: &Context) {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\seguisym.ttf") {
            ctx.add_font(egui::epaint::text::FontInsert::new(
                "vellum-symbol",
                egui::FontData::from_owned(bytes),
                vec![egui::epaint::text::InsertFontFamily { family: FontFamily::Name("vellum-symbol".into()), priority: egui::epaint::text::FontPriority::Highest }],
            ));
        }
        for (font, _) in FONTS {
            let Some(files) = font_files(font) else { continue };
            for (i, file) in files.iter().enumerate() {
                let family = format!("vellum-{font}-{i}");
                let Ok(bytes) = std::fs::read(std::path::Path::new(r"C:\Windows\Fonts").join(file)) else { continue };
                ctx.add_font(egui::epaint::text::FontInsert::new(
                    &family,
                    egui::FontData::from_owned(bytes),
                    vec![egui::epaint::text::InsertFontFamily { family: FontFamily::Name(family.clone().into()), priority: egui::epaint::text::FontPriority::Highest }],
                ));
            }
        }
    });
}

/// The ornament between scenes and at a story's end: Segoe UI Symbol has
/// it, the reading fonts and the app's own do not.
pub(crate) fn fleuron_font(size: f32) -> FontId {
    if std::path::Path::new(r"C:\Windows\Fonts\seguisym.ttf").is_file() {
        FontId::new(size, FontFamily::Name("vellum-symbol".into()))
    } else {
        FontId::new(size, FontFamily::Proportional)
    }
}

/// Whether a reader font's files were found (so its family exists).
fn has_font(font: &str) -> bool {
    font_files(font).is_some_and(|f| std::path::Path::new(r"C:\Windows\Fonts").join(f[0]).is_file())
}

fn font_of(look: &ReaderLook, size: f32, bold: bool, italic: bool) -> FontId {
    let font = look.font.as_deref().unwrap_or("serif");
    if has_font(font) {
        let i = usize::from(bold) + 2 * usize::from(italic);
        FontId::new(size, FontFamily::Name(format!("vellum-{font}-{i}").into()))
    } else {
        FontId::new(size, FontFamily::Proportional)
    }
}

/// A block laid out at `width` in the look.
fn galley_of(ctx: &Context, block: &Block, look: &ReaderLook, width: f32, colours: (Color32, Color32)) -> Arc<Galley> {
    let size = look.font_size.unwrap_or(18.0);
    let line = look.line_height.unwrap_or(1.6);
    let (text, quiet) = colours;
    let (size, bold_all) = match block.kind {
        BlockKind::Heading(1) => (size * 1.6, true),
        BlockKind::Heading(2) => (size * 1.35, true),
        BlockKind::Heading(_) => (size * 1.15, true),
        _ => (size, false),
    };
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    job.halign = if block.centre { Align::Center } else if block.right { Align::RIGHT } else { Align::LEFT };
    job.justify = look.justify.unwrap_or(false) && block.kind == BlockKind::Para && !block.centre && !block.right;
    let quote = block.kind == BlockKind::Quote;
    if block.kind == BlockKind::Item {
        job.append("\u{2022}  ", 0.0, TextFormat { font_id: font_of(look, size, false, false), color: quiet, line_height: Some(size * line), ..Default::default() });
    }
    let mut speaking = false;
    for run in &block.runs {
        let run_size = if run.small { size * 0.82 } else { size };
        let font = if run.code { FontId::new(run_size * 0.9, FontFamily::Monospace) } else { font_of(look, run_size, run.bold || bold_all, run.italic || quote) };
        let base = run.colour.unwrap_or(if quote { quiet } else { text });
        let format = |color: Color32| TextFormat {
            font_id: font.clone(),
            color,
            line_height: Some(size * line),
            underline: if run.underline { Stroke::new(1.0, color) } else { Stroke::NONE },
            strikethrough: if run.strike { Stroke::new(1.0, color) } else { Stroke::NONE },
            ..Default::default()
        };
        // dialogue lit, quote marks and all, unless the author coloured it
        let mut piece = String::new();
        for c in run.text.chars() {
            let opens = matches!(c, '\u{201c}') || (c == '"' && !speaking);
            let closes = matches!(c, '\u{201d}') || (c == '"' && speaking);
            if opens && !speaking {
                if !piece.is_empty() {
                    job.append(&std::mem::take(&mut piece), 0.0, format(base));
                }
                speaking = true;
                piece.push(c);
            } else if closes && speaking {
                piece.push(c);
                job.append(&std::mem::take(&mut piece), 0.0, format(run.colour.unwrap_or(SPEECH)));
                speaking = false;
            } else {
                piece.push(c);
            }
        }
        if !piece.is_empty() {
            job.append(&piece, 0.0, format(if speaking { run.colour.unwrap_or(SPEECH) } else { base }));
        }
    }
    ctx.fonts_mut(|f| f.layout_job(job))
}

/// Whether a chapter's text begins with its own title.
pub(crate) fn says_itself(blocks: &[Block], title: &str) -> bool {
    blocks.first().is_some_and(|b| matches!(b.kind, BlockKind::Heading(_)) && b.runs.iter().map(|r| r.text.as_str()).collect::<String>().trim().eq_ignore_ascii_case(title.trim()))
}

/// A chapter's blocks laid out (again only when the width or the look
/// changed), and for which width and look.
pub(crate) type Laid = Option<(f32, ReaderLook, Vec<Arc<Galley>>)>;

/// A chapter's blocks down the page, `column` wide from `left`; the one in
/// `scroll_to` is brought to the top. Gives the first one in sight.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_blocks(ui: &mut Ui, blocks: &[Block], laid: &mut Laid, look: &ReaderLook, (left, column): (f32, f32), (ink, quiet): (Color32, Color32), blurred: bool, scroll_to: &mut Option<u32>) -> Option<u32> {
    let ctx = ui.ctx().clone();
    let size = look.font_size.unwrap_or(18.0);
    if laid.as_ref().is_none_or(|(w, l, _)| (*w - column).abs() > 0.5 || l != look) {
        let galleys = blocks.iter().map(|b| galley_of(&ctx, b, look, column, (ink, quiet))).collect();
        *laid = Some((column, look.clone(), galleys));
    }
    let gap = size * 0.9;
    let seen = ui.clip_rect();
    let mut top_para = None;
    let Some((_, _, galleys)) = laid else { return None };
    for (i, (block, g)) in blocks.iter().zip(galleys.iter()).enumerate() {
        let h = if block.kind == BlockKind::Break { size * 2.4 } else { g.size().y };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h + gap), Sense::hover());
        if *scroll_to == Some(i as u32) {
            ui.scroll_to_rect(rect, Some(Align::TOP));
            *scroll_to = None;
        }
        if top_para.is_none() && rect.bottom() > seen.top() + 40.0 {
            top_para = Some(i as u32);
        }
        if !seen.intersects(rect) {
            continue;
        }
        if block.kind == BlockKind::Break {
            ui.painter().text(pos2(left + column / 2.0, rect.top() + h / 2.0), egui::Align2::CENTER_CENTER, "\u{2766}", fleuron_font(size * 1.1), quiet.gamma_multiply(0.8));
            continue;
        }
        let indent = if block.kind == BlockKind::Quote { size * 1.2 } else { 0.0 };
        kit::text::put(ui.painter(), pos2(left + indent, rect.top()), g.clone(), ink, blurred);
    }
    // a paragraph asked for past the end (the text changed): the last
    if scroll_to.is_some_and(|p| p as usize >= blocks.len()) {
        *scroll_to = None;
    }
    top_para
}

/// The looks laid together: standard, everywhere's, the author's, the story's.
pub(crate) fn resolved(everywhere: &ReaderLook, author: &ReaderLook, story: &ReaderLook) -> ReaderLook {
    ReaderLook::standard().under(everywhere).under(author).under(story)
}

// ------------------------------------------------------------ the authors' hero cards

/// The authors page shows hero cards (else the compact grid); kept in the
/// app's settings.
pub static AUTHORS_HERO: AtomicBool = AtomicBool::new(true);

/// An author's hero card: their picture filling a tall card (or their
/// initial on their own colour), their name, site and stories over a dark
/// fade along the bottom. It rises a little under the pointer.
fn hero_card(ui: &mut Ui, t: &Tokens, rect: Rect, a: &StoryAuthor, picture: Option<&TextureHandle>, blurred: bool) -> egui::Response {
    let ctx = ui.ctx().clone();
    let resp = ui.interact(rect, Id::unique(("vellum-author-hero", &a.name)), Sense::click());
    let lift = kit::paint::transition(&ctx, resp.id, if resp.hovered() { 1.0 } else { 0.0 }, 0.16, kit::paint::EASE);
    let card = rect.translate(vec2(0.0, -4.0 * lift));
    let round = 16.0;
    let painter = ui.painter();
    kit::paint::shadow(painter, card, round, kit::tokens::Shade { y: 6.0 + 8.0 * lift, blur: 18.0 + 14.0 * lift, color: Color32::from_black_alpha((70.0 + 60.0 * lift) as u8) });
    let own = if blurred { t.accent } else { tint(&a.name) };
    match picture {
        Some(tex) => {
            // cropped to fill the card from the middle
            let [w, h] = tex.resolution().map(|n| n.max(1) as f32);
            let (cw, ch) = (card.width(), card.height());
            let uv = if w / h > cw / ch {
                let k = (1.0 - (cw / ch) / (w / h)) / 2.0;
                Rect::from_min_max(pos2(k, 0.0), pos2(1.0 - k, 1.0))
            } else {
                let k = (1.0 - (w / h) / (cw / ch)) / 2.0;
                Rect::from_min_max(pos2(0.0, k), pos2(1.0, 1.0 - k))
            };
            egui::Image::from_texture(tex).uv(uv).corner_radius(round).paint_at(ui, card);
        }
        None => {
            painter.rect_filled(card, round, t.card.lerp_to_gamma(own, 0.28));
            let initial = a.name.trim().chars().next().filter(|_| !blurred).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
            painter.text(card.center() - vec2(0.0, card.height() * 0.12), egui::Align2::CENTER_CENTER, initial, FontId::proportional(card.width() * 0.38), own);
        }
    }
    // the fade the words sit on
    let fade_top = card.top() + card.height() * 0.45;
    let base = Color32::from_black_alpha(225);
    let mut mesh = egui::Mesh::default();
    let body = Rect::from_min_max(pos2(card.left(), fade_top), pos2(card.right(), card.bottom() - round));
    for (y, c) in [(body.top(), Color32::TRANSPARENT), (body.bottom(), base)] {
        mesh.colored_vertex(pos2(body.left(), y), c);
        mesh.colored_vertex(pos2(body.right(), y), c);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    painter.add(mesh);
    let foot = Rect::from_min_max(pos2(card.left(), card.bottom() - round), card.max);
    painter.rect_filled(foot, egui::CornerRadius { nw: 0, ne: 0, sw: round as u8, se: round as u8 }, base);
    // the site, a small pill at the top
    let site = kit::text::line(&ctx, site_said(&a.site), 10.5, SEMIBOLD, Color32::WHITE, 1.2);
    let pill = Rect::from_min_size(card.min + vec2(12.0, 12.0), site.size() + vec2(16.0, 6.0));
    painter.rect_filled(pill, pill.height() / 2.0, Color32::from_black_alpha(150));
    painter.galley(pill.min + vec2(8.0, 3.0), site, Color32::WHITE);
    // the name and their stories
    let inner = card.shrink2(vec2(16.0, 16.0));
    let count = kit::text::line(&ctx, &format!("{} {}", a.stories, if a.stories == 1 { "story" } else { "stories" }), 12.0, REGULAR, Color32::from_white_alpha(190), 1.3);
    let name = kit::text::clipped(&ctx, &a.name, 17.0, BOLD, Color32::WHITE, 1.25, inner.width(), 2);
    let cy = inner.bottom() - count.size().y;
    painter.galley(pos2(inner.left(), cy), count, Color32::WHITE);
    kit::text::put(painter, pos2(inner.left(), cy - 4.0 - name.size().y), name.clone(), Color32::WHITE, blurred);
    // under the pointer: the accent around it
    let edge = if resp.hovered() { Stroke::new(2.0, t.accent) } else { Stroke::new(1.0, Color32::from_white_alpha(18)) };
    painter.rect_stroke(card, round, edge, egui::StrokeKind::Inside);
    if resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(if blurred { "Their stories".to_string() } else { format!("{}'s stories", a.name) })
}

// ------------------------------------------------------------ the reader's foot

/// The bar along the reader's foot, and the picture rising above it.
pub(crate) const BAR_H: f32 = 70.0;
const PFP: f32 = 132.0;
/// Old Vellum's reader foot colours.
pub(crate) const INK_VOID: Color32 = Color32::from_rgb(0x10, 0x13, 0x19);
const LEATHER: Color32 = Color32::from_rgb(0x17, 0x1c, 0x24);
const LEATHER_2: Color32 = Color32::from_rgb(0x20, 0x27, 0x33);
const PARCHMENT: Color32 = Color32::from_rgb(0xee, 0xf1, 0xf5);
const FADED: Color32 = Color32::from_rgb(0xa6, 0xaf, 0xbd);
const FAINT: Color32 = Color32::from_rgb(0x89, 0x94, 0xa6);
const OXBLOOD: Color32 = Color32::from_rgb(0xf1, 0xb6, 0x9d);
const OXBLOOD_DIM: Color32 = Color32::from_rgb(0xbf, 0x87, 0x6f);
/// The six colours a tag takes, by its own text, so it keeps its colour everywhere.
const TINTS: [Color32; 6] = [
    Color32::from_rgb(0xf2, 0xa9, 0xbf),
    Color32::from_rgb(0xf3, 0xbd, 0x94),
    Color32::from_rgb(0xe6, 0xd8, 0x94),
    Color32::from_rgb(0x9f, 0xe0, 0xc4),
    Color32::from_rgb(0xa9, 0xd1, 0xf0),
    Color32::from_rgb(0xc3, 0xb3, 0xf0),
];

fn rule() -> Color32 {
    Color32::from_white_alpha(0x12)
}

fn rule_2() -> Color32 {
    Color32::from_white_alpha(0x25)
}

/// A tag's colour: old Vellum's hash of its text (UTF-16, times 31), of six.
fn tint(tag: &str) -> Color32 {
    let h = tag.encode_utf16().fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(c as u32));
    TINTS[(h % 6) as usize]
}

/// A score as old Vellum showed it: 39, 1.1k, 12k.
fn score_said(n: i64) -> String {
    if n >= 10_000 {
        format!("{}k", (n as f64 / 1000.0).round())
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}

/// A count kept short: 812, 3.1k, 12k, 1.2M.
fn short_count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..10_000 => format!("{:.1}k", n as f64 / 1000.0),
        10_000..1_000_000 => format!("{}k", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// A story's rating in a word or two, for its card's chip.
fn rating_short(rating: &str) -> &'static str {
    let r = rating.trim().to_ascii_lowercase();
    if r.is_empty() || r.contains("not rated") {
        ""
    } else if r.contains("explicit") || r.contains("adult") {
        "Explicit"
    } else if r.contains("mature") {
        "Mature"
    } else if r.contains("teen") {
        "Teen"
    } else {
        "General"
    }
}

/// Whether a story's rating is the one a stream mode line names:
/// `explicit`, `mature`, `teen`, `general` (or e621's letters), `*` any.
pub fn rated(rating: &str, word: &str) -> bool {
    let short = rating_short(rating).to_ascii_lowercase();
    let word = match word.trim() {
        "e" => "explicit",
        "q" | "questionable" => "mature",
        "s" | "safe" => "general",
        word => word,
    };
    !short.is_empty() && (word == "*" || short == word)
}

/// Whether stream mode blurs a story now.
fn veiled(id: u64) -> bool {
    Scope::Vellum.blurred(id as u32)
}

/// Whether stream mode leaves a story out now.
fn hidden(id: u64) -> bool {
    Scope::Vellum.hidden(id as u32)
}

/// A story's title as stream mode lets it be said, in quotes.
fn named(id: u64, title: &str) -> String {
    if Scope::Vellum.covered(id as u32) { "A blurred story".to_string() } else { format!("\u{201c}{title}\u{201d}") }
}

/// Every story, for who wrote which and which tags they carry.
type Wrote = Vec<StoryCard>;

/// An author's picture, and the same as stream mode shows it.
type Avatar = (TextureHandle, TextureHandle);

/// A rating's colour: warmer as it is for older readers.
fn rating_colour(rating: &str) -> Color32 {
    match rating_short(rating) {
        "Explicit" => Color32::from_rgb(0xf2, 0x7a, 0x8a),
        "Mature" => Color32::from_rgb(0xf3, 0xa6, 0x6b),
        "Teen" => Color32::from_rgb(0xe6, 0xd0, 0x6e),
        _ => Color32::from_rgb(0x7f, 0xd8, 0xa8),
    }
}

/// The author's @handle from their page's address, else the site's name.
fn handle_of(story: &Story) -> String {
    for mark in ["/u/", "/user/", "/users/"] {
        if let Some(at) = story.author_url.find(mark) {
            let name = story.author_url[at + mark.len()..].split(['/', '?', '#']).next().unwrap_or("");
            if !name.is_empty() {
                return format!("@{}", percent_decoded(name));
            }
        }
    }
    site_said(&story.site).to_string()
}

fn percent_decoded(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (b[i], hex) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// How wide a chapter's name is in the prev/next boxes.
fn name_w(ctx: &Context, name: &str) -> f32 {
    kit::text::line(ctx, name, 12.5, REGULAR, PARCHMENT, 1.3).size().x
}

/// A small spaced capital label, with an icon before it.
fn label(ui: &mut Ui, icon: Option<&kit::icon::Icon>, text: &str, colour: Color32) {
    let g = kit::text::spaced(ui.ctx(), &text.to_uppercase(), 10.0, SEMIBOLD, colour, 1.3, 2.2);
    let lead = if icon.is_some() { 21.0 } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(lead + g.size().x, g.size().y), Sense::hover());
    if let Some(icon) = icon {
        kit::icon::paint(ui.painter(), &kit::icon::Icon { size: 14.0, ..*icon }, pos2(rect.left() + 7.0, rect.center().y), colour);
    }
    ui.painter().galley(pos2(rect.left() + lead, rect.top()), g, colour);
}

enum TagPress {
    None,
    Search,
    Remove,
}

/// A tag in its colour, as old Vellum's: pressed, the library searched
/// for it; its × (shown on hover) takes it off this story.
fn tinted_tag(ui: &mut Ui, tag: &str) -> TagPress {
    let c = tint(tag);
    let g = kit::text::mono(ui.ctx(), tag, 11.5, REGULAR, c, 1.3, 0.0);
    let size = vec2(g.size().x + 16.0 + 10.0, g.size().y + 6.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let cross = Rect::from_min_max(pos2(rect.right() - 14.0, rect.top()), rect.max);
    let hot = resp.hovered();
    let over_cross = hot && ui.rect_contains_pointer(cross);
    let p = ui.painter();
    p.rect_filled(rect, 5.0, if hot { Color32::from_white_alpha(0x12) } else { c.gamma_multiply(0.08) });
    p.rect_stroke(rect, 5.0, Stroke::new(1.0, if hot { c } else { c.gamma_multiply(0.25) }), egui::StrokeKind::Inside);
    p.galley(pos2(rect.left() + 8.0, rect.top() + 3.0), g, c);
    if hot {
        p.text(cross.center() - vec2(1.0, 0.0), egui::Align2::CENTER_CENTER, "\u{d7}", FontId::proportional(13.0), if over_cross { PARCHMENT } else { c.gamma_multiply(0.7) });
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let resp = resp.on_hover_text(if over_cross { "Take this tag off this story" } else { "Stories with this tag" });
    match (resp.clicked(), over_cross) {
        (true, true) => TagPress::Remove,
        (true, false) => TagPress::Search,
        _ => TagPress::None,
    }
}

/// A story like this one: its title (two lines at most), who wrote it, the
/// tags it shares and its score.
fn similar_card(ui: &mut Ui, t: &Tokens, s: &StoryCard, shared: usize) -> egui::Response {
    let ctx = ui.ctx().clone();
    let (rect, resp) = ui.allocate_exact_size(vec2(240.0, 134.0), Sense::click());
    let p = ui.painter();
    let hot = resp.hovered();
    p.rect_filled(rect, 10.0, LEATHER);
    p.rect_stroke(rect, 10.0, Stroke::new(1.0, if hot { t.accent.gamma_multiply(0.7) } else { rule() }), egui::StrokeKind::Inside);
    let inner = rect.shrink(18.0);
    let title = kit::text::clipped(&ctx, if s.title.is_empty() { "Untitled" } else { &s.title }, 14.0, REGULAR, PARCHMENT, 1.5, inner.width(), 2);
    let blurred = veiled(s.id);
    kit::text::put(p, inner.min, title.clone(), PARCHMENT, blurred);
    let by = kit::text::clipped(&ctx, &format!("by {}", if s.author.is_empty() { "Unknown" } else { &s.author }), 11.0, REGULAR, FADED, 1.3, inner.width(), 1);
    kit::text::put(p, pos2(inner.left(), inner.top() + title.size().y + 9.0), by, FADED, blurred);
    let said = kit::text::line(&ctx, &format!("{shared} shared tag{}", if shared == 1 { "" } else { "s" }), 10.0, REGULAR, t.accent, 1.2);
    p.galley(pos2(inner.left(), inner.bottom() - said.size().y), said.clone(), t.accent);
    let score = kit::text::line(&ctx, &score_said(s.score), 10.0, REGULAR, OXBLOOD, 1.2);
    let sx = inner.right() - score.size().x;
    p.galley(pos2(sx, inner.bottom() - score.size().y), score.clone(), OXBLOOD);
    p.text(pos2(sx - 3.0, inner.bottom() - score.size().y / 2.0), egui::Align2::RIGHT_CENTER, "\u{2766}", fleuron_font(10.0), OXBLOOD);
    if hot {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}


// ------------------------------------------------------------ the reader

struct Reader {
    story: Story,
    everywhere: ReaderLook,
    author_look: ReaderLook,
    /// The chapter shown, by its place.
    at: usize,
    text: Option<Result<ChapterText, String>>,
    blocks: Vec<Block>,
    /// The blocks laid out, and for which width and look.
    laid: Laid,
    /// A paragraph to bring to the top once laid out.
    scroll_to: Option<u32>,
    /// The paragraph at the top, and when it last changed unsaved.
    reading: u32,
    moved_at: Option<Instant>,
    drawer: bool,
    scope: usize,
    look_changed_at: Option<Instant>,
    similar: Option<Vec<StoryCard>>,
    adding_tag: String,
    error: Option<String>,
    /// The chapter's scroll is new (a chapter opened): to the top.
    fresh: bool,
    /// The bar's title was pressed: bring the foot into view.
    to_foot: bool,
    /// The chapter list under the collection box is open.
    chapters_open: bool,
    /// A tag pressed in the foot: the library, searched for it.
    filter_tag: Option<String>,
}

impl Reader {
    fn look(&self) -> ReaderLook {
        resolved(&self.everywhere, &self.author_look, &self.story.look)
    }

    fn chapter_id(&self) -> Option<u64> {
        self.story.chapters.get(self.at).map(|c| c.id)
    }

    /// The look of the scope being changed in the drawer.
    fn scope_look(&mut self) -> &mut ReaderLook {
        match self.scope {
            0 => &mut self.story.look,
            1 => &mut self.author_look,
            _ => &mut self.everywhere,
        }
    }
}

pub struct VellumPage {
    client: Client,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    suggest: Suggest,
    suggest_add: Suggest,
    shown: Shown,
    text: String,
    terms: String,
    site: usize,
    filter: usize,
    sort: usize,
    /// Only this author's stories (from the authors page).
    author: String,
    asked: Option<StorySearch>,
    typed_at: Option<Instant>,
    list: Option<StoryList>,
    error: Option<String>,
    authors: Option<Vec<StoryAuthor>>,
    avatars: HashMap<String, Option<Avatar>>,
    /// The ids of each author's stories.
    written: HashMap<String, Vec<u64>>,
    /// Each story's tags, as its card has them.
    carried: Vec<(u64, Vec<String>)>,
    /// Stream mode's settings, its tag suggestions, how strongly it blurred
    /// when last looked, and whether it was on.
    stream_card: crate::screen::StreamCard,
    stream_suggest: Suggest,
    veil_seen: u64,
    stream_was: bool,
    avatars_asked: HashSet<String>,
    tags_like: String,
    tags: Option<(String, Vec<GameTag>)>,
    tags_typed_at: Option<Instant>,
    reader: Option<Reader>,
    everywhere: Option<ReaderLook>,
    import_db: String,
    import_avatars: String,
    importing: bool,
    imported: Option<Result<VellumImport, String>>,
    said: Option<(String, bool)>,
    /// A tag being renamed: (from, to).
    renaming: Option<(String, String)>,
    /// A story waiting on "delete" being said yes to.
    deleting: Option<StoryCard>,
    /// A story card being dragged (onto another: its chapters join that one).
    dragging: Option<StoryCard>,
    /// A story dropped on another, waiting on "combine" being said yes to:
    /// (the one dragged, the one it joins).
    merging: Option<(StoryCard, StoryCard)>,
    busy: bool,
}

fn card_menu_id() -> Id {
    Id::unique("vellum-card-menu")
}

fn tag_menu_id() -> Id {
    Id::unique("vellum-tag-menu")
}

impl VellumPage {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut page = Self {
            suggest: Suggest::stories(client.clone()),
            suggest_add: Suggest::stories(client.clone()),
            written: HashMap::new(),
            carried: Vec::new(),
            stream_card: crate::screen::StreamCard::new(Scope::Vellum),
            stream_suggest: Suggest::stories(client.clone()),
            veil_seen: Scope::Vellum.epochs().1,
            stream_was: false,
            client,
            tx,
            rx,
            shown: Shown::Library,
            text: String::new(),
            terms: String::new(),
            site: 0,
            filter: 0,
            sort: 0,
            author: String::new(),
            asked: None,
            typed_at: None,
            list: None,
            error: None,
            authors: None,
            avatars: HashMap::new(),
            avatars_asked: HashSet::new(),
            tags_like: String::new(),
            tags: None,
            tags_typed_at: None,
            reader: None,
            everywhere: None,
            import_db: String::new(),
            import_avatars: String::new(),
            importing: false,
            imported: None,
            said: None,
            renaming: None,
            deleting: None,
            dragging: None,
            merging: None,
            busy: false,
        };
        page.search(ctx);
        page.read_authors(ctx);
        page
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&client));
            ctx.request_repaint();
        });
    }

    fn wanted(&self) -> StorySearch {
        let (_, sort, descending) = SORTS[self.sort];
        StorySearch {
            text: self.text.trim().to_string(),
            terms: self.terms.split_whitespace().map(|t| t.replace('_', " ")).collect(),
            site: SITES[self.site].1.to_string(),
            author: self.author.clone(),
            favourites: self.filter == 1,
            unread: self.filter == 2,
            sort,
            descending,
            limit: Some(2000),
            ..Default::default()
        }
    }

    fn search(&mut self, ctx: &Context) {
        let wanted = self.wanted();
        self.asked = Some(wanted.clone());
        self.run(ctx, move |c| {
            let got = c.stories(&wanted).map_err(|e| e.to_string());
            Msg::Listed(wanted, got)
        });
    }

    fn read_authors(&self, ctx: &Context) {
        self.run(ctx, |c| {
            let authors = c.story_authors().map_err(|e| e.to_string());
            Msg::Authors(authors.and_then(|a| Ok((a, crate::stream::all_stories(c, &[])?))))
        });
    }

    fn read_tags(&mut self, ctx: &Context) {
        let like = self.tags_like.trim().to_string();
        self.run(ctx, move |c| Msg::Tags(like.clone(), c.story_tags(&like, 2000).map_err(|e| e.to_string())));
    }

    /// The stories changed on the server (here or elsewhere): read again.
    pub fn changed(&mut self, ctx: &Context) {
        Scope::Vellum.look_again();
        self.search(ctx);
        self.read_authors(ctx);
        if self.shown == Shown::Tags {
            self.read_tags(ctx);
        }
    }

    pub fn library(&mut self) {
        (self.shown, self.reader) = (Shown::Library, None);
    }

    pub fn authors(&mut self, ctx: &Context) {
        (self.shown, self.reader) = (Shown::Authors, None);
        self.read_authors(ctx);
    }

    pub fn tags(&mut self, ctx: &Context) {
        (self.shown, self.reader) = (Shown::Tags, None);
        self.read_tags(ctx);
    }

    pub fn settings(&mut self, ctx: &Context) {
        (self.shown, self.reader) = (Shown::Settings, None);
        self.run(ctx, |c| Msg::Everywhere(c.reader_look().map_err(|e| e.to_string())));
    }

    pub fn on(&self) -> usize {
        match self.shown {
            Shown::Library => 0,
            Shown::Authors => 1,
            Shown::Tags => 2,
            Shown::Settings => 3,
        }
    }

    pub fn reading(&self) -> Option<String> {
        self.reader.as_ref().map(|r| if Scope::Vellum.covered(r.story.id as u32) { "story".to_string() } else { r.story.title.clone() })
    }

    /// How many of the stories listed stream mode hides.
    fn hidden_here(&self) -> usize {
        self.list.as_ref().map_or(0, |l| l.stories.iter().filter(|s| hidden(s.id)).count())
    }

    /// Whether stream mode blurs an author: it blurs any of their stories.
    fn author_veiled(&self, name: &str) -> bool {
        if !Scope::Vellum.mode().enabled {
            return false;
        }
        self.written.get(name).is_none_or(|ids| ids.iter().any(|id| veiled(*id)))
    }

    pub fn count(&self) -> Option<usize> {
        self.list.as_ref().map(|l| l.total - self.hidden_here())
    }

    pub fn loading(&self) -> bool {
        self.busy || self.list.is_none()
    }

    pub fn status(&self) -> String {
        match (&self.said, &self.reader) {
            (Some((s, _)), _) => s.clone(),
            (None, Some(r)) => {
                let words: u64 = r.story.chapters.iter().map(|c| c.words).sum();
                format!("chapter {} of {} \u{b7} {} words", r.at + 1, r.story.chapters.len().max(1), commas(words))
            }
            (None, None) => match &self.list {
                Some(l) => format!("{} stories", commas((l.total - self.hidden_here()) as u64)),
                None => "reading stories\u{2026}".into(),
            },
        }
    }

    /// A story opened from elsewhere (the booru): its reader.
    pub fn open_story(&mut self, ctx: &Context, id: u64) {
        self.open(ctx, id);
    }

    fn open(&mut self, ctx: &Context, id: u64) {
        self.busy = true;
        self.run(ctx, move |c| {
            let got = c.story(id).and_then(|s| Ok(Box::new((s, c.reader_look()?))));
            Msg::Opened(got.map_err(|e| e.to_string()))
        });
    }

    fn read_chapter(&self, ctx: &Context, story: u64, chapter: u64) {
        self.run(ctx, move |c| Msg::Chapter(chapter, c.chapter_text(story, chapter).map_err(|e| e.to_string())));
    }

    fn edit(&self, ctx: &Context, id: u64, body: StoryBody) {
        self.run(ctx, move |c| Msg::Story(c.edit_story(id, &body, Some(crate::shell::client_id())).map_err(|e| e.to_string())));
    }

    fn mark(&self, ctx: &Context, id: u64, body: StoryBody) {
        self.run(ctx, move |c| Msg::Marked(c.edit_story(id, &body, Some(crate::shell::client_id())).map_err(|e| e.to_string())));
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Listed(asked, got) if Some(&asked) == self.asked.as_ref() => match got {
                    Ok(list) => (self.list, self.error) = (Some(list), None),
                    Err(e) => self.error = Some(e),
                },
                Msg::Listed(..) => {}
                Msg::Authors(Ok((a, stories))) => {
                    self.authors = Some(a);
                    self.written.clear();
                    self.carried = stories.iter().map(|s| (s.id, s.tags.clone())).collect();
                    for s in stories {
                        self.written.entry(s.author).or_default().push(s.id);
                    }
                }
                Msg::Authors(Err(e)) => self.error = Some(e),
                Msg::Tags(like, got) => {
                    if like == self.tags_like.trim() {
                        match got {
                            Ok(t) => self.tags = Some((like, t)),
                            Err(e) => self.error = Some(e),
                        }
                    }
                }
                Msg::Avatar(name, image) => {
                    let tex = image.map(|i| {
                        let veil = ctx.load_texture(format!("vellum-avatar-veil-{name}"), Scope::Vellum.veil(&i), egui::TextureOptions::LINEAR);
                        (ctx.load_texture(format!("vellum-avatar-{name}"), i, egui::TextureOptions::LINEAR), veil)
                    });
                    self.avatars.insert(name, tex);
                }
                Msg::Opened(got) => {
                    self.busy = false;
                    match got {
                        Ok(got) => {
                            let (read, everywhere) = *got;
                            let story = read.story;
                            // where you stopped, or the start
                            let (at, para) = match &story.progress {
                                Some(p) => (story.chapters.iter().position(|c| c.id == p.chapter).unwrap_or(0), Some(p.para)),
                                None => (0, None),
                            };
                            let r = Reader {
                                author_look: read.author_look,
                                everywhere,
                                at,
                                text: None,
                                blocks: Vec::new(),
                                laid: None,
                                scroll_to: para,
                                reading: para.unwrap_or(0),
                                moved_at: None,
                                drawer: false,
                                scope: 0,
                                look_changed_at: None,
                                similar: None,
                                adding_tag: String::new(),
                                error: None,
                                fresh: true,
                                to_foot: false,
                                chapters_open: false,
                                filter_tag: None,
                                story,
                            };
                            // the authors, for the picture on the bar
                            if self.authors.is_none() {
                                self.read_authors(ctx);
                            }
                            if let Some(c) = r.chapter_id() {
                                self.read_chapter(ctx, r.story.id, c);
                            }
                            let id = r.story.id;
                            self.run(ctx, move |c| Msg::Similar(id, c.similar_stories(id, 8).map_err(|e| e.to_string())));
                            self.reader = Some(r);
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Chapter(chapter, got) => {
                    if let Some(r) = &mut self.reader
                        && r.chapter_id() == Some(chapter)
                    {
                        r.blocks = got.as_ref().map(|t| blocks_of(&t.html)).unwrap_or_default();
                        r.laid = None;
                        r.text = Some(got);
                    }
                }
                Msg::Similar(id, got) => {
                    if let Some(r) = &mut self.reader
                        && r.story.id == id
                    {
                        r.similar = Some(got.unwrap_or_default());
                    }
                }
                Msg::Story(got) => match got {
                    Ok(story) => {
                        if let Some(r) = &mut self.reader
                            && r.story.id == story.id
                        {
                            let at = r.chapter_id();
                            // a chapter taken out: stay on the one shown
                            r.at = at.and_then(|c| story.chapters.iter().position(|x| x.id == c)).unwrap_or(r.at.min(story.chapters.len().saturating_sub(1)));
                            let look = r.story.look.clone();
                            r.story = story;
                            // the look being set here is ahead of the server's
                            if r.look_changed_at.is_some() {
                                r.story.look = look;
                            }
                        }
                        self.search(ctx);
                    }
                    Err(e) => match &mut self.reader {
                        Some(r) => r.error = Some(e),
                        None => self.error = Some(e),
                    },
                },
                Msg::Marked(got) => match got {
                    Ok(story) => {
                        if let Some(list) = &mut self.list
                            && let Some(card) = list.stories.iter_mut().find(|c| c.id == story.id)
                        {
                            (card.favourite, card.read) = (story.favourite, story.read);
                        }
                        if self.filter != 0 {
                            self.search(ctx);
                        }
                    }
                    Err(e) => self.error = Some(e),
                },
                Msg::Everywhere(got) => match got {
                    Ok(l) => self.everywhere = Some(l),
                    Err(e) => self.error = Some(e),
                },
                Msg::Imported(got) => {
                    self.importing = false;
                    if got.is_ok() {
                        self.changed(ctx);
                    }
                    self.imported = Some(got);
                }
                Msg::Said(got) => {
                    self.said = Some(match got {
                        Ok(s) => (s, false),
                        Err(e) => (e, true),
                    });
                    self.changed(ctx);
                }
                Msg::Kept => {}
                Msg::Deleted(id, got) => match got {
                    Ok(()) => {
                        if self.reader.as_ref().is_some_and(|r| r.story.id == id) {
                            self.reader = None;
                        }
                        self.changed(ctx);
                    }
                    Err(e) => self.error = Some(e),
                },
            }
        }
    }

    /// An author's picture, asked for once when they have one; blurred for
    /// a story stream mode blurs (`blur`), or an author it does.
    fn avatar(&mut self, ctx: &Context, name: &str, blur: bool) -> Option<TextureHandle> {
        if let Some(t) = self.avatars.get(name) {
            let (tex, veil) = t.as_ref()?;
            return Some(if blur || self.author_veiled(name) { veil.clone() } else { tex.clone() });
        }
        let has = self.authors.as_ref().is_some_and(|a| a.iter().any(|a| a.name == name && a.avatar));
        if has && self.avatars_asked.insert(name.to_string()) {
            let name = name.to_string();
            self.run(ctx, move |c| {
                let image = c.author_avatar(&name).ok().and_then(|b| crate::search::decode(&b));
                Msg::Avatar(name, image)
            });
        }
        None
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let t = kit::tokens(&ctx);
        // stream mode: blurred copies are made again at a new strength, and
        // words said before it came on may name a story
        let veil = Scope::Vellum.epochs().1;
        if veil != self.veil_seen {
            self.veil_seen = veil;
            self.avatars.clear();
            self.avatars_asked.clear();
        }
        let on = Scope::Vellum.mode().on();
        if on && !self.stream_was {
            (self.said, self.error) = (None, None);
        }
        self.stream_was = on;
        // a story that is hidden now is left, once that is known
        if self.reader.as_ref().is_some_and(|r| hidden(r.story.id)) {
            if !Scope::Vellum.hide_ready() {
                kit::empty(ui, "Loading\u{2026}");
                return;
            }
            self.reader = None;
        }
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
        if let Some(at) = self.tags_typed_at {
            if at.elapsed() > Duration::from_millis(250) {
                self.tags_typed_at = None;
                self.read_tags(&ctx);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if self.reader.is_some() {
            ui.scope_builder(UiBuilder::new().max_rect(space), |ui| self.reader_page(ui, &t));
            self.dialogs(&ctx, &t);
            return;
        }
        let inner = Rect::from_min_max(space.min + vec2(24.0, 6.0), space.max - vec2(24.0, 8.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| match self.shown {
            Shown::Library => self.library_page(ui, &t),
            Shown::Authors => self.authors_page(ui, &t),
            Shown::Tags => self.tags_page(ui, &t),
            Shown::Settings => self.settings_page(ui, &t),
        });
        self.dialogs(&ctx, &t);
    }

    // ------------------------------------------------------------ library

    fn header(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            let r = Field::new(&mut self.text).hint("Search title, author or summary").width(240.0).show(ui);
            if r.changed() {
                self.typed_at = Some(Instant::now());
            }
            let r = Field::new(&mut self.terms).hint("Filter tags (e.g. fluff -category:later)").width(280.0).id(Id::unique("vellum-terms")).show(ui);
            let took = self.suggest.under(&ctx, &r, &mut self.terms, Sep::Space, true);
            if r.changed() || took {
                self.typed_at = Some(Instant::now());
            }
            let names: Vec<&str> = SITES.iter().map(|s| s.0).collect();
            if kit::segmented(ui, "vellum-site", &mut self.site, &names) {
                self.search(&ctx);
            }
            if kit::segmented(ui, "vellum-filter", &mut self.filter, &FILTERS) {
                self.search(&ctx);
            }
            let names: Vec<&str> = SORTS.iter().map(|s| s.0).collect();
            if kit::select(ui, "vellum-sort", &mut self.sort, &names, 170.0) {
                self.search(&ctx);
            }
        });
        if !self.author.is_empty() {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let label = format!("by {}  \u{d7}", if self.author_veiled(&self.author) { "a blurred author" } else { &self.author });
                if kit::chip(ui, &label, kit::Chip::Active, true).on_hover_text("Show every author's stories").clicked() {
                    self.author.clear();
                    self.search(&ctx);
                }
            });
        }
        if let Some(e) = &self.error {
            wrapped(ui, e, 12.5, t.danger);
        }
    }

    fn library_page(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.add_space(10.0);
        self.header(ui, t);
        ui.add_space(10.0);
        let Some(mut list) = self.list.clone().filter(|_| Scope::Vellum.hide_ready()) else {
            kit::empty(ui, "Loading stories\u{2026}");
            return;
        };
        let had = list.stories.len();
        list.stories.retain(|s| !hidden(s.id));
        if had > 0 && list.stories.is_empty() {
            kit::empty(ui, "Stream mode hides every story here");
            return;
        }
        if list.stories.is_empty() {
            let searching = !self.text.trim().is_empty() || !self.terms.trim().is_empty() || self.filter != 0 || self.site != 0 || !self.author.is_empty();
            if searching {
                kit::empty(ui, "No matching stories");
            } else {
                kit::card(ui, 16.0, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    kit::say(ui, "No stories yet", 14.0, BOLD, t.text);
                    note(ui, "Save a story from AO3, SoFurry, FurAffinity or Inkbunny with the Hyrust companion extension's button on its page, or bring your old Vellum's stories in from Settings.", t);
                });
            }
            return;
        }
        let ctx = ui.ctx().clone();
        let mut chosen = None;
        let mut marks: Vec<(u64, StoryBody)> = Vec::new();
        let pointer = ctx.pointer_interact_pos();
        let released = ctx.input(|i| i.pointer.any_released());
        let mut dropped_on: Option<StoryCard> = None;
        kit::scroll::page(ui, "vellum-grid", |ui| {
            let full_w = ui.available_width();
            let columns = ((full_w + GAP) / (CARD_MIN_W + GAP)).floor().max(1.0) as usize;
            let card_w = (full_w - GAP * (columns as f32 - 1.0)) / columns as f32;
            let rows = list.stories.len().div_ceil(columns);
            let (area, _) = ui.allocate_exact_size(vec2(full_w, rows as f32 * (CARD_H + GAP)), Sense::hover());
            let seen = ui.clip_rect();
            for (i, s) in list.stories.iter().enumerate() {
                let (row, col) = (i / columns, i % columns);
                let rect = Rect::from_min_size(pos2(area.left() + col as f32 * (card_w + GAP), area.top() + row as f32 * (CARD_H + GAP)), vec2(card_w, CARD_H));
                if !seen.intersects(rect.expand(CARD_H)) {
                    continue;
                }
                let (resp, heart) = self.card(ui, &ctx, t, s, rect);
                if resp.drag_started() {
                    self.dragging = Some(s.clone());
                }
                // a card dragged over another: this one would take its chapters
                if let Some(d) = &self.dragging
                    && d.id != s.id
                    && pointer.is_some_and(|p| rect.contains(p))
                {
                    let p = ui.painter();
                    p.rect_filled(rect, 14.0, t.accent.gamma_multiply(0.14));
                    p.rect_stroke(rect, 14.0, Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
                    let g = kit::text::line(&ctx, "Drop to add as chapters", 13.0, SEMIBOLD, Color32::WHITE, 1.2);
                    let pill = Rect::from_center_size(rect.center(), g.size() + vec2(24.0, 12.0));
                    p.rect_filled(pill, pill.height() / 2.0, t.accent);
                    p.galley(pill.min + vec2(12.0, 6.0), g, Color32::WHITE);
                    if released {
                        dropped_on = Some(s.clone());
                    }
                }
                if resp.secondary_clicked()
                    && let Some(at) = resp.interact_pointer_pos()
                {
                    kit::open_about(&ctx, card_menu_id(), at, s.clone());
                }
                if heart {
                    marks.push((s.id, StoryBody { favourite: Some(!s.favourite), ..Default::default() }));
                } else if resp.clicked() {
                    chosen = Some(s.id);
                }
            }
            ui.add_space(30.0);
        });
        // the card being dragged, under the pointer
        if let (Some(d), Some(at)) = (&self.dragging, pointer) {
            let g = kit::text::clipped(&ctx, if d.title.is_empty() { "Untitled" } else { &d.title }, 13.0, SEMIBOLD, t.text, 1.3, 260.0, 1);
            let rect = Rect::from_min_size(at + vec2(14.0, 10.0), g.size() + vec2(28.0, 18.0));
            let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("vellum-drag")));
            kit::paint::shadow(&p, rect, 12.0, t.shadow[0]);
            p.rect(rect, 12.0, t.card, Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
            kit::text::put(&p, rect.min + vec2(14.0, 9.0), g, t.text, veiled(d.id));
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if released {
            // a release anywhere ends the drag; on another card, it asks
            let from = self.dragging.take();
            if let (Some(from), Some(into)) = (from, dropped_on) {
                self.merging = Some((from, into));
            }
        }
        for (id, body) in marks {
            if let (Some(list), Some(f)) = (&mut self.list, body.favourite)
                && let Some(card) = list.stories.iter_mut().find(|c| c.id == id)
            {
                card.favourite = f;
            }
            self.mark(&ctx, id, body);
        }
        if let Some(id) = chosen {
            self.open(&ctx, id);
        }
    }

    /// A story's card: title, author, summary, a few tags, its numbers,
    /// and a heart. Gives the card's response and whether the heart was
    /// pressed.
    fn card(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, s: &StoryCard, rect: Rect) -> (egui::Response, bool) {
        let resp = ui.interact(rect, Id::unique(("vellum-card", s.id)), Sense::click_and_drag());
        let warm = ctx.animate_bool_with_time(resp.id.with("warm"), resp.hovered(), 0.14);
        let painter = ui.painter_at(rect.expand(16.0));
        let round = 14.0;
        let blurred = veiled(s.id);
        kit::paint::shadow(&painter, rect, round, t.shadow[usize::from(warm > 0.5)]);
        painter.rect_filled(rect, round, kit::paint::lerp(t.card, t.card_hover, warm));
        if resp.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        // the band across the top, in the colour of its first tag
        let own = s.tags.first().filter(|_| !blurred).map_or(t.accent, |g| tint(g));
        let band = Rect::from_min_size(rect.min, vec2(rect.width(), CARD_BAND));
        let r8 = round as u8;
        painter.rect_filled(band, egui::CornerRadius { nw: r8, ne: r8, sw: 0, se: 0 }, t.card.lerp_to_gamma(own, 0.42 + 0.10 * warm));
        // a fade from the band into the card
        let fade = Rect::from_min_max(pos2(band.left(), band.bottom() - 22.0), band.max);
        let mut mesh = egui::Mesh::default();
        let to = kit::paint::lerp(t.card, t.card_hover, warm);
        for (y, c) in [(fade.top(), Color32::TRANSPARENT), (fade.bottom(), to)] {
            mesh.colored_vertex(pos2(fade.left(), y), c);
            mesh.colored_vertex(pos2(fade.right(), y), c);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 2, 3);
        painter.add(mesh);
        let inner = rect.shrink2(vec2(16.0, 14.0));
        // the site, top left
        let site = kit::text::line(ctx, site_said(&s.site), 10.5, BOLD, Color32::WHITE, 1.2);
        let site_pill = Rect::from_min_size(inner.min, site.size() + vec2(16.0, 7.0));
        painter.rect_filled(site_pill, site_pill.height() / 2.0, Color32::from_black_alpha(120));
        painter.galley(site_pill.min + vec2(8.0, 3.5), site, Color32::WHITE);
        // how many chapters, next to it
        let chapters = format!("{} chapter{}", s.chapters.max(1), if s.chapters.max(1) == 1 { "" } else { "s" });
        let cg = kit::text::line(ctx, &chapters, 11.0, BOLD, t.text, 1.2);
        let ch_pill = Rect::from_min_size(pos2(site_pill.right() + 6.0, inner.top()), vec2(cg.size().x + 16.0 + 18.0, site_pill.height()));
        painter.rect_filled(ch_pill, ch_pill.height() / 2.0, t.card.gamma_multiply(0.85));
        painter.rect_stroke(ch_pill, ch_pill.height() / 2.0, Stroke::new(1.0, own.gamma_multiply(0.55)), egui::StrokeKind::Inside);
        kit::icon::paint(&painter, &kit::icon::Icon { size: 12.0, ..kit::icon::LAYERS }, pos2(ch_pill.left() + 14.0, ch_pill.center().y), own);
        painter.galley(pos2(ch_pill.left() + 24.0, ch_pill.center().y - cg.size().y / 2.0), cg, t.text);
        // the heart, top right
        let heart_rect = Rect::from_center_size(pos2(inner.right() - 10.0, site_pill.center().y), vec2(28.0, 28.0));
        let heart = ui.interact(heart_rect, resp.id.with("heart"), Sense::click());
        if s.favourite || warm > 0.01 || heart.hovered() {
            painter.circle_filled(heart_rect.center(), 14.0, Color32::from_black_alpha(if heart.hovered() { 150 } else { 100 }));
            let colour = if s.favourite { t.accent } else { Color32::WHITE.gamma_multiply(if heart.hovered() { 1.0 } else { 0.75 * warm }) };
            kit::icon::paint(&painter, if s.favourite { &kit::icon::HEART_FILLED } else { &kit::icon::HEART }, heart_rect.center(), colour);
        }
        let heart_pressed = heart.on_hover_text(if s.favourite { "Remove from favourites" } else { "Add to favourites" }).clicked();
        // the title, two lines at most
        let mut y = band.bottom() - 6.0;
        let title = kit::text::clipped(ctx, if s.title.is_empty() { "Untitled" } else { &s.title }, 16.5, BOLD, t.text, 1.25, inner.width(), 2);
        kit::text::put(&painter, pos2(inner.left(), y), title.clone(), t.text, blurred);
        y += title.size().y + 6.0;
        // by: the author's picture and name
        if !s.author.is_empty() {
            let pic = Rect::from_min_size(pos2(inner.left(), y), vec2(20.0, 20.0));
            match self.avatar(ctx, &s.author, blurred) {
                Some(tex) => {
                    egui::Image::from_texture(egui::load::SizedTexture::from_handle(&tex)).corner_radius(10.0).paint_at(ui, pic);
                }
                None => {
                    painter.circle_filled(pic.center(), 10.0, t.accent_soft);
                    let initial: String = s.author.chars().next().filter(|_| !blurred).map(|c| c.to_uppercase().collect()).unwrap_or_default();
                    painter.text(pic.center(), egui::Align2::CENTER_CENTER, initial, FontId::proportional(11.0), t.accent);
                }
            }
            let by = kit::text::clipped(ctx, &s.author, 12.5, SEMIBOLD, t.text_soft, 1.3, inner.width() - 28.0, 1);
            kit::text::put(&painter, pos2(pic.right() + 8.0, pic.center().y - by.size().y / 2.0), by.clone(), t.text_soft, blurred);
            y += 28.0;
        }
        // the foot: a rule, then the numbers and where you are
        let foot_y = inner.bottom() - 18.0;
        painter.line_segment([pos2(inner.left(), foot_y - 10.0), pos2(inner.right(), foot_y - 10.0)], Stroke::new(1.0, t.line));
        let mut fx = inner.left();
        let mut stat = |icon: &kit::icon::Icon, text: &str, colour: Color32| {
            kit::icon::paint(&painter, &kit::icon::Icon { size: 13.0, ..*icon }, pos2(fx + 6.5, foot_y + 9.0), colour);
            let g = kit::text::line(ctx, text, 11.5, SEMIBOLD, colour, 1.2);
            painter.galley(pos2(fx + 17.0, foot_y + 9.0 - g.size().y / 2.0), g.clone(), colour);
            fx += 17.0 + g.size().x + 14.0;
        };
        stat(&kit::icon::BOOK, &format!("{} words", short_count(s.words)), t.muted);
        stat(&kit::icon::CLOCK, &format!("{} min", (s.words / 220).max(1)), t.muted);
        if s.score != 0 {
            stat(&kit::icon::HEART, &score_said(s.score), t.muted);
        }
        // where you are, then the rating, from the right
        let mut rx = inner.right();
        let chip = |rx: &mut f32, text: &str, colour: Color32, filled: bool| {
            let g = kit::text::spaced(ctx, &text.to_uppercase(), 9.5, BOLD, colour, 1.2, 0.6);
            let r = Rect::from_min_size(pos2(*rx - g.size().x - 14.0, foot_y + 9.0 - (g.size().y + 6.0) / 2.0), g.size() + vec2(14.0, 6.0));
            if filled {
                painter.rect_filled(r, r.height() / 2.0, colour.gamma_multiply(0.16));
            }
            painter.rect_stroke(r, r.height() / 2.0, Stroke::new(1.0, colour.gamma_multiply(0.6)), egui::StrokeKind::Inside);
            painter.galley(r.min + vec2(7.0, 3.0), g, colour);
            *rx = r.left() - 6.0;
        };
        if s.read {
            chip(&mut rx, "Read", t.muted, false);
        } else if s.started {
            chip(&mut rx, "Reading", t.accent, true);
        }
        let rating = rating_short(&s.rating);
        if !rating.is_empty() && rx - fx > 50.0 {
            chip(&mut rx, rating, rating_colour(&s.rating), false);
        }
        // tags, one row, above the foot, each in its own colour
        let tags_y = foot_y - 10.0 - 12.0 - 20.0;
        let mut tx = inner.left();
        let mut shown = 0;
        for tag in s.tags.iter().filter(|_| !blurred) {
            let c = tint(tag);
            let g = kit::text::line(ctx, tag, 11.0, SEMIBOLD, c, 1.2);
            let w = g.size().x + 16.0;
            let more = s.tags.len() - shown;
            if tx + w > inner.right() - if more > 1 { 34.0 } else { 0.0 } {
                break;
            }
            let pill = Rect::from_min_size(pos2(tx, tags_y), vec2(w, 20.0));
            painter.rect_filled(pill, 10.0, c.gamma_multiply(0.10));
            painter.rect_stroke(pill, 10.0, Stroke::new(1.0, c.gamma_multiply(0.35)), egui::StrokeKind::Inside);
            painter.galley(pos2(pill.left() + 8.0, pill.center().y - g.size().y / 2.0), g, c);
            tx += w + 5.0;
            shown += 1;
        }
        if shown < s.tags.len() && !blurred {
            let g = kit::text::line(ctx, &format!("+{}", s.tags.len() - shown), 11.0, SEMIBOLD, t.muted, 1.2);
            painter.galley(pos2(tx + 2.0, tags_y + 10.0 - g.size().y / 2.0), g, t.muted);
        }
        // the summary in the room between
        if !s.summary.is_empty() {
            let room = tags_y - 10.0 - y;
            let line_h = 12.5 * 1.45;
            let rows = (room / line_h).floor() as usize;
            if rows > 0 {
                let g = kit::text::clipped(ctx, &s.summary.split_whitespace().collect::<Vec<_>>().join(" "), 12.5, REGULAR, t.text_soft, 1.45, inner.width(), rows);
                kit::text::put(&painter, pos2(inner.left(), y), g, t.text_soft, blurred);
            }
        }
        // the edge, the accent under the pointer
        painter.rect_stroke(rect, round, Stroke::new(1.0, kit::paint::lerp(t.line, t.accent, warm * 0.8)), egui::StrokeKind::Inside);
        (resp, heart_pressed)
    }

    // ------------------------------------------------------------ authors

    fn authors_page(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.add_space(10.0);
        let mut hero = AUTHORS_HERO.load(Ordering::Relaxed);
        ui.horizontal(|ui| {
            kit::say(ui, "Authors", 18.0, BOLD, t.text);
            ui.add_space(14.0);
            let mut at = if hero { 0 } else { 1 };
            if kit::segmented(ui, "vellum-authors-layout", &mut at, &["Hero", "Grid"]) {
                hero = at == 0;
                AUTHORS_HERO.store(hero, Ordering::Relaxed);
            }
        });
        ui.add_space(8.0);
        let Some(mut authors) = self.authors.clone().filter(|_| Scope::Vellum.hide_ready()) else {
            kit::empty(ui, "Loading authors\u{2026}");
            return;
        };
        // only their stories that are not hidden count; none left, not here
        if Scope::Vellum.mode().hide_enabled {
            for a in &mut authors {
                a.stories = self.written.get(&a.name).map_or(0, |ids| ids.iter().filter(|id| !hidden(**id)).count() as u32);
            }
            authors.retain(|a| a.stories > 0);
        }
        if authors.is_empty() {
            kit::empty(ui, "No authors yet");
            return;
        }
        let ctx = ui.ctx().clone();
        let mut chosen = None;
        if hero {
            kit::scroll::page(ui, "vellum-authors-hero", |ui| {
                let full_w = ui.available_width();
                let cell = 200.0;
                let gap = 18.0;
                let columns = ((full_w + gap) / (cell + gap)).floor().max(1.0) as usize;
                let w = (full_w - gap * (columns as f32 - 1.0)) / columns as f32;
                let h = (w * 1.3).round();
                let rows = authors.len().div_ceil(columns);
                let (area, _) = ui.allocate_exact_size(vec2(full_w, rows as f32 * (h + gap)), Sense::hover());
                let seen = ui.clip_rect();
                for (i, a) in authors.iter().enumerate() {
                    let rect = Rect::from_min_size(pos2(area.left() + (i % columns) as f32 * (w + gap), area.top() + (i / columns) as f32 * (h + gap)), vec2(w, h));
                    if !seen.intersects(rect.expand(30.0)) {
                        continue;
                    }
                    let blurred = self.author_veiled(&a.name);
                    let picture = self.avatar(&ctx, &a.name, blurred);
                    if hero_card(ui, t, rect, a, picture.as_ref(), blurred).clicked() {
                        chosen = Some(a.name.clone());
                    }
                }
            });
            if let Some(name) = chosen {
                self.author = name;
                self.shown = Shown::Library;
                self.search(&ctx);
            }
            return;
        }
        kit::scroll::page(ui, "vellum-authors", |ui| {
            let full_w = ui.available_width();
            let cell = 220.0;
            let columns = ((full_w + GAP) / (cell + GAP)).floor().max(1.0) as usize;
            let w = (full_w - GAP * (columns as f32 - 1.0)) / columns as f32;
            let h = 64.0;
            let rows = authors.len().div_ceil(columns);
            let (area, _) = ui.allocate_exact_size(vec2(full_w, rows as f32 * (h + GAP)), Sense::hover());
            let seen = ui.clip_rect();
            for (i, a) in authors.iter().enumerate() {
                let rect = Rect::from_min_size(pos2(area.left() + (i % columns) as f32 * (w + GAP), area.top() + (i / columns) as f32 * (h + GAP)), vec2(w, h));
                if !seen.intersects(rect) {
                    continue;
                }
                let resp = ui.interact(rect, Id::unique(("vellum-author", &a.name)), Sense::click());
                let painter = ui.painter_at(rect);
                painter.rect(rect, 12.0, if resp.hovered() { t.card_hover } else { t.card }, Stroke::new(1.0, if resp.hovered() { t.accent } else { t.line }), egui::StrokeKind::Inside);
                let pic = Rect::from_min_size(rect.min + vec2(12.0, 12.0), vec2(40.0, 40.0));
                let blurred = self.author_veiled(&a.name);
                match self.avatar(&ctx, &a.name, blurred) {
                    Some(tex) => {
                        egui::Image::from_texture(egui::load::SizedTexture::from_handle(&tex)).corner_radius(20.0).paint_at(ui, pic);
                    }
                    None => {
                        painter.circle_filled(pic.center(), 20.0, t.accent_soft);
                        let initial: String = a.name.chars().next().filter(|_| !blurred).map(|c| c.to_uppercase().collect()).unwrap_or_default();
                        painter.text(pic.center(), egui::Align2::CENTER_CENTER, initial, FontId::proportional(17.0), t.accent);
                    }
                }
                let name = kit::text::line(&ctx, &a.name, 14.0, BOLD, t.text, 1.3);
                kit::text::put(&painter.with_clip_rect(Rect::from_min_max(pos2(pic.right() + 10.0, rect.top()), rect.max - vec2(8.0, 0.0))), pos2(pic.right() + 10.0, rect.top() + 13.0), name, t.text, blurred);
                let line = format!("{} \u{b7} {} {}", site_said(&a.site), a.stories, if a.stories == 1 { "story" } else { "stories" });
                let g = kit::text::line(&ctx, &line, 12.0, REGULAR, t.muted, 1.3);
                painter.galley(pos2(pic.right() + 10.0, rect.top() + 34.0), g, t.muted);
                if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    chosen = Some(a.name.clone());
                }
            }
        });
        if let Some(name) = chosen {
            self.author = name;
            self.shown = Shown::Library;
            self.search(&ctx);
        }
    }

    // ------------------------------------------------------------ tags

    fn tags_page(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            kit::say(ui, "Tags", 18.0, BOLD, t.text);
            ui.add_space(12.0);
            if Field::new(&mut self.tags_like).hint("Find a tag").width(260.0).show(ui).changed() {
                self.tags_typed_at = Some(Instant::now());
            }
        });
        ui.add_space(4.0);
        note(ui, "Click a tag to see its stories; right-click to rename it (onto another: the two merge) or take it off every story.", t);
        ui.add_space(8.0);
        let Some((_, mut tags)) = self.tags.clone() else {
            kit::empty(ui, "Loading tags\u{2026}");
            return;
        };
        let had = tags.len();
        if Scope::Vellum.mode().on() {
            // only what a story that shows in full carries: a tag all its
            // own would give a blurred or hidden one away
            let seen: HashSet<&str> = self.carried.iter().filter(|(id, _)| !Scope::Vellum.covered(*id as u32)).flat_map(|(_, t)| t.iter().map(String::as_str)).collect();
            tags.retain(|t| seen.contains(t.tag.as_str()) && !Scope::Vellum.covered_tag(&t.tag));
        }
        if tags.len() < had {
            let n = had - tags.len();
            note(ui, &format!("Stream mode leaves out {} tag{}: only those on the cards of stories it shows are listed.", commas(n as u64), if n == 1 { "" } else { "s" }), t);
            ui.add_space(8.0);
            if tags.is_empty() {
                return;
            }
        }
        if tags.is_empty() {
            kit::empty(ui, "No tags");
            return;
        }
        let mut chosen = None;
        kit::scroll::page(ui, "vellum-tags", |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.set_max_width(520.0);
            for tag in &tags {
                let row = kit::tag_row(ui, &tag.tag, Some(&commas(tag.count)), false, false, false);
                if row.response.secondary_clicked()
                    && let Some(at) = row.response.interact_pointer_pos()
                {
                    kit::open_about(&ctx, tag_menu_id(), at, tag.tag.clone());
                } else if row.response.clicked() {
                    chosen = Some(tag.tag.clone());
                }
            }
        });
        if let Some(tag) = chosen {
            self.terms = tag.replace(' ', "_");
            self.author.clear();
            self.shown = Shown::Library;
            self.search(&ctx);
        }
    }

    // ------------------------------------------------------------ settings

    fn settings_page(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        kit::scroll::page(ui, "vellum-settings", |ui| {
            ui.set_max_width(720.0);
            ui.spacing_mut().item_spacing.y = 14.0;
            ui.add_space(10.0);
            self.stream_card.ui(ui, t, &mut self.stream_suggest);
            kit::card(ui, 18.0, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                kit::say(ui, "Reading", 15.0, BOLD, t.text);
                note(ui, "How every story reads unless its author or the story itself is set otherwise (change those from the reader's Aa).", t);
                match self.everywhere.clone() {
                    None => {
                        kit::empty(ui, "Loading\u{2026}");
                    }
                    Some(mut look) => {
                        let shown = resolved(&look, &ReaderLook::default(), &ReaderLook::default());
                        if look_controls(ui, t, &mut look, &shown, "vellum-everywhere") {
                            self.everywhere = Some(look.clone());
                            self.run(&ctx, move |c| Msg::Everywhere(c.set_reader_look(&look).map_err(|e| e.to_string())));
                        }
                    }
                }
                if ui.add(Button::new("Clear every author's and story's own look").small()).clicked() {
                    self.run(&ctx, |c| Msg::Said(c.clear_reader_looks().map(|v| format!("{} own looks cleared", v["stories"].as_u64().unwrap_or(0))).map_err(|e| e.to_string())));
                }
            });
            kit::card(ui, 18.0, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                kit::say(ui, "Move from old Vellum", 15.0, BOLD, t.text);
                note(ui, "Brings in old Vellum's stories, chapters, tags, categories, series, authors' pictures, favourites, where you stopped and reading looks. Its database is only read; importing again updates rather than adding twice. Give paths on the server: stop old Vellum first, or copy vellum.db while it is stopped.", t);
                let w = ui.available_width().min(560.0);
                Field::new(&mut self.import_db).hint("vellum.db on the server, e.g. /srv/vellum/vellum.db").width(w).show(ui);
                Field::new(&mut self.import_avatars).hint("Its authors folder (empty: the one beside vellum.db)").width(w).show(ui);
                let ready = !self.import_db.trim().is_empty() && !self.importing;
                if ui.add(Button::new(if self.importing { "Importing\u{2026}" } else { "Import" }).primary().enabled(ready)).clicked() {
                    self.importing = true;
                    let body = VellumImportBody { db: self.import_db.trim().to_string(), avatars: Some(self.import_avatars.trim().to_string()).filter(|a| !a.is_empty()) };
                    self.run(&ctx, move |c| Msg::Imported(c.import_vellum(&body).map_err(|e| e.to_string())));
                }
                match &self.imported {
                    Some(Ok(r)) => {
                        let said = format!(
                            "{} stories read: {} added, {} brought up to date. {} chapters, {} authors ({} pictures), {} categories, {} series, {} reading looks.",
                            r.stories, r.added, r.updated, r.chapters, r.authors, r.avatars, r.categories, r.series, r.looks
                        );
                        wrapped(ui, &said, 12.5, t.text);
                        for p in r.problems.iter().take(12) {
                            wrapped(ui, p, 12.0, t.danger);
                        }
                    }
                    Some(Err(e)) => wrapped(ui, e, 12.5, t.danger),
                    None => {}
                }
            });
            if let Some((s, bad)) = &self.said {
                wrapped(ui, s, 12.5, if *bad { t.danger } else { t.muted });
            }
        });
    }

    // ------------------------------------------------------------ reader

    fn reader_page(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        install_fonts(&ctx);
        let Some(mut r) = self.reader.take() else { return };
        let blurred = veiled(r.story.id);
        let area = ui.max_rect();
        let look = r.look();
        let (ground, ink, quiet) = page_colours(look.theme.as_deref().unwrap_or("midnight"));
        ui.painter().rect_filled(area, 0.0, ground);
        // the bar along the top
        let bar = Rect::from_min_size(area.min, vec2(area.width(), 52.0));
        let mut leave = false;
        let mut go_to: Option<usize> = None;
        ui.scope_builder(UiBuilder::new().max_rect(bar.shrink2(vec2(16.0, 9.0))), |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if ui.add(Button::new("Library").icon(&kit::icon::BACK).small()).clicked() {
                    leave = true;
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(Button::new("Aa").small().on(r.drawer)).on_hover_text("How it reads").clicked() {
                        r.drawer = !r.drawer;
                    }
                    if r.story.chapters.len() > 1 {
                        let names: Vec<String> = r.story.chapters.iter().enumerate().map(|(i, c)| if c.title.trim().is_empty() || blurred { format!("Chapter {}", i + 1) } else { c.title.clone() }).collect();
                        let names: Vec<&str> = names.iter().map(String::as_str).collect();
                        let mut at = r.at;
                        if kit::select(ui, "vellum-chapter", &mut at, &names, 220.0) {
                            go_to = Some(at);
                        }
                    }
                });
            });
        });
        // a thin line of how far through the chapter
        let body = Rect::from_min_max(pos2(area.left(), bar.bottom()), area.max);
        ui.painter().line_segment([pos2(area.left(), bar.bottom()), pos2(area.right(), bar.bottom())], Stroke::new(1.0, quiet.gamma_multiply(0.25)));
        let size = look.font_size.unwrap_or(18.0);
        // the measure: characters a line at about half the size each
        let column = (look.width.unwrap_or(68) as f32 * size * 0.5).min(body.width() - 48.0).max(240.0);
        let mut end_of_chapter = false;
        let mut reached_end = false;
        // where the bar rests in the page (above the foot), when laid out
        let mut bar_at: Option<f32> = None;
        // the story's foot has its own ground, outside the page's fade
        let foot = ui.painter().add(egui::Shape::Noop);
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
            let scroll = egui::ScrollArea::vertical().id_salt(("vellum-reader", r.story.id, r.at)).auto_shrink(false);
            let scroll = if std::mem::take(&mut r.fresh) && r.scroll_to.is_none() { scroll.vertical_scroll_offset(0.0) } else { scroll };
            kit::scroll::area(ui, scroll, |ui| {
                let left = ui.max_rect().center().x - column / 2.0;
                ui.add_space(36.0);
                match &r.text {
                    None => {
                        ui.add_space(40.0);
                        ui.vertical_centered(|ui| kit::say(ui, "Opening\u{2026}", 14.0, REGULAR, quiet));
                    }
                    Some(Err(e)) => {
                        let e = e.clone();
                        ui.vertical_centered(|ui| wrapped(ui, &e, 13.0, t.danger));
                    }
                    Some(Ok(text)) => {
                        let title = r.story.chapters.get(r.at).map(|c| c.title.clone()).filter(|c| !c.trim().is_empty()).unwrap_or_else(|| text.title.clone());
                        // the chapter's own first heading often is its title: not said twice
                        let said_inside = says_itself(&r.blocks, &title);
                        if !title.trim().is_empty() && r.story.chapters.len() > 1 && !said_inside {
                            let g = kit::text::wrapped(&ctx, &title, size * 1.2, SEMIBOLD, quiet, 1.3, column);
                            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + size), Sense::hover());
                            kit::text::put(ui.painter(), pos2(left, rect.top()), g, quiet, blurred);
                        }
                        let top_para = paint_blocks(ui, &r.blocks, &mut r.laid, &look, (left, column), (ink, quiet), blurred, &mut r.scroll_to);
                        if let Some(p) = top_para
                            && p != r.reading
                        {
                            r.reading = p;
                            r.moved_at = Some(Instant::now());
                        }
                        ui.add_space(30.0);
                        end_of_chapter = true;
                    }
                }
                if end_of_chapter {
                    let last = r.at + 1 >= r.story.chapters.len();
                    if last {
                        ui.vertical_centered(|ui| ui.label(egui::RichText::new("\u{2766}").font(fleuron_font(22.0)).color(quiet)));
                    }
                    ui.add_space(40.0);
                    // the bar's own place, just above the foot: it rests
                    // here once the page is scrolled this far
                    let (flow, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAR_H), Sense::hover());
                    if std::mem::take(&mut r.to_foot) {
                        ui.scroll_to_rect(flow, Some(Align::TOP));
                    }
                    bar_at = Some(flow.top());
                    if last && ui.is_rect_visible(flow) {
                        reached_end = true;
                    }
                    self.story_foot(ui, t, &mut r, &mut go_to);
                }
            });
        });
        if let Some(top) = bar_at.map(|y| y + BAR_H).filter(|y| *y < body.bottom()) {
            ui.painter().set(foot, egui::Shape::rect_filled(Rect::from_min_max(pos2(body.left(), top.max(body.top())), body.max), 0.0, INK_VOID));
        }
        // the bar: at the foot of the window while reading, resting on the
        // story's foot once scrolled to it
        let bar_top = bar_at.map_or(body.bottom() - BAR_H, |y| y.min(body.bottom() - BAR_H));
        let bar = Rect::from_min_size(pos2(body.left(), bar_top), vec2(body.width(), BAR_H));
        if self.foot_bar(ui, &mut r, bar, body) {
            r.to_foot = true;
            ctx.request_repaint();
        }
        // the drawer: how it reads, at the level chosen
        if r.drawer {
            let rect = Rect::from_min_size(pos2(area.right() - 330.0, bar.bottom() + 10.0), vec2(314.0, 420.0));
            egui::Area::new(Id::unique("vellum-drawer")).order(egui::Order::Foreground).fixed_pos(rect.min).show(&ctx, |ui| {
                ui.set_width(rect.width());
                kit::card(ui, 16.0, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    let mut scope = r.scope;
                    if kit::segmented(ui, "vellum-scope", &mut scope, &SCOPES) {
                        r.scope = scope;
                    }
                    let shown = r.look();
                    let id = format!("vellum-look-{}", r.scope);
                    let mut chosen = r.scope_look().clone();
                    if look_controls(ui, t, &mut chosen, &shown, &id) {
                        *r.scope_look() = chosen;
                        r.look_changed_at = Some(Instant::now());
                    }
                    let unset = r.scope_look().is_empty();
                    let what = match r.scope {
                        0 => "This story follows its author's look",
                        1 => "This author follows the everywhere look",
                        _ => "",
                    };
                    if r.scope < 2 && unset {
                        note(ui, what, t);
                    } else if ui.add(Button::new("Reset").small()).clicked() {
                        *r.scope_look() = ReaderLook::default();
                        r.look_changed_at = Some(Instant::now());
                    }
                });
            });
        }
        // a change of look is sent a moment after the last one
        if let Some(at) = r.look_changed_at {
            if at.elapsed() > Duration::from_millis(500) {
                r.look_changed_at = None;
                let (id, author, scope) = (r.story.id, r.story.author.clone(), r.scope);
                let look = r.scope_look().clone();
                match scope {
                    0 => self.edit(&ctx, id, StoryBody { look: Some(look), ..Default::default() }),
                    1 => self.run(&ctx, move |c| Msg::Said(c.set_author_look(&author, &look).map(|_| if blurred { "The author's look is kept".to_string() } else { format!("{author}'s look kept") }).map_err(|e| e.to_string()))),
                    _ => self.run(&ctx, move |c| Msg::Everywhere(c.set_reader_look(&look).map_err(|e| e.to_string()))),
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(120));
            }
        }
        // where you are, kept a moment after it stops changing
        if let Some(at) = r.moved_at {
            if at.elapsed() > Duration::from_millis(1500) {
                r.moved_at = None;
                if let Some(chapter) = r.chapter_id() {
                    let body = StoryBody { progress: Some(Some(StoryProgress { chapter, para: r.reading })), ..Default::default() };
                    r.story.progress = Some(StoryProgress { chapter, para: r.reading });
                    let id = r.story.id;
                    self.run(&ctx, move |c| {
                        // a place kept is quiet: nothing to say
                        let _ = c.edit_story(id, &body, Some(crate::shell::client_id()));
                        Msg::Kept
                    });
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(300));
            }
        }
        // the last chapter's end, seen: read
        if reached_end && !r.story.read {
            r.story.read = true;
            self.edit(&ctx, r.story.id, StoryBody { read: Some(true), ..Default::default() });
        }
        if let Some(at) = go_to.filter(|a| *a < r.story.chapters.len() && *a != r.at) {
            r.at = at;
            (r.text, r.blocks, r.laid, r.scroll_to, r.reading, r.fresh) = (None, Vec::new(), None, None, 0, true);
            if let Some(c) = r.chapter_id() {
                self.read_chapter(&ctx, r.story.id, c);
                r.story.progress = Some(StoryProgress { chapter: c, para: 0 });
                r.moved_at = Some(Instant::now());
            }
        }
        // a tag pressed in the foot: the library, searched for it
        if let Some(tag) = r.filter_tag.take() {
            leave = true;
            self.terms = tag.replace(' ', "_");
            self.shown = Shown::Library;
            self.search(&ctx);
        }
        if !leave {
            self.reader = Some(r);
        } else {
            self.said = None;
        }
    }

    /// The bar along the foot of the reader ([`story_bar`]). Gives whether
    /// the title was pressed.
    fn foot_bar(&mut self, ui: &mut Ui, r: &mut Reader, bar: Rect, clip: Rect) -> bool {
        let ctx = ui.ctx().clone();
        let blurred = veiled(r.story.id);
        let picture = self.avatar(&ctx, &r.story.author, blurred);
        let pressed = story_bar(ui, &r.story, picture, r.story.favourite, blurred, bar, clip);
        if pressed.favourite {
            r.story.favourite = !r.story.favourite;
            self.edit(&ctx, r.story.id, StoryBody { favourite: Some(r.story.favourite), ..Default::default() });
        }
        pressed.title
    }

    /// The story's foot, under each chapter: its summary, its place in the
    /// collection (the chapters, with the one before and after), its tags
    /// (pressed: the library searched for it; × takes it off this story),
    /// a tag to add, and more like it.
    fn story_foot(&mut self, ui: &mut Ui, t: &Tokens, r: &mut Reader, go_to: &mut Option<usize>) {
        let ctx = ui.ctx().clone();
        let blurred = veiled(r.story.id);
        let full = ui.max_rect();
        let w = (full.width() - 64.0).clamp(240.0, 1050.0);
        let left = full.center().x - w / 2.0;
        ui.add_space(40.0);
        let room = Rect::from_min_max(pos2(left, ui.cursor().top()), pos2(left + w, full.bottom().max(ui.cursor().top() + 10.0)));
        ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
            ui.set_width(w);
            ui.spacing_mut().item_spacing.y = 25.0;
            if let Some(chapter) = story_about(ui, t, w, &r.story, r.at, &mut r.chapters_open, blurred, true, go_to) {
                let id = r.story.id;
                self.run(&ctx, move |c| Msg::Story(c.delete_story_chapter(id, chapter).map_err(|e| e.to_string())));
            }
            // the tags, each in its own colour (a blurred story's say what it is)
            if blurred {
                note(ui, "Stream mode blurs this story: its tags are not shown.", t);
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                if blurred {
                    return;
                }
                let mut remove = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for tag in &r.story.tags {
                        match tinted_tag(ui, tag) {
                            TagPress::Search => r.filter_tag = Some(tag.clone()),
                            TagPress::Remove => remove = Some(tag.clone()),
                            TagPress::None => {}
                        }
                    }
                });
                if let Some(tag) = remove {
                    r.story.tags.retain(|x| *x != tag);
                    self.edit(&ctx, r.story.id, StoryBody { remove_tags: vec![tag], ..Default::default() });
                }
                let field = Field::new(&mut r.adding_tag).hint("Add a tag (category:name, series:name)").width(w.min(360.0)).id(Id::unique("vellum-add-tag")).show(ui);
                let took = self.suggest_add.under(&ctx, &field, &mut r.adding_tag, Sep::Space, false);
                if field.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter)) && !took {
                    let tags: Vec<String> = r.adding_tag.split_whitespace().map(|t| t.replace('_', " ")).collect();
                    r.adding_tag.clear();
                    if !tags.is_empty() {
                        self.edit(&ctx, r.story.id, StoryBody { add_tags: tags, ..Default::default() });
                    }
                }
                if let Some(e) = &r.error {
                    wrapped(ui, e, 12.5, t.danger);
                }
            });
            // more like this
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 12.0;
                label(ui, None, "More like this", t.accent.gamma_multiply(0.85));
                match r.similar.clone().map(|s| s.into_iter().filter(|s| !hidden(s.id)).collect::<Vec<_>>()) {
                    None => wrapped(ui, "Finding related stories\u{2026}", 13.0, FAINT),
                    Some(s) if s.is_empty() && r.similar.as_ref().is_some_and(|all| !all.is_empty()) => wrapped(ui, "Stream mode hides the stories like this one.", 13.0, FAINT),
                    Some(s) if s.is_empty() => wrapped(ui, "No look-alikes yet: add tags to a few stories to bring related reads up.", 13.0, FAINT),
                    Some(similar) => {
                        let mine: HashSet<&String> = r.story.tags.iter().collect();
                        // the frame tells the row's side fades what ground they are on
                        egui::Frame::new().fill(INK_VOID).show(ui, |ui| {
                            egui::ScrollArea::horizontal().id_salt(("vellum-similar", r.story.id)).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                    for s in &similar {
                                        let shared = s.tags.iter().filter(|x| mine.contains(x)).count();
                                        if similar_card(ui, t, s, shared).clicked() {
                                            self.open(&ctx, s.id);
                                        }
                                    }
                                });
                                ui.add_space(6.0);
                            });
                        });
                    }
                }
            });
            ui.add_space(30.0);
        });
    }

    // ------------------------------------------------------------ menus, dialogs

    fn dialogs(&mut self, ctx: &Context, t: &Tokens) {
        if let Some(card) = kit::about::<StoryCard>(ctx, card_menu_id()).filter(|s| !hidden(s.id)) {
            let items = vec![
                MenuItem::new("Read"),
                MenuItem::new("Open at the site").icon(&kit::icon::EXTERNAL),
                MenuItem::new(if card.favourite { "Remove from favourites" } else { "Add to favourites" }).icon(&kit::icon::HEART),
                MenuItem::new(if card.read { "Mark unread" } else { "Mark read" }),
                MenuItem::new("More by this author").enabled(!card.author.is_empty()),
            ];
            let danger = vec![MenuItem::new("Delete story").icon(&kit::icon::TRASH_CAN).danger()];
            match kit::context_menu(ctx, card_menu_id(), &[MenuSection { title: None, items }, MenuSection { title: None, items: danger }]) {
                Some((0, 0)) => self.open(ctx, card.id),
                Some((0, 1)) => {
                    let id = card.id;
                    let (tx, ctx2) = (self.tx.clone(), ctx.clone());
                    let client = self.client.clone();
                    std::thread::spawn(move || {
                        if let Ok(s) = client.story(id)
                            && !s.story.source_url.is_empty()
                        {
                            ctx2.open_url(egui::OpenUrl::new_tab(&s.story.source_url));
                        }
                        let _ = tx.send(Msg::Kept);
                    });
                }
                Some((0, 2)) => self.mark(ctx, card.id, StoryBody { favourite: Some(!card.favourite), ..Default::default() }),
                Some((0, 3)) => self.mark(ctx, card.id, StoryBody { read: Some(!card.read), ..Default::default() }),
                Some((0, 4)) => {
                    self.author = card.author.clone();
                    self.search(ctx);
                }
                Some((1, 0)) => self.deleting = Some(card),
                _ => {}
            }
        }
        if let Some(tag) = kit::about::<String>(ctx, tag_menu_id()) {
            let items = vec![MenuItem::new("Show its stories"), MenuItem::new("Rename\u{2026}").icon(&kit::icon::EDIT)];
            let danger = vec![MenuItem::new("Take off every story").icon(&kit::icon::TRASH_CAN).danger()];
            match kit::context_menu(ctx, tag_menu_id(), &[MenuSection { title: None, items }, MenuSection { title: None, items: danger }]) {
                Some((0, 0)) => {
                    self.terms = tag.replace(' ', "_");
                    self.shown = Shown::Library;
                    self.search(ctx);
                }
                Some((0, 1)) => self.renaming = Some((tag.clone(), tag)),
                Some((1, 0)) => {
                    self.run(ctx, move |c| Msg::Said(c.remove_story_tag(&tag).map(|v| format!("taken off {} stories", v["stories"].as_u64().unwrap_or(0))).map_err(|e| e.to_string())));
                }
                _ => {}
            }
        }
        if let Some((from, mut to)) = self.renaming.take() {
            let mut go = false;
            let (_, dismissed) = kit::dialog(ctx, Id::unique("vellum-rename"), 460.0, "Rename tag", |ui| {
                note(ui, "On every story. Renamed onto a tag stories have already, the two become one.", t);
                let r = Field::new(&mut to).width(ui.available_width()).show(ui);
                r.request_focus();
                ui.horizontal(|ui| {
                    go = ui.add(Button::new("Rename").primary().enabled(!to.trim().is_empty() && to.trim() != from)).clicked() || kit::dialog_enter(ctx, Id::unique("vellum-rename"));
                    if ui.add(Button::new("Cancel")).clicked() {
                        to.clear();
                    }
                });
            });
            if go && !to.trim().is_empty() {
                let (f, n) = (from.clone(), to.trim().replace('_', " "));
                self.run(ctx, move |c| Msg::Said(c.rename_story_tag(&f, &n).map(|v| format!("renamed on {} stories", v["stories"].as_u64().unwrap_or(0))).map_err(|e| e.to_string())));
            } else if !dismissed && !to.is_empty() {
                self.renaming = Some((from, to));
            }
        }
        if let Some((from, into)) = self.merging.take() {
            let mut keep = true;
            let (_, dismissed) = kit::dialog(ctx, Id::unique("vellum-merge"), 480.0, "Add as chapters", |ui| {
                note(
                    ui,
                    &format!(
                        "{} ({} chapter{}) becomes the last chapter{} of {}. Its tags join it, and it is no longer a story of its own.",
                        named(from.id, &from.title),
                        from.chapters,
                        if from.chapters == 1 { "" } else { "s" },
                        if from.chapters == 1 { "" } else { "s" },
                        named(into.id, &into.title)
                    ),
                    t,
                );
                ui.horizontal(|ui| {
                    if ui.add(Button::new("Add as chapters").primary()).clicked() {
                        let (into_id, from_id, title) = (into.id, from.id, named(into.id, &into.title));
                        self.run(ctx, move |c| Msg::Said(c.merge_stories(into_id, from_id).map(|_| format!("Added to {title}")).map_err(|e| e.to_string())));
                        keep = false;
                    }
                    if ui.add(Button::new("Cancel")).clicked() {
                        keep = false;
                    }
                });
            });
            if keep && !dismissed {
                self.merging = Some((from, into));
            }
        }
        if let Some(card) = self.deleting.take() {
            let mut keep = true;
            let (_, dismissed) = kit::dialog(ctx, Id::unique("vellum-delete"), 460.0, "Delete story", |ui| {
                note(ui, &format!("{} and all its chapters are removed from Vellum. Saving its page again brings it back.", named(card.id, &card.title)), t);
                ui.horizontal(|ui| {
                    if ui.add(Button::new("Delete").danger()).clicked() {
                        let id = card.id;
                        self.run(ctx, move |c| Msg::Deleted(id, c.delete_story(id).map(|_| ()).map_err(|e| e.to_string())));
                        keep = false;
                    }
                    if ui.add(Button::new("Cancel")).clicked() {
                        keep = false;
                    }
                });
            });
            if keep && !dismissed {
                self.deleting = Some(card);
            }
        }
    }
}

/// What was pressed in [`story_bar`].
#[derive(Default)]
pub(crate) struct BarPress {
    pub title: bool,
    pub favourite: bool,
}

/// The bar along the foot of the reader, as old Vellum's: the author's
/// picture rising above it, who wrote it, the title with its rating and
/// numbers (pressed: the story's foot), the site and the heart. `clip`
/// is the reader's page.
pub(crate) fn story_bar(ui: &mut Ui, story: &Story, picture: Option<TextureHandle>, favourite: bool, blurred: bool, bar: Rect, clip: Rect) -> BarPress {
    let mut press = BarPress::default();
    let ctx = ui.ctx().clone();
    let t = kit::tokens(&ctx);
    let painter = ui.painter().with_clip_rect(clip);
    // presses on the bar never reach the page under it
    let _ = ui.interact(bar.intersect(clip), Id::unique("vellum-bar"), Sense::click());
    kit::paint::shadow(&painter, bar, 0.0, kit::tokens::Shade { y: -8.0, blur: 30.0, color: Color32::from_black_alpha(60) });
    painter.rect_filled(bar, 0.0, Color32::from_rgba_unmultiplied(0x12, 0x17, 0x1e, 0xfc));
    painter.line_segment([bar.left_top(), bar.right_top()], Stroke::new(1.0, rule()));
    let inner = Rect::from_center_size(bar.center(), vec2(bar.width().min(1120.0), bar.height()));
    let narrow = bar.width() < 820.0;
    // the picture: big and rising above the bar, small inside it when narrow
    let pfp = if narrow {
        Rect::from_min_size(pos2(inner.left() + 18.0, bar.center().y - 18.5), vec2(37.0, 37.0))
    } else {
        Rect::from_min_size(pos2(inner.left() + 24.0, bar.bottom() - 14.0 - PFP), vec2(PFP, PFP))
    };
    let round = if narrow { 11.0 } else { 18.0 };
    let _ = ui.interact(pfp.intersect(clip), Id::unique("vellum-bar-pfp"), Sense::click());
    if !narrow {
        kit::paint::shadow(&painter, pfp, round, kit::tokens::Shade { y: 10.0, blur: 28.0, color: Color32::from_black_alpha(140) });
    }
    painter.rect_filled(pfp, round, LEATHER_2);
    let author = story.author.clone();
    match picture {
        Some(tex) => {
            // cropped to a square from the middle (`object-fit: cover`)
            let [w, h] = tex.resolution().map(|n| n.max(1) as f32);
            let uv = if w > h {
                let k = (1.0 - h / w) / 2.0;
                Rect::from_min_max(pos2(k, 0.0), pos2(1.0 - k, 1.0))
            } else {
                let k = (1.0 - w / h) / 2.0;
                Rect::from_min_max(pos2(0.0, k), pos2(1.0, 1.0 - k))
            };
            let mut on = ui.new_child(UiBuilder::new().max_rect(pfp));
            on.set_clip_rect(clip);
            egui::Image::from_texture(&tex).uv(uv).corner_radius(round).paint_at(&on, pfp);
        }
        None => {
            let initial = author.trim().chars().next().filter(|_| !blurred).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
            painter.text(pfp.center(), egui::Align2::CENTER_CENTER, initial, FontId::proportional(if narrow { 16.0 } else { 44.0 }), t.accent.gamma_multiply(0.7));
        }
    }
    painter.rect_stroke(pfp, round, Stroke::new(2.0, INK_VOID), egui::StrokeKind::Inside);
    painter.rect_stroke(pfp, round, Stroke::new(1.0, rule_2()), egui::StrokeKind::Outside);

    let mut x = inner.left() + if narrow { 18.0 + 37.0 + 12.0 } else { 172.0 };
    let right = inner.right() - if narrow { 18.0 } else { 28.0 };
    let mid = bar.center().y;
    // the buttons on the right: the site, the heart
    let square = |ui: &mut Ui, rect: Rect, id: &str, icon: &kit::icon::Icon, on: bool| -> egui::Response {
        let resp = ui.interact(rect, Id::unique(("vellum-bar", id)), Sense::click());
        let hot = resp.hovered() || on;
        let p = ui.painter().with_clip_rect(clip);
        p.rect_filled(rect, 8.0, if on { t.accent.gamma_multiply(0.12) } else { Color32::from_white_alpha(4) });
        p.rect_stroke(rect, 8.0, Stroke::new(1.0, if hot { t.accent.gamma_multiply(0.7) } else { rule() }), egui::StrokeKind::Inside);
        kit::icon::paint(&p, &kit::icon::Icon { size: 16.0, ..*icon }, rect.center(), if hot { t.accent } else { FAINT });
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp
    };
    let heart = Rect::from_center_size(pos2(right - 16.0, mid), vec2(32.0, 32.0));
    let icon = if favourite { &kit::icon::HEART_FILLED } else { &kit::icon::HEART };
    if square(ui, heart, "fav", icon, favourite).on_hover_text(if favourite { "Remove from favourites" } else { "Add to favourites" }).clicked() {
        press.favourite = true;
    }
    let mut actions = heart.left();
    if !story.source_url.is_empty() && !narrow {
        let site = Rect::from_center_size(pos2(heart.left() - 8.0 - 16.0, mid), vec2(32.0, 32.0));
        let said = format!("Open at {}", site_said(&story.site));
        if square(ui, site, "site", &kit::icon::EXTERNAL, false).on_hover_text(said).clicked() {
            ctx.open_url(egui::OpenUrl::new_tab(&story.source_url));
        }
        actions = site.left();
    }
    let divider = |x: f32| painter.line_segment([pos2(x, bar.top() + 14.0), pos2(x, bar.bottom() - 14.0)], Stroke::new(1.0, rule()));
    divider(actions - 13.0);
    // who wrote it
    if !narrow {
        let name = kit::text::clipped(&ctx, if author.is_empty() { "Unknown" } else { &author }, 12.5, SEMIBOLD, PARCHMENT, 1.3, 155.0, 1);
        let handle = kit::text::clipped(&ctx, &handle_of(story), 10.5, REGULAR, FAINT, 1.3, 155.0, 1);
        let h = name.size().y + 1.0 + handle.size().y;
        let w = name.size().x.max(handle.size().x);
        kit::text::put(&painter, pos2(x, mid - h / 2.0), name.clone(), PARCHMENT, blurred);
        kit::text::put(&painter, pos2(x, mid - h / 2.0 + name.size().y + 1.0), handle, FAINT, blurred);
        x += w + 13.0;
        divider(x);
        x += 13.0;
    }
    // the title, its rating and numbers: pressed, the story's foot
    let zone = Rect::from_min_max(pos2(x, bar.top() + 10.0), pos2(actions - 26.0, bar.bottom() - 10.0));
    if zone.width() > 60.0 {
        let resp = ui.interact(zone, Id::unique("vellum-bar-title"), Sense::click());
        if resp.hovered() {
            painter.rect_filled(zone, 9.0, LEATHER_2);
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        press.title = resp.on_hover_text("The story's details and more like it").clicked();
        let room = zone.width() - 16.0 - 26.0;
        let rating = story.rating.trim().to_uppercase();
        let chip = (!rating.is_empty()).then(|| kit::text::spaced(&ctx, &rating, 8.5, BOLD, OXBLOOD, 1.2, 0.8));
        let chip_w = chip.as_ref().map_or(0.0, |c| c.size().x + 10.0 + 9.0);
        let title = kit::text::clipped(&ctx, if story.title.is_empty() { "Untitled" } else { &story.title }, 12.5, SEMIBOLD, PARCHMENT, 1.3, (room - chip_w).max(40.0), 1);
        let stats_h = 14.0;
        let h = title.size().y + 4.0 + stats_h;
        let top = mid - h / 2.0;
        let tx = zone.left() + 8.0;
        kit::text::put(&painter, pos2(tx, top), title.clone(), PARCHMENT, blurred);
        if let Some(c) = chip {
            let at = Rect::from_min_size(pos2(tx + title.size().x + 9.0, top + (title.size().y - c.size().y - 2.0) / 2.0), vec2(c.size().x + 10.0, c.size().y + 2.0));
            painter.rect_stroke(at, 4.0, Stroke::new(1.0, OXBLOOD_DIM), egui::StrokeKind::Inside);
            painter.galley(pos2(at.left() + 5.0, at.top() + 1.0), c, OXBLOOD);
        }
        // chapters, words, score
        let mut sx = tx;
        let sy = top + title.size().y + 4.0 + stats_h / 2.0;
        let mut stat = |icon: &kit::icon::Icon, text: &str, colour: Color32| {
            kit::icon::paint(&painter, &kit::icon::Icon { size: 12.0, ..*icon }, pos2(sx + 6.0, sy), colour.gamma_multiply(0.85));
            let g = kit::text::line(&ctx, text, 10.5, REGULAR, colour, 1.2);
            painter.galley(pos2(sx + 16.0, sy - g.size().y / 2.0), g.clone(), colour);
            sx += 16.0 + g.size().x + 12.0;
        };
        if story.chapters.len() > 1 {
            stat(&kit::icon::LAYERS, &format!("{} ch", story.chapters.len()), FAINT);
        }
        stat(&kit::icon::BOOK, &format!("{}w", commas(story.words)), FAINT);
        stat(&kit::icon::HEART, &score_said(story.score), OXBLOOD);
        kit::icon::paint(&painter, &kit::icon::Icon { size: 15.0, ..kit::icon::CHEVRON_DOWN }, pos2(zone.right() - 16.0, mid), FADED);
    }
    press
}

/// A story's summary, and its place in the collection: every chapter, with
/// the one before and after. Gives the chapter to take out of it, where
/// they may be (`removable`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn story_about(ui: &mut Ui, t: &Tokens, w: f32, story: &Story, at_now: usize, open: &mut bool, blurred: bool, removable: bool, go_to: &mut Option<usize>) -> Option<u64> {
    let ctx = ui.ctx().clone();
    let mut gone = None;
    let description = story.description.split_whitespace().collect::<Vec<_>>().join(" ");
    if !description.is_empty() {
        let g = kit::text::wrapped(&ctx, &description, 14.0, REGULAR, FADED, 1.8, w.min(780.0));
        let (rect, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
        kit::text::put(ui.painter(), rect.min, g, FADED, blurred);
    }
    // in collection: the chapters
    let n = story.chapters.len();
    if n > 1 {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            label(ui, Some(&kit::icon::LAYERS), "In collection", FAINT);
            let names: Vec<String> = story.chapters.iter().enumerate().map(|(i, c)| if c.title.trim().is_empty() || blurred { format!("Chapter {}", i + 1) } else { c.title.trim().to_string() }).collect();
            let (prev, next) = (at_now.checked_sub(1), (at_now + 1 < n).then_some(at_now + 1));
            let nav_w = 220.0_f32.min(w * 0.3);
            let navs = prev.is_some() as usize + next.is_some() as usize;
            let main_w = (w - navs as f32 * (nav_w + 8.0) - 10.0).clamp(160.0, 560.0);
            let (row, _) = ui.allocate_exact_size(vec2(w, 52.0), Sense::hover());
            let main = Rect::from_min_size(row.min, vec2(main_w, row.height()));
            let resp = ui.interact(main, Id::unique("vellum-col-main"), Sense::click());
            let p = ui.painter();
            p.rect_filled(main, 11.0, if resp.hovered() { rule() } else { LEATHER_2 });
            p.rect_stroke(main, 11.0, Stroke::new(1.0, if resp.hovered() || *open { t.accent.gamma_multiply(0.7) } else { rule_2() }), egui::StrokeKind::Inside);
            let pos = kit::text::mono(&ctx, &format!("Chapter {} of {} {}", at_now + 1, n, if *open { "\u{2039}" } else { "\u{203a}" }), 12.0, REGULAR, t.accent, 0.0, 0.0);
            let title = kit::text::clipped(&ctx, if story.title.is_empty() { "Untitled" } else { &story.title }, 15.0, SEMIBOLD, PARCHMENT, 1.3, main_w - 32.0 - pos.size().x - 12.0, 1);
            kit::text::put(p, pos2(main.left() + 16.0, main.center().y - title.size().y / 2.0), title.clone(), PARCHMENT, blurred);
            p.galley(pos2(main.left() + 16.0 + title.size().x + 12.0, main.center().y - pos.size().y / 2.0), pos, t.accent);
            if resp.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.on_hover_text("Every chapter").clicked() {
                *open = !*open;
            }
            // the one before and after, on the right
            let mut nx = row.right();
            for (which, at) in [("Next \u{203a}", next), ("\u{2039} Prev", prev)] {
                let Some(at) = at else { continue };
                let bw = nav_w.min(name_w(&ctx, &names[at]) + 30.0).max(96.0);
                let rect = Rect::from_min_max(pos2(nx - bw, row.top() + 4.0), pos2(nx, row.bottom() - 4.0));
                nx = rect.left() - 8.0;
                let resp = ui.interact(rect, Id::unique(("vellum-col-nav", which)), Sense::click());
                let p = ui.painter();
                p.rect_filled(rect, 10.0, if resp.hovered() { LEATHER_2 } else { LEATHER });
                p.rect_stroke(rect, 10.0, Stroke::new(1.0, if resp.hovered() { t.accent.gamma_multiply(0.7) } else { rule() }), egui::StrokeKind::Inside);
                let dir = kit::text::spaced(&ctx, &which.to_uppercase(), 9.5, SEMIBOLD, t.accent.gamma_multiply(0.85), 1.2, 0.8);
                let what = kit::text::clipped(&ctx, &names[at], 12.5, REGULAR, PARCHMENT, 1.3, rect.width() - 28.0, 1);
                let h = dir.size().y + 1.0 + what.size().y;
                let y = rect.center().y - h / 2.0;
                let (dx, wx) = if which.starts_with("Next") { (rect.right() - 14.0 - dir.size().x, rect.right() - 14.0 - what.size().x) } else { (rect.left() + 14.0, rect.left() + 14.0) };
                p.galley(pos2(dx, y), dir.clone(), t.accent);
                p.galley(pos2(wx, y + dir.size().y + 1.0), what, PARCHMENT);
                if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    *go_to = Some(at);
                }
            }
            // every chapter: go to one, or take one out
            if *open {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.set_max_width(main_w);
                    for (i, c) in story.chapters.iter().enumerate() {
                        let row = kit::tag_row(ui, &names[i], Some(&format!("{} words", commas(c.words))), i == at_now, removable, false);
                        if row.remove {
                            gone = Some(c.id);
                        } else if row.response.clicked() {
                            *go_to = Some(i);
                        }
                    }
                });
            }
        });
    }
    gone
}

/// The controls of a reader look: what `look` sets, with `shown` (the
/// look laid together) where it sets nothing. True when changed.
pub(crate) fn look_controls(ui: &mut Ui, t: &Tokens, look: &mut ReaderLook, shown: &ReaderLook, id: &str) -> bool {
    let mut changed = false;
    let row = |ui: &mut Ui, label: &str, set: bool| {
        kit::say(ui, &format!("{label}{}", if set { "" } else { "  (as above)" }), 12.0, SEMIBOLD, if set { t.text } else { t.muted });
    };
    let names: Vec<&str> = FONTS.iter().map(|f| f.1).collect();
    let mut font = FONTS.iter().position(|f| Some(f.0) == shown.font.as_deref()).unwrap_or(0);
    row(ui, "Typeface", look.font.is_some());
    if kit::select(ui, &format!("{id}-font"), &mut font, &names, 200.0) {
        look.font = Some(FONTS[font].0.to_string());
        changed = true;
    }
    let mut size = shown.font_size.unwrap_or(18.0);
    row(ui, &format!("Size {size:.0}"), look.font_size.is_some());
    if kit::slider(ui, &mut size, 14.0..=30.0, Some(240.0)).changed() {
        look.font_size = Some(size.round());
        changed = true;
    }
    let mut line = shown.line_height.unwrap_or(1.6);
    row(ui, &format!("Line height {line:.1}"), look.line_height.is_some());
    if kit::slider(ui, &mut line, 1.3..=2.2, Some(240.0)).changed() {
        look.line_height = Some((line * 10.0).round() / 10.0);
        changed = true;
    }
    let mut width = shown.width.unwrap_or(68) as f32;
    row(ui, &format!("Line width {width:.0} characters"), look.width.is_some());
    if kit::slider(ui, &mut width, 40.0..=110.0, Some(240.0)).changed() {
        look.width = Some(width.round() as u32);
        changed = true;
    }
    let names: Vec<&str> = THEMES.iter().map(|f| f.1).collect();
    let mut theme = THEMES.iter().position(|f| Some(f.0) == shown.theme.as_deref()).unwrap_or(0);
    row(ui, "Page", look.theme.is_some());
    if kit::segmented(ui, &format!("{id}-theme"), &mut theme, &names) {
        look.theme = Some(THEMES[theme].0.to_string());
        changed = true;
    }
    let mut justify = shown.justify.unwrap_or(false);
    if kit::checkbox(ui, &mut justify, "Justify").changed() {
        look.justify = Some(justify);
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(b: &Block) -> String {
        b.runs.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn the_servers_html_reads_into_blocks_of_runs() {
        let html = "<p>Plain <strong>bold</strong> and <em>it</em>.</p><div class=\"scene-break\" role=\"separator\">\u{2766}</div><h2>Head</h2><blockquote>Quoted &amp; kept</blockquote><p style=\"text-align:center\"><span style=\"color:#f4a9c9\">pink</span><br>next</p><ul><li>one</li><li>two</li></ul>";
        let blocks = blocks_of(html);
        let kinds: Vec<BlockKind> = blocks.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [BlockKind::Para, BlockKind::Break, BlockKind::Heading(2), BlockKind::Quote, BlockKind::Para, BlockKind::Item, BlockKind::Item]);
        assert_eq!(texts(&blocks[0]), "Plain bold and it.");
        assert!(blocks[0].runs[1].bold && !blocks[0].runs[0].bold);
        assert!(blocks[0].runs[3].italic);
        assert_eq!(texts(&blocks[3]), "Quoted & kept");
        assert!(blocks[4].centre);
        assert_eq!(blocks[4].runs[0].colour, Some(Color32::from_rgb(0xf4, 0xa9, 0xc9)));
        assert_eq!(texts(&blocks[4]), "pink\nnext");
        assert_eq!(texts(&blocks[6]), "two");
    }

    #[test]
    fn loose_text_and_entities() {
        let blocks = blocks_of("bare text &lt;here&gt; &#8212; &#x2014;");
        assert_eq!(blocks.len(), 1);
        assert_eq!(texts(&blocks[0]), "bare text <here> \u{2014} \u{2014}");
        assert!(blocks_of("<p>   </p>").is_empty());
    }

    #[test]
    fn the_looks_lay_together() {
        let everywhere = ReaderLook { font_size: Some(20.0), ..Default::default() };
        let author = ReaderLook { theme: Some("ink".into()), ..Default::default() };
        let story = ReaderLook { font_size: Some(24.0), ..Default::default() };
        let l = resolved(&everywhere, &author, &story);
        assert_eq!((l.font_size, l.theme.as_deref(), l.width), (Some(24.0), Some("ink"), Some(68)));
    }
}
