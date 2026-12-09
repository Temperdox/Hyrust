//! The booru's look, from the style sheet in `apps/booru/index.html`: its
//! own colours (nine themes), a monospace font, and its own pieces. The
//! booru is a different design from the management pages, so it has its
//! own tokens; the helpers under it (`paint`, `text`, `icon`) are shared.
//! Each piece names the CSS rule it copies.

// The app's booru view no longer draws with these (it uses the management
// pieces in its own palette); only the gallery (`--booru`) still shows them.
#![allow(dead_code)]

use std::sync::Arc;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Color32, Context, CursorIcon, Id, Rect, Response, Sense, Stroke, StrokeKind, TextureId, Ui, Vec2, pos2, vec2};

use super::paint::{self, corner, fade, lerp};
use super::text::{self, MONO_NORMAL};
use super::tokens::{Shade, brightness, hex, mix, rgba};

/// The booru's themes (`THEMES` in the page's script).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Terminal,
    Neon,
    Mocha,
    Gruvbox,
    Tokyo,
    Dracula,
    Nord,
    Amber,
    Matrix,
}

impl Theme {
    pub const ALL: [Theme; 9] = [Theme::Terminal, Theme::Neon, Theme::Mocha, Theme::Gruvbox, Theme::Tokyo, Theme::Dracula, Theme::Nord, Theme::Amber, Theme::Matrix];

    pub fn name(self) -> &'static str {
        match self {
            Theme::Terminal => "terminal",
            Theme::Neon => "neon",
            Theme::Mocha => "mocha",
            Theme::Gruvbox => "gruvbox",
            Theme::Tokyo => "tokyo",
            Theme::Dracula => "dracula",
            Theme::Nord => "nord",
            Theme::Amber => "amber",
            Theme::Matrix => "matrix",
        }
    }

    pub fn parse(name: &str) -> Option<Theme> {
        Theme::ALL.into_iter().find(|t| t.name() == name)
    }

    /// --bg, --bg2, --box, --box-soft, --fg, --dim, --faint, --accent,
    /// --g1, --g2, --g3.
    fn colours(self) -> [u32; 11] {
        match self {
            Theme::Terminal => [0x0a0e17, 0x0d1420, 0x26314a, 0x1a2334, 0xc6d2e2, 0x738095, 0x313c52, 0x4de1c1, 0x57e389, 0xe8cf5b, 0xf0685a],
            Theme::Neon => [0x0b0714, 0x120a1f, 0x34204a, 0x1c1230, 0xf0e9ff, 0x8575a3, 0x3a2a52, 0x33e6ff, 0x5dffa0, 0xc04dff, 0xff3d9a],
            Theme::Mocha => [0x1e1e2e, 0x181825, 0x45475a, 0x313244, 0xcdd6f4, 0x8287a0, 0x313244, 0xcba6f7, 0xa6e3a1, 0xf9e2af, 0xf38ba8],
            Theme::Gruvbox => [0x282828, 0x1d2021, 0x504945, 0x3c3836, 0xebdbb2, 0x9d8e7b, 0x3c3836, 0x8ec07c, 0xb8bb26, 0xfabd2f, 0xf95b43],
            Theme::Tokyo => [0x1a1b26, 0x16161e, 0x2f334d, 0x24283b, 0xc0caf5, 0x7a83ae, 0x24283b, 0x7aa2f7, 0x9ece6a, 0xe0af68, 0xf7768e],
            Theme::Dracula => [0x282a36, 0x21222c, 0x44475a, 0x343746, 0xf8f8f2, 0x8692b7, 0x343746, 0xbd93f9, 0x50fa7b, 0xf1fa8c, 0xff5555],
            Theme::Nord => [0x2e3440, 0x272c36, 0x434c5e, 0x3b4252, 0xe5e9f0, 0x969ead, 0x3b4252, 0x88c0d0, 0xa3be8c, 0xebcb8b, 0xcb8d95],
            Theme::Amber => [0x0c0802, 0x141006, 0x40311a, 0x251c0e, 0xf6e7cb, 0xa08a66, 0x40311a, 0xffb642, 0x9be36b, 0x6bc7ff, 0xff6257],
            Theme::Matrix => [0x020803, 0x06120a, 0x1d3a2a, 0x0f2418, 0xdcf5e4, 0x7d9c8a, 0x1d3a2a, 0x4dff88, 0x4dd8ff, 0xffd25c, 0xff6b7a],
        }
    }
}

/// Every colour the booru's style sheet names, for one theme.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub theme: Theme,
    pub bg: Color32,
    pub bg2: Color32,
    pub box_: Color32,
    pub box_soft: Color32,
    pub fg: Color32,
    pub dim: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub g1: Color32,
    pub g2: Color32,
    pub g3: Color32,
    /// `--ink`: the ground under everything, the theme's `bg` darkened.
    pub ink: Color32,
    /// `--line`, `--line-soft`: lines that carry the accent.
    pub line: Color32,
    pub line_soft: Color32,
    /// Tags keep these colours in every theme.
    pub t_general: Color32,
    pub t_creator: Color32,
    pub t_character: Color32,
    pub t_series: Color32,
    pub t_meta: Color32,
}

impl Look {
    pub fn new(theme: Theme) -> Self {
        let c = theme.colours().map(hex);
        let [bg, bg2, box_, box_soft, fg, dim, faint, accent, g1, g2, g3] = c;
        Self {
            theme,
            bg,
            bg2,
            box_,
            box_soft,
            fg,
            dim,
            faint,
            accent,
            g1,
            g2,
            g3,
            ink: mix(bg, 0.62, Color32::BLACK),
            line: mix(accent, 0.34, box_),
            line_soft: mix(accent, 0.18, box_soft),
            t_general: hex(0xc6d2e2),
            t_creator: hex(0xf0685a),
            t_character: hex(0x57e389),
            t_series: hex(0xe8cf5b),
            t_meta: hex(0x4de1c1),
        }
    }

    /// Make this the booru's look.
    pub fn apply(self, ctx: &Context) {
        ctx.data_mut(|d| d.insert_temp(Id::unique("hyrust_booru_look"), Arc::new(self)));
    }

    /// `--rain`: the four theme colours left to right, at `x` from 0 to 1.
    pub fn rain(&self, x: f32) -> Color32 {
        let stops = [self.accent, self.g1, self.g2, self.g3];
        let x = x.clamp(0.0, 1.0) * 3.0;
        let i = (x.floor() as usize).min(2);
        lerp(stops[i], stops[i + 1], x - i as f32)
    }

    /// The gradient a filled button and the open page's link carry:
    /// the accent to the accent pushed towards the warm colour.
    pub fn fill(&self) -> (Color32, Color32) {
        (self.accent, mix(self.accent, 0.45, self.g3))
    }
}

/// The booru's look in use (the first theme until [`Look::apply`] runs).
pub fn look(ctx: &Context) -> Arc<Look> {
    ctx.data(|d| d.get_temp::<Arc<Look>>(Id::unique("hyrust_booru_look"))).unwrap_or_else(|| Arc::new(Look::new(Theme::default())))
}

/// What kind of thing a tag names; it sets the tag's colour (`.k-creator`
/// and the rest).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TagKind {
    #[default]
    General,
    Creator,
    Character,
    Series,
    Meta,
}

impl TagKind {
    pub fn color(self, l: &Look) -> Color32 {
        match self {
            TagKind::General => l.t_general,
            TagKind::Creator => l.t_creator,
            TagKind::Character => l.t_character,
            TagKind::Series => l.t_series,
            TagKind::Meta => l.t_meta,
        }
    }
}

// ---------------------------------------------------------------- top bar

/// `--top`: the bar's height.
pub const TOP_H: f32 = 50.0;

/// `#top`'s ground: the accent's tint at the left, the warm colour's at
/// the right, with the 2px rainbow line under it (`#top::after`).
pub fn top_ground(ui: &Ui, rect: Rect) {
    let l = look(ui.ctx());
    let (a, b, c) = (mix(l.accent, 0.12, l.bg2), mix(l.bg2, 0.92, l.ink), mix(l.g3, 0.09, l.bg2));
    // linear-gradient(90deg, a, b 38%, c)
    paint::gradient_by(ui.painter(), rect, 0.0, |p| {
        let x = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        if x < 0.38 { lerp(a, b, x / 0.38) } else { lerp(b, c, (x - 0.38) / 0.62) }
    });
    rain(ui, Rect::from_min_size(rect.left_bottom(), vec2(rect.width(), 2.0)));
}

/// The page's ground (`body`): the darkened `bg` with three faint glows
/// of the theme's colours, from the top right, bottom left and bottom.
pub fn ground(ui: &Ui, rect: Rect) {
    let l = look(ui.ctx());
    // radial-gradient(<rx> <ry> at <x%> <y%>, colour at <share>, transparent <end>)
    let glows = [
        (vec2(700.0, 420.0), vec2(0.48, 1.18), l.g2, 0.07, 0.60),
        (vec2(900.0, 520.0), vec2(-0.06, 1.08), l.g3, 0.10, 0.60),
        (vec2(1100.0, 560.0), vec2(1.00, -0.08), l.accent, 0.13, 0.62),
    ];
    let colour = |p: egui::Pos2| {
        let mut c = l.ink;
        for (radii, at, tint, share, end) in glows {
            let centre = rect.min + vec2(at.x * rect.width(), at.y * rect.height());
            let d = ((p.x - centre.x) / radii.x).hypot((p.y - centre.y) / radii.y) / end;
            if d < 1.0 {
                c = mix(tint, share * (1.0 - d), c);
            }
        }
        c
    };
    // a coarse mesh: the glows are far too soft to show its triangles
    const STEP: f32 = 40.0;
    let (nx, ny) = ((rect.width() / STEP).ceil().max(1.0) as u32, (rect.height() / STEP).ceil().max(1.0) as u32);
    let mut mesh = egui::Mesh::default();
    for j in 0..=ny {
        for i in 0..=nx {
            let p = pos2(rect.left() + rect.width() * i as f32 / nx as f32, rect.top() + rect.height() * j as f32 / ny as f32);
            mesh.colored_vertex(p, colour(p));
        }
    }
    for j in 0..ny {
        for i in 0..nx {
            let a = j * (nx + 1) + i;
            mesh.add_triangle(a, a + 1, a + nx + 1);
            mesh.add_triangle(a + 1, a + nx + 2, a + nx + 1);
        }
    }
    ui.painter().add(mesh);
}

/// `#side`'s ground: no line at its edge; it deepens from the right edge
/// to the left.
pub fn side_ground(ui: &Ui, rect: Rect) {
    let l = look(ui.ctx());
    let (a, b, c) = (mix(l.accent, 0.13, l.bg2), l.bg2, mix(l.bg2, 0.55, l.ink));
    // linear-gradient(to left, a, b 58%, c)
    paint::gradient_by(ui.painter(), rect, 0.0, |p| {
        let x = ((rect.right() - p.x) / rect.width()).clamp(0.0, 1.0);
        if x < 0.58 { lerp(a, b, x / 0.58) } else { lerp(b, c, (x - 0.58) / 0.42) }
    });
}

/// `--rain` filling a rectangle: the rainbow rule.
pub fn rain(ui: &Ui, rect: Rect) {
    let l = look(ui.ctx());
    paint::gradient_by(ui.painter(), rect, 0.0, |p| l.rain((p.x - rect.left()) / rect.width()));
}

/// `.tbrand`: the name, bold, widely spaced, in the rainbow, with its dot
/// in the warm colour.
pub fn brand(ui: &mut Ui, name: &str) -> Response {
    let l = look(ui.ctx());
    // 15px bold, letter-spacing 0.14em; background-clip: text
    let spacing = 0.14 * 15.0;
    let mut job = LayoutJob::default();
    let count = name.chars().count().max(1) as f32;
    for (i, ch) in name.chars().enumerate() {
        // each letter takes the rainbow's colour at its middle
        let format = TextFormat { font_id: text::mono_font(15.0, true), line_height: Some(text::mono_line(15.0)), color: l.rain((i as f32 + 0.5) / (count + 1.0)), extra_letter_spacing: spacing, ..TextFormat::default() };
        job.append(&ch.to_string(), 0.0, format);
    }
    job.append("\u{b7}", 0.0, TextFormat { font_id: text::mono_font(15.0, true), line_height: Some(text::mono_line(15.0)), color: l.g3, extra_letter_spacing: spacing, ..TextFormat::default() });
    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
    let (rect, response) = ui.allocate_exact_size(
        // the last letter has its spacing after it too
        galley.size() + vec2(spacing, 0.0), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    ui.painter().galley(rect.min, galley, Color32::WHITE);
    response
}

/// `#top .nav a`: a page's link in the top bar. The open page's is filled
/// with the theme's gradient; `count` is its small pill (`.n`).
pub fn nav_link(ui: &mut Ui, label: &str, count: Option<&str>, current: bool) -> Response {
    let l = look(ui.ctx());
    // 13px, padding 6px 11px, 8px before the count
    let weight = if current { 700.0 } else { 600.0 };
    let g = text::mono(ui.ctx(), label, 13.0, weight, Color32::PLACEHOLDER, MONO_NORMAL, 0.0);
    let n = count.map(|c| text::mono(ui.ctx(), c, 10.5, 400.0, Color32::PLACEHOLDER, MONO_NORMAL, 0.0));
    let n_size = n.as_ref().map_or(Vec2::ZERO, |n| n.size() + vec2(14.0, 2.0));
    let width = g.size().x + 22.0 + if n.is_some() { 8.0 + n_size.x } else { 0.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(width, g.size().y.max(n_size.y) + 12.0), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let painter = ui.painter();
    let ink = if current {
        let (from, to) = l.fill();
        paint::gradient(painter, rect, 10.0, 135.0, from, to);
        l.ink
    } else if response.hovered() {
        painter.rect_filled(rect, corner(10.0), mix(l.accent, 0.12, Color32::TRANSPARENT));
        l.fg
    } else {
        mix(l.fg, 0.72, l.accent)
    };
    let mid = rect.center().y;
    let gw = g.size().x;
    painter.galley(pos2(rect.left() + 11.0, mid - g.size().y / 2.0), g, ink);
    if let Some(n) = n {
        let pill = Rect::from_min_size(pos2(rect.left() + 11.0 + gw + 8.0, mid - n_size.y / 2.0), n_size);
        let (fill, n_ink) = if current { (mix(l.ink, 0.16, Color32::TRANSPARENT), l.ink) } else { (mix(l.g2, 0.14, Color32::TRANSPARENT), l.g2) };
        painter.rect_filled(pill, corner(n_size.y / 2.0), fill);
        painter.galley(pill.min + vec2(7.0, 1.0), n, n_ink);
    }
    response
}

/// `.tb`: a button in the top bar, 32px high, outlined in the accent;
/// `primary` (`.tb.pri`) is filled from the accent to the first colour.
pub fn top_button(ui: &mut Ui, label: &str, primary: bool) -> Response {
    let l = look(ui.ctx());
    // 12.5px bold, padding 0 14px, radius 9
    let g = text::mono(ui.ctx(), label, 12.5, 700.0, Color32::PLACEHOLDER, MONO_NORMAL, 0.0);
    let (rect, response) = ui.allocate_exact_size(vec2(g.size().x + 28.0, 32.0), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let h = fade(ui.ctx(), response.id.with("hover"), response.hovered(), paint::QUICK);
    let painter = ui.painter();
    if response.has_focus() {
        // outline: 2px solid accent, 2px away
        painter.rect_stroke(rect.expand(2.0), corner(11.0), Stroke::new(2.0, l.accent), StrokeKind::Outside);
    }
    let ink = if primary {
        // hover: filter brightness(1.1)
        let k = 1.0 + 0.1 * h;
        paint::gradient(painter, rect, 9.0, 135.0, brightness(l.accent, k), brightness(l.g1, k));
        l.ink
    } else {
        painter.rect(rect, corner(9.0), mix(l.accent, 0.09 + 0.11 * h, Color32::TRANSPARENT), Stroke::new(1.0, l.accent), StrokeKind::Inside);
        l.accent
    };
    painter.galley(rect.center() - g.size() / 2.0, g, ink);
    response
}

// ---------------------------------------------------------------- buttons

/// How a booru button is filled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fill {
    /// `button.b`: the theme's gradient.
    #[default]
    Theme,
    /// `.on`: something cast or kept (a vote, a favourite): the warm end.
    On,
    /// `.danger`.
    Danger,
    /// `.quiet`: a dialog's second choice, flat.
    Quiet,
}

/// `button.b`: the booru's button, 12px bold on a gradient, 8px corners.
/// `large` is a dialog's (`.dlg .acts button.b`): 13px, more padding.
pub fn button(ui: &mut Ui, label: &str, fill: Fill, large: bool, enabled: bool) -> Response {
    let l = look(ui.ctx());
    let (size, pad, radius) = if large { (13.0, vec2(18.0, 9.0), 10.0) } else { (12.0, vec2(13.0, 7.0), 8.0) };
    let g = text::mono(ui.ctx(), label, size, 700.0, Color32::PLACEHOLDER, MONO_NORMAL, 0.0);
    // padding inside a 1px border
    let (mut rect, response) = ui.allocate_exact_size(g.size() + (pad + Vec2::splat(1.0)) * 2.0, if enabled { Sense::click() } else { Sense::hover() });
    let hovered = enabled && response.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if enabled && response.is_pointer_button_down_on() {
        // :active: translateY(1px)
        rect = rect.translate(vec2(0.0, 1.0));
    }
    let h = fade(ui.ctx(), response.id.with("hover"), hovered, paint::QUICK);
    // disabled: opacity 0.45 over the ground
    let dim = |c: Color32| if enabled { c } else { c.gamma_multiply(0.45) };
    let painter = ui.painter();
    if response.has_focus() {
        painter.rect_stroke(rect.expand(2.0), corner(radius + 2.0), Stroke::new(2.0, l.accent), StrokeKind::Outside);
    }
    // hover: filter brightness(1.12) (the small rise in saturation is left out)
    let k = 1.0 + 0.12 * h;
    let ink = match fill {
        Fill::Quiet => {
            painter.rect_filled(rect, corner(radius), dim(mix(l.fg, 0.10 + 0.08 * h, l.bg2)));
            l.fg
        }
        other => {
            let (from, to) = match other {
                Fill::On => (l.g2, l.g3),
                Fill::Danger => (l.g3, mix(l.g3, 0.55, l.g2)),
                _ => l.fill(),
            };
            paint::gradient(painter, rect, radius, 135.0, dim(brightness(from, k)), dim(brightness(to, k)));
            l.ink
        }
    };
    painter.galley(rect.center() - g.size() / 2.0, g, dim(ink));
    response
}

/// `.tool`: a small outlined button in the sidebar, 11.5px. `on` (or the
/// pointer over it) turns its line and text to the accent.
pub fn tool(ui: &mut Ui, label: &str, on: bool) -> Response {
    let l = look(ui.ctx());
    // padding 5px 9px inside a 1px border, radius 7
    let g = text::mono(ui.ctx(), label, 11.5, 400.0, Color32::PLACEHOLDER, MONO_NORMAL, 0.0);
    let (rect, response) = ui.allocate_exact_size(g.size() + vec2(20.0, 12.0), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let lit = on || response.hovered();
    let painter = ui.painter();
    painter.rect(rect, corner(7.0), l.ink, Stroke::new(1.0, if lit { l.accent } else { l.line }), StrokeKind::Inside);
    painter.galley(rect.center() - g.size() / 2.0, g, if lit { l.accent } else { l.fg });
    response
}

/// `.sw`: a switch, 38 by 20, its knob sliding over 150ms.
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    let l = look(ui.ctx());
    let (rect, mut response) = ui.allocate_exact_size(vec2(38.0, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let k = fade(ui.ctx(), response.id.with("on"), *on, 0.15);
    let painter = ui.painter();
    painter.rect_filled(rect, corner(10.0), lerp(l.box_, mix(l.accent, 0.40, l.box_), k));
    // the knob: 14px, 3px in, from left 3 to left 21
    painter.circle_filled(pos2(rect.left() + 10.0 + 18.0 * k, rect.center().y), 7.0, lerp(l.dim, l.accent, k));
    response
}

/// `.seg`: a row of choices in one outlined box; the chosen one is filled
/// with the accent. Gives true when the choice changed.
pub fn segmented(ui: &mut Ui, id_salt: &str, chosen: &mut usize, labels: &[&str]) -> bool {
    segmented_sized(ui, id_salt, chosen, labels, None)
}

/// [`segmented`] at a height of the caller's, to sit level with the
/// buttons beside it in the top bar.
pub fn segmented_sized(ui: &mut Ui, id_salt: &str, chosen: &mut usize, labels: &[&str], tall: Option<f32>) -> bool {
    let l = look(ui.ctx());
    // 12px, padding 5px 9px, in a 1px border, radius 7
    let galleys: Vec<_> = labels.iter().enumerate().map(|(i, s)| text::mono(ui.ctx(), s, 12.0, if i == *chosen { 700.0 } else { 400.0 }, Color32::PLACEHOLDER, MONO_NORMAL, 0.0)).collect();
    let height = tall.unwrap_or(galleys.iter().map(|g| g.size().y).fold(0.0, f32::max) + 12.0);
    let width: f32 = galleys.iter().map(|g| g.size().x + 18.0).sum::<f32>() + 2.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(rect, corner(7.0), l.ink, Stroke::new(1.0, l.box_), StrokeKind::Inside);
    let mut x = rect.left() + 1.0;
    let mut changed = false;
    let last = galleys.len().saturating_sub(1);
    for (i, g) in galleys.into_iter().enumerate() {
        let part = Rect::from_min_size(pos2(x, rect.top() + 1.0), vec2(g.size().x + 18.0, height - 2.0));
        let r = ui.interact(part, ui.scope_id().with((id_salt, i)), Sense::click());
        if r.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if r.clicked() && *chosen != i {
            *chosen = i;
            changed = true;
        }
        let ink = if i == *chosen {
            // the box clips its children: only the ends are rounded
            let radii = [if i == 0 { 6.0 } else { 0.0 }, if i == last { 6.0 } else { 0.0 }, if i == last { 6.0 } else { 0.0 }, if i == 0 { 6.0 } else { 0.0 }];
            paint::gradient_corners(&painter, part, radii, |_| l.accent);
            l.bg
        } else if r.hovered() {
            l.accent
        } else {
            l.fg
        };
        painter.galley(part.center() - g.size() / 2.0, g, ink);
        x += part.width();
    }
    changed
}

/// `.sform`: the search box: the ground's colour inside a line that turns
/// to the accent, with a ring, while typing in it. Gives the field's
/// response; `lost_focus` with Enter pressed is a search.
pub fn search(ui: &mut Ui, id_salt: &str, query: &mut String, hint: &str) -> Response {
    let l = look(ui.ctx());
    let id = ui.scope_id().with(id_salt);
    let focused = ui.memory(|m| m.has_focus(id));
    // input: 13px, padding 9px 10px; the box has a 1px border
    let height = text::mono_line(13.0) + 18.0 + 2.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter();
    if focused {
        painter.add(paint::ring_shape(rect, 7.0, 3.0, mix(l.accent, 0.22, Color32::TRANSPARENT)));
    }
    painter.rect(rect, corner(7.0), l.ink, Stroke::new(1.0, if focused { l.accent } else { l.line }), StrokeKind::Inside);
    let inner = Rect::from_min_max(rect.min + vec2(11.0, 1.0), rect.max - vec2(11.0, 1.0));
    let mut field = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    field.visuals_mut().selection.bg_fill = mix(l.accent, 0.30, l.ink);
    field.visuals_mut().override_text_color = Some(l.fg);
    field.visuals_mut().weak_text_color = Some(l.dim);
    field.add_sized(
        inner.size(),
        egui::TextEdit::singleline(query).id(id).frame(egui::Frame::NONE).font(text::mono_font(13.0, false)).hint_text(egui::RichText::new(hint).font(text::mono_font(13.0, false)).color(l.dim)).align(egui::Align2::LEFT_CENTER),
    )
}

// ---------------------------------------------------------------- sidebar

/// `.side-h`: a heading in the sidebar with a rule under it and an
/// optional count at its right. `warm` is the tag list's (`#side-tags-h`).
pub fn side_head(ui: &mut Ui, title: &str, count: Option<&str>, warm: bool) -> Response {
    let l = look(ui.ctx());
    // 15px bold, padding-bottom 6px, a 1px rule, margin-bottom 10px
    let g = text::mono(ui.ctx(), title, 15.0, 700.0, Color32::PLACEHOLDER, MONO_NORMAL, 0.0);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + 6.0 + 1.0 + 10.0), Sense::hover());
    let painter = ui.painter();
    let base = rect.top() + g.size().y;
    painter.galley(rect.min, g, if warm { l.g2 } else { l.accent });
    if let Some(count) = count {
        // 11px bold, on the heading's baseline
        let c = text::mono(ui.ctx(), count, 11.0, 700.0, Color32::PLACEHOLDER, MONO_NORMAL, 0.0);
        painter.galley(pos2(rect.right() - c.size().x, base - c.size().y - 1.0), c, l.g1);
    }
    let y = base + 6.5;
    painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0, l.line));
    response
}

/// `.tag`: a tag as a line of the sidebar, in its kind's colour with its
/// count after it; underlined under the pointer.
pub fn tag_line(ui: &mut Ui, tag: &str, count: Option<&str>, kind: TagKind) -> Response {
    let l = look(ui.ctx());
    let ink = kind.color(&l);
    // 12.5px, padding 2px 0; the count 10px, 6px after
    let g = text::mono(ui.ctx(), tag, 12.5, 400.0, ink, MONO_NORMAL, 0.0);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + 4.0), Sense::click());
    let painter = ui.painter().with_clip_rect(rect);
    let at = rect.min + vec2(0.0, 2.0);
    let (w, h) = (g.size().x, g.size().y);
    painter.galley(at, g, ink);
    let mut end = at.x + w;
    if let Some(count) = count {
        let c = text::mono(ui.ctx(), count, 10.0, 400.0, l.dim, MONO_NORMAL, 0.0);
        // on the tag's baseline
        painter.galley(pos2(end + 6.0, at.y + h - c.size().y - 1.0), Arc::clone(&c), l.dim);
        end += 6.0 + c.size().x;
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        let y = at.y + h - 1.5;
        painter.line_segment([pos2(at.x, y), pos2(end, y)], Stroke::new(1.0, ink));
    }
    response
}

// ------------------------------------------------------------------ posts

/// `.cell`: a post in the grid: a square with 10px corners that the
/// picture covers (cropped to fill, never stretched). Under the pointer
/// it takes the accent's line and glow. `badge` is the format or length
/// at its bottom left (`.badge`).
pub fn cell(ui: &mut Ui, size: f32, picture: Option<(TextureId, Vec2)>, badge: Option<&str>) -> Response {
    let l = look(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if !ui.is_rect_visible(rect.expand(30.0)) {
        return response;
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let painter = ui.painter();
    if response.hovered() {
        // box-shadow: 0 0 0 1px accent, 0 6px 22px accent at 22%
        paint::shadow(painter, rect, 10.0, Shade { y: 6.0, blur: 22.0, color: mix(l.accent, 0.22, Color32::TRANSPARENT) });
        painter.add(paint::ring_shape(rect, 10.0, 1.0, l.accent));
    }
    painter.rect_filled(rect, corner(10.0), l.box_soft);
    let inner = rect.shrink(1.0);
    if let Some((texture, pixels)) = picture.filter(|(_, p)| p.x > 0.0 && p.y > 0.0) {
        // object-fit: cover: the middle of the picture, cropped square
        let (u, v) = if pixels.x > pixels.y { (pixels.y / pixels.x, 1.0) } else { (1.0, pixels.x / pixels.y) };
        let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(u, v));
        painter.add(egui::epaint::RectShape::filled(inner, corner(9.0), Color32::WHITE).with_texture(texture, uv));
    }
    painter.rect_stroke(rect, corner(10.0), Stroke::new(1.0, if response.hovered() { l.accent } else { l.line_soft }), StrokeKind::Inside);
    if let Some(badge) = badge {
        // 10.5px bold, letter-spacing 0.04em, line-height 1.35, padding 2px 6px, 6px in
        let g = text::mono(ui.ctx(), badge, 10.5, 700.0, l.fg, 1.35, 0.04 * 10.5);
        let size = g.size() + vec2(14.0, 6.0);
        let at = Rect::from_min_size(pos2(inner.left() + 6.0, inner.bottom() - 6.0 - size.y), size);
        painter.rect(at, corner(5.0), mix(l.bg2, 0.86, Color32::TRANSPARENT), Stroke::new(1.0, l.box_), StrokeKind::Inside);
        painter.galley(at.min + vec2(7.0, 3.0), g, l.fg);
    }
    response
}

// ----------------------------------------------------------------- footer

/// Whether the page is following the library (`.sync`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sync {
    Live,
    /// Connecting: the dot pulses.
    Waiting,
    Lost,
}

/// `.sync`: a glowing dot and a word, 11px bold.
pub fn sync(ui: &mut Ui, label: &str, state: Sync) -> Response {
    let l = look(ui.ctx());
    let ink = match state {
        Sync::Live => l.g1,
        Sync::Waiting => l.g2,
        Sync::Lost => l.g3,
    };
    let g = text::mono(ui.ctx(), label, 11.0, 700.0, ink, MONO_NORMAL, 0.0);
    let (rect, response) = ui.allocate_exact_size(vec2(8.0 + 7.0 + g.size().x, g.size().y.max(8.0)), Sense::hover());
    let mut dot = ink;
    if state == Sync::Waiting {
        // syncWait: down to 30% and back every 1.1s
        let phase = (ui.input(|i| i.time) / 1.1).fract() as f32;
        let k = paint::bezier([0.42, 0.0, 0.58, 1.0], 1.0 - (2.0 * phase - 1.0).abs());
        dot = ink.gamma_multiply(1.0 - 0.7 * k);
        ui.ctx().request_repaint();
    }
    let centre = pos2(rect.left() + 4.0, rect.center().y);
    let painter = ui.painter();
    // box-shadow: 0 0 8px currentColor
    paint::shadow(painter, Rect::from_center_size(centre, Vec2::splat(8.0)), 4.0, Shade { y: 0.0, blur: 8.0, color: dot });
    painter.circle_filled(centre, 4.0, dot);
    painter.galley(pos2(rect.left() + 15.0, rect.center().y - g.size().y / 2.0), g, ink);
    response
}

/// `.status`'s text: 11px in the dim colour, or one of the theme's.
pub fn status_text(ui: &mut Ui, text_: &str, color: Color32) -> Response {
    let g = text::mono(ui.ctx(), text_, 11.0, 400.0, color, MONO_NORMAL, 0.0);
    let (rect, response) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(rect.min, g, color);
    response
}

/// The veil a booru dialog lies on: the ground at 72%.
pub fn veil(l: &Look) -> Color32 {
    mix(l.ink, 0.72, Color32::TRANSPARENT)
}

/// The shadow under the booru's menus and dialogs.
pub fn pop_shadow() -> Shade {
    Shade { y: 14.0, blur: 40.0, color: rgba(0, 0, 0, 0.5) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn themes_are_named_as_the_page_names_them() {
        for t in Theme::ALL {
            assert_eq!(Theme::parse(t.name()), Some(t));
        }
        assert_eq!(Theme::parse("nope"), None);
    }

    #[test]
    fn the_rainbow_runs_through_the_four_colours() {
        let l = Look::new(Theme::Terminal);
        assert_eq!(l.rain(0.0), l.accent);
        assert_eq!(l.rain(1.0), l.g3);
        assert_eq!(l.rain(1.0 / 3.0), l.g1);
    }
}
