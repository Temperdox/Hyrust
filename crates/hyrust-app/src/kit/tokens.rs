//! Theme tokens: the custom properties at the top of `apps/web/src/styles.css`.

use std::sync::Arc;

use eframe::egui::{self, Color32, Context, Id};

/// Dark is the app's default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    Light,
    #[default]
    Dark,
}

/// The accent pairs (`data-theme` in the web app). Rose is the default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Accent {
    #[default]
    Rose,
    Ocean,
    Forest,
    Grape,
    Ember,
    Slate,
}

impl Accent {
    pub const ALL: [Accent; 6] = [Accent::Rose, Accent::Ocean, Accent::Forest, Accent::Grape, Accent::Ember, Accent::Slate];

    pub fn name(self) -> &'static str {
        match self {
            Accent::Rose => "rose",
            Accent::Ocean => "ocean",
            Accent::Forest => "forest",
            Accent::Grape => "grape",
            Accent::Ember => "ember",
            Accent::Slate => "slate",
        }
    }

    pub fn parse(s: &str) -> Option<Accent> {
        Accent::ALL.into_iter().find(|a| a.name() == s)
    }

    /// `--accent` and `--accent-2`.
    fn pair(self) -> (Color32, Color32) {
        match self {
            Accent::Rose => (hex(0xff4f93), hex(0xff8a5c)),
            Accent::Ocean => (hex(0x2f80ed), hex(0x22c1c3)),
            Accent::Forest => (hex(0x2fa36b), hex(0xa3d75c)),
            Accent::Grape => (hex(0x7c4dff), hex(0xe040fb)),
            Accent::Ember => (hex(0xff5a3c), hex(0xffb347)),
            Accent::Slate => (hex(0x5b6b8c), hex(0x9aa9c2)),
        }
    }
}

/// Which of the app's two views the colours are for. The pieces are the
/// same in both; the colours say which one is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Palette {
    /// The management view: the web app's colours.
    #[default]
    Hyrust,
    /// The booru: plum-tinted grounds and a dusty pink accent.
    Booru,
}

/// A CSS `box-shadow` layer: offset y, blur radius, colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shade {
    pub y: f32,
    pub blur: f32,
    pub color: Color32,
}

/// Every colour and measure the pieces draw with. Names follow the CSS
/// custom properties (`--card-soft` is `card_soft`).
#[derive(Clone, Debug, PartialEq)]
pub struct Tokens {
    pub palette: Palette,
    pub mode: Mode,
    pub accent_name: Accent,
    pub canvas: Color32,
    pub card: Color32,
    pub card_soft: Color32,
    pub card_hover: Color32,
    pub line: Color32,
    pub line_strong: Color32,
    pub text: Color32,
    pub text_soft: Color32,
    pub muted: Color32,
    pub rail: Color32,
    pub rail_text: Color32,
    pub primary_bg: Color32,
    pub primary_fg: Color32,
    pub viewer_bg: Color32,
    pub cell: Color32,
    pub cell_inbox: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub accent: Color32,
    pub accent_2: Color32,
    /// `color-mix(in srgb, accent 14%, card)`.
    pub accent_soft: Color32,
    /// `color-mix(in srgb, accent 30%, transparent)`: focus rings.
    pub accent_ring: Color32,
    /// The two stops of `--accent-grad`, at 135 degrees.
    pub grad: (Color32, Color32),
    /// `--shadow`: under cards.
    pub shadow: [Shade; 2],
    /// `--shadow-pop`: under menus and dropdown lists.
    pub shadow_pop: Shade,
    pub ns_none: Color32,
    pub ns_creator: Color32,
    pub ns_character: Color32,
    pub ns_series: Color32,
    pub ns_species: Color32,
    pub ns_meta: Color32,
    pub ns_rating: Color32,
    pub ns_source: Color32,
    pub ns_system: Color32,
    pub ns_other: Color32,
}

/// One palette for every state: blue is working, green is good, orange is
/// paused, red is dead, violet is a failed check. The same in both modes.
pub const STATE_CHECKING: Color32 = hex(0x2f80ed);
pub const STATE_GOOD: Color32 = hex(0x2fa36b);
pub const STATE_PAUSED: Color32 = hex(0xf08c00);
pub const STATE_DEAD: Color32 = hex(0xe03131);
pub const STATE_FAILED: Color32 = hex(0x845ef7);

/// `--radius` and `--radius-sm`.
pub const RADIUS: f32 = 18.0;
pub const RADIUS_SM: f32 = 12.0;
/// `--control-h`: the height of every button, field and dropdown.
pub const CONTROL_H: f32 = 30.0;

pub const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// `rgba(r, g, b, a)`.
impl Tokens {
    /// For text on the accent gradient: white, the muted too.
    pub fn on_gradient(&self) -> Tokens {
        Tokens { text: Color32::WHITE, muted: Color32::WHITE, text_soft: Color32::WHITE, ..self.clone() }
    }
}

pub fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, (a * 255.0).round() as u8)
}

/// `color-mix(in srgb, a <share>, b)`, `share` from 0 to 1. Mixing with
/// `Color32::TRANSPARENT` gives `a` at that opacity, as in CSS.
pub fn mix(a: Color32, share: f32, b: Color32) -> Color32 {
    // Color32 is premultiplied, which is the space CSS mixes in.
    let (a, b) = (a.to_array(), b.to_array());
    let ch = |i: usize| (a[i] as f32 * share + b[i] as f32 * (1.0 - share)).round() as u8;
    Color32::from_rgba_premultiplied(ch(0), ch(1), ch(2), ch(3))
}

/// CSS `filter: brightness(k)` on an opaque colour.
pub fn brightness(c: Color32, k: f32) -> Color32 {
    let ch = |v: u8| (v as f32 * k).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_premultiplied(ch(c.r()), ch(c.g()), ch(c.b()), c.a())
}

impl Tokens {
    /// The mark of a selected element (a picked file, row, tag or option):
    /// a pastel light blue in every palette, so that it is told at a
    /// glance from the accent's reds and oranges, which buttons and tabs
    /// keep (the owner, 2026-12-08).
    pub fn select(&self) -> Color32 {
        match self.mode {
            Mode::Dark => hex(0x8fd0ff),
            Mode::Light => hex(0x5fb0f2),
        }
    }

    /// The ground of a selected row: `select` at 16% over the card.
    pub fn select_soft(&self) -> Color32 {
        mix(self.select(), 0.16, self.card)
    }

    /// The ring around a selected cell.
    pub fn select_ring(&self) -> Color32 {
        mix(self.select(), 0.30, Color32::TRANSPARENT)
    }

    pub fn new(mode: Mode, accent_name: Accent) -> Self {
        let (accent, accent_2) = accent_name.pair();
        let black = Color32::BLACK;
        let grad = (mix(accent_2, 0.62, black), mix(accent, 0.66, black));
        match mode {
            Mode::Light => {
                let card = hex(0xffffff);
                Self {
                    palette: Palette::Hyrust,
                    mode,
                    accent_name,
                    canvas: hex(0xebe8e1),
                    card,
                    card_soft: hex(0xf2efe8),
                    card_hover: hex(0xe9e5dc),
                    line: hex(0xd8d3c8),
                    line_strong: hex(0xbdb6a8),
                    text: hex(0x16172b),
                    text_soft: hex(0x4c4e63),
                    muted: hex(0x7d7f92),
                    rail: hex(0x121327),
                    rail_text: hex(0x9a9cb3),
                    primary_bg: hex(0x121327),
                    primary_fg: hex(0xffffff),
                    viewer_bg: hex(0x121327),
                    cell: hex(0xf2efe8),
                    cell_inbox: hex(0xfbf4e4),
                    danger: hex(0xd6336c),
                    danger_soft: hex(0xffe3ec),
                    accent,
                    accent_2,
                    accent_soft: mix(accent, 0.14, card),
                    accent_ring: mix(accent, 0.30, Color32::TRANSPARENT),
                    grad,
                    shadow: [Shade { y: 1.0, blur: 2.0, color: rgba(20, 20, 40, 0.05) }, Shade { y: 10.0, blur: 30.0, color: rgba(20, 20, 40, 0.07) }],
                    shadow_pop: Shade { y: 12.0, blur: 40.0, color: rgba(20, 20, 40, 0.2) },
                    ns_none: hex(0x1864ab),
                    ns_creator: hex(0xd6336c),
                    ns_character: hex(0x2b8a3e),
                    ns_series: hex(0x6741d9),
                    ns_species: hex(0xd9480f),
                    ns_meta: hex(0x6b7280),
                    ns_rating: hex(0xb58500),
                    ns_source: hex(0x0b7285),
                    ns_system: hex(0xe67700),
                    ns_other: hex(0x862e9c),
                }
            }
            Mode::Dark => {
                let card = hex(0x1b1c26);
                Self {
                    palette: Palette::Hyrust,
                    mode,
                    accent_name,
                    canvas: hex(0x0f1016),
                    card,
                    card_soft: hex(0x252634),
                    card_hover: hex(0x30324a),
                    line: hex(0x363849),
                    line_strong: hex(0x4b4e66),
                    text: hex(0xf0f1f7),
                    text_soft: hex(0xc3c5d6),
                    muted: hex(0x9294ab),
                    rail: hex(0x07080d),
                    rail_text: hex(0x8e91a8),
                    primary_bg: hex(0xf0f1f7),
                    primary_fg: hex(0x0f1016),
                    viewer_bg: hex(0x000000),
                    cell: hex(0x252634),
                    cell_inbox: hex(0x2c2a3f),
                    danger: hex(0xff6b8a),
                    danger_soft: rgba(255, 107, 138, 0.16),
                    accent,
                    accent_2,
                    accent_soft: mix(accent, 0.14, card),
                    accent_ring: mix(accent, 0.30, Color32::TRANSPARENT),
                    grad,
                    shadow: [Shade { y: 1.0, blur: 2.0, color: rgba(0, 0, 0, 0.4) }, Shade { y: 10.0, blur: 30.0, color: rgba(0, 0, 0, 0.35) }],
                    shadow_pop: Shade { y: 12.0, blur: 40.0, color: rgba(0, 0, 0, 0.6) },
                    ns_none: hex(0x74c0fc),
                    ns_creator: hex(0xff6b9d),
                    ns_character: hex(0x69db7c),
                    ns_series: hex(0xb197fc),
                    ns_species: hex(0xffa94d),
                    ns_meta: hex(0xadb5bd),
                    ns_rating: hex(0xffe066),
                    ns_source: hex(0x66d9e8),
                    ns_system: hex(0xffc078),
                    ns_other: hex(0xe599f7),
                }
            }
        }
    }

    /// The booru's colours: the same pieces on plum-tinted grounds with a
    /// dusty pink accent (the owner asked for "a dark pink pastel"), so
    /// nobody mistakes one view for the other. This palette is the app's
    /// own; no web page has it.
    pub fn booru(mode: Mode) -> Self {
        let mut t = Self::new(mode, Accent::Rose);
        t.palette = Palette::Booru;
        // dusty pink into lilac, where the management view's rose runs to orange
        let (accent, accent_2) = (hex(0xe58bb0), hex(0xc7a0ea));
        match mode {
            Mode::Light => {
                t.canvas = hex(0xefe4e8);
                t.card_soft = hex(0xf6edf0);
                t.card_hover = hex(0xecdde3);
                t.line = hex(0xdccbd2);
                t.line_strong = hex(0xc2a9b3);
                t.text = hex(0x2a1520);
                t.text_soft = hex(0x5d4551);
                t.muted = hex(0x8c7480);
                t.rail = hex(0x26121c);
                t.rail_text = hex(0xb79aa7);
                t.primary_bg = t.rail;
                t.viewer_bg = t.rail;
                t.cell = t.card_soft;
                t.cell_inbox = hex(0xf8f0df);
            }
            Mode::Dark => {
                t.canvas = hex(0x150e13);
                t.card = hex(0x22171e);
                t.card_soft = hex(0x30212a);
                t.card_hover = hex(0x452e3b);
                t.line = hex(0x47313d);
                t.line_strong = hex(0x664859);
                t.text = hex(0xf8eef3);
                t.text_soft = hex(0xdac5cf);
                t.muted = hex(0xab8f9c);
                t.rail = hex(0x0b0609);
                t.rail_text = hex(0xa28693);
                t.primary_bg = t.text;
                t.primary_fg = t.canvas;
                t.cell = t.card_soft;
                t.cell_inbox = hex(0x3b2c2a);
            }
        }
        t.accent = accent;
        t.accent_2 = accent_2;
        t.accent_soft = mix(accent, 0.14, t.card);
        t.accent_ring = mix(accent, 0.30, Color32::TRANSPARENT);
        t.grad = (mix(accent_2, 0.62, Color32::BLACK), mix(accent, 0.66, Color32::BLACK));
        t
    }

    /// Make this the theme every piece draws with, and give egui's own
    /// widgets (text editing, scroll bars) the same colours.
    pub fn apply(self, ctx: &Context) {
        let mut v = if self.mode == Mode::Dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.panel_fill = self.canvas;
        v.window_fill = self.card;
        v.extreme_bg_color = self.card_soft;
        v.override_text_color = Some(self.text);
        v.selection.bg_fill = mix(self.accent, 0.30, self.card);
        v.selection.stroke.color = self.text;
        v.text_cursor.stroke.color = self.text;
        v.hyperlink_color = self.accent;
        // scroll bars: a slim rounded thumb on a clear track
        v.widgets.inactive.bg_fill = self.line_strong;
        v.widgets.hovered.bg_fill = self.muted;
        v.widgets.active.bg_fill = self.muted;
        ctx.set_visuals(v);
        // What scrolls out of a page or a list fades into its ground at the
        // top and the bottom, fully at the very edge: the cut-off line of
        // something half off the page is never seen (the owner, 2026-12-08;
        // egui's own is half as strong over 20 points).
        ctx.all_styles_mut(|style| {
            style.spacing.scroll.fade = egui::style::ScrollFadeStyle { strength: 1.0, size: 44.0 };
            // a scroll bar has room of its own beside what it scrolls: it never
            // lies on, or touches, a card or a row
            style.spacing.scroll.floating_allocated_width = 8.0;
            style.spacing.scroll.bar_inner_margin = 6.0;
        });
        ctx.data_mut(|d| d.insert_temp(Id::NULL, Arc::new(self)));
    }
}

/// The theme in use. [`Tokens::apply`] must have run.
pub fn tokens(ctx: &Context) -> Arc<Tokens> {
    ctx.data(|d| d.get_temp::<Arc<Tokens>>(Id::NULL)).unwrap_or_else(|| Arc::new(Tokens::new(Mode::default(), Accent::default())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixing_matches_css() {
        // color-mix(in srgb, #ff4f93 14%, #fff)
        assert_eq!(mix(hex(0xff4f93), 0.14, hex(0xffffff)), Color32::from_rgb(255, 230, 240));
        // with transparent: the colour at that opacity
        assert_eq!(mix(hex(0xff4f93), 0.30, Color32::TRANSPARENT).a(), 77);
        // --accent-grad's first stop: accent-2 62% with black
        assert_eq!(mix(hex(0xff8a5c), 0.62, Color32::BLACK), Color32::from_rgb(158, 86, 57));
    }
}
