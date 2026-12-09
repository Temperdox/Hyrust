//! The booru's ambient colour: the page's grounds take the hue the posts
//! on screen lean to, dark enough that everything on them stays clear.
//!
//! The colour science is shared with the server and the web booru
//! (`hyrust_core::colour`): each post's signature (from the server when it
//! works them out, `Posts::colours`; else from the thumbnail fetched here),
//! the vote of what is in sight, and the tint of each surface. What is here
//! is the app's side: which posts are in sight and how much of each, when
//! the colour changes (it waits for the screen to settle, and a small
//! change is ignored), the fade along the short way round the hue circle,
//! and the words kept readable.

use std::time::{Duration, Instant};

use eframe::egui::{Color32, ColorImage, Context};
use hyrust_core::colour::{self as colour, ColourSig, Scene};

use crate::kit::{Mode, Tokens};

/// How long a change of colour takes.
const FADE: f32 = 1.1;
/// A new colour closer than this (degrees) to the one shown is not taken.
const DEADBAND: f32 = 12.0;
/// A ground in a dark theme is never lighter than this (OKLab lightness).
const DARK_MAX_L: f32 = 0.30;

/// A thumbnail's signature, worked out here (for a server that does not).
pub fn sample(image: &ColorImage) -> ColourSig {
    let rgba: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
    colour::sample(&rgba, image.width(), image.height())
}

/// The colour as shown: its hue, its chroma, and how far the grounds are
/// moved towards it (0: the theme's own); and the glow's hue and strength.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    hue: f32,
    chroma: f32,
    t: f32,
    glow_hue: f32,
    glow: f32,
}

impl Look {
    fn between(a: Look, b: Look, x: f32) -> Look {
        let l = |p: f32, q: f32| p + (q - p) * x;
        Look {
            hue: colour::hue_between(a.hue, b.hue, x),
            chroma: l(a.chroma, b.chroma),
            t: l(a.t, b.t),
            glow_hue: colour::hue_between(a.glow_hue, b.glow_hue, x),
            glow: l(a.glow, b.glow),
        }
    }
}

/// The ambient colour as it is shown: which posts are in sight, the colour
/// worked out from them once they settle, and the fade towards it.
#[derive(Default)]
pub struct Ambient {
    /// The posts in sight in the last frame: their signatures and how much
    /// of each is in sight.
    seen: Vec<(ColourSig, f32)>,
    /// A change of what is in sight not yet acted on: when the first such
    /// change came, and when it is to be acted on.
    first: Option<Instant>,
    due: Option<Instant>,
    /// The scene last worked out (kept while nothing in sight has colour).
    scene: Option<Scene>,
    /// How worn each hue is from having been the colour lately, so a
    /// library that leans one way still gets other colours in turn.
    recent: colour::Recent,
    from: Look,
    to: Look,
    since: Option<Instant>,
}

impl Ambient {
    /// What is in sight this frame. The colour is worked out once it has
    /// stopped changing for 0.4 s (1.2 s at most while it keeps changing,
    /// as while scrolling): one fade to where it ends up, not a string of
    /// them.
    pub fn saw(&mut self, cells: Vec<(ColourSig, f32)>) {
        if cells != self.seen {
            self.seen = cells;
            let now = Instant::now();
            let first = *self.first.get_or_insert(now);
            self.due = Some((now + Duration::from_millis(400)).min(first + Duration::from_millis(1200)));
        }
    }

    fn now(&self) -> Look {
        let Some(since) = self.since else { return self.to };
        let x = (since.elapsed().as_secs_f32() / FADE).min(1.0);
        Look::between(self.from, self.to, x * x * (3.0 - 2.0 * x))
    }

    fn go(&mut self, mut to: Look) {
        let shown = self.now();
        // from nothing the hue is already the new one; only the tint fades in
        if shown.t <= 0.001 {
            self.from = Look { t: 0.0, glow: shown.glow, glow_hue: shown.glow_hue, ..to };
        } else {
            self.from = shown;
        }
        if shown.glow <= 0.001 {
            self.from.glow_hue = to.glow_hue;
        }
        if to.glow <= 0.0 {
            to.glow_hue = self.from.glow_hue;
        }
        (self.to, self.since) = (to, Some(Instant::now()));
    }

    /// The look the scene and the settings ask for.
    fn wanted(&self, on: bool, strength: u8, glow: bool) -> Look {
        let Some(s) = self.scene.filter(|_| on) else { return Look { t: 0.0, glow: 0.0, ..self.to } };
        let amount = f32::from(strength.clamp(10, 100)) / 100.0;
        let (glow_hue, glow_strength) = s.second.filter(|_| glow).map_or((self.to.glow_hue, 0.0), |(h, g)| (h, g * amount.sqrt()));
        Look { hue: s.hue, chroma: colour::ground_chroma(s.strength, amount), t: 1.0, glow_hue, glow: glow_strength }
    }

    /// The theme for this frame, and the glow (its colour and strength;
    /// none when off). `on`, `strength` and `glow` are the settings. Asks
    /// for frames while it settles or fades.
    pub fn frame(&mut self, base: &Tokens, on: bool, strength: u8, glow: bool, ctx: &Context) -> (Tokens, Option<(Color32, f32)>) {
        if on && self.due.is_some_and(|d| Instant::now() >= d) {
            (self.first, self.due) = (None, None);
            // nothing in sight with colour: the colour stays as it was
            if let Some(s) = colour::choose_fresh(&self.seen, &mut self.recent) {
                self.scene = Some(s);
            }
        }
        let want = self.wanted(on, strength, glow);
        let to = self.to;
        // a small change is not worth a fade (the screen moved a little)
        let small = want.t == to.t
            && colour::hue_distance(want.hue, to.hue) < DEADBAND
            && (want.chroma - to.chroma).abs() < 0.006
            && (want.glow - to.glow).abs() < 0.15
            && (want.glow <= 0.0 || colour::hue_distance(want.glow_hue, to.glow_hue) < DEADBAND * 2.0);
        if !small {
            self.go(want);
        }
        if let Some(due) = self.due.filter(|_| on) {
            ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
        }
        if self.since.is_some_and(|s| s.elapsed().as_secs_f32() < FADE) {
            ctx.request_repaint();
        }
        let look = self.now();
        let glow = (look.glow > 0.01).then(|| {
            let [r, g, b] = colour::glow(look.glow_hue, look.glow);
            (Color32::from_rgb(r, g, b), look.glow.min(1.0))
        });
        (tint(base, look), glow)
    }
}

fn rgb(c: Color32) -> [f32; 3] {
    [c.r() as f32, c.g() as f32, c.b() as f32]
}

fn lum(c: [f32; 3]) -> f32 {
    let f = |v: f32| {
        let v = v / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
}

fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Words keep their distance from the ground: a colour too close to it is
/// moved towards `pole` (white on a dark ground) only as far as it takes.
fn readable(c: Color32, ground: [f32; 3], pole: [f32; 3], want: f32) -> Color32 {
    let c3 = rgb(c);
    if contrast(c3, ground) >= want {
        return c;
    }
    for k in 1..10 {
        let t = k as f32 / 10.0;
        let m = [0, 1, 2].map(|i| c3[i] + (pole[i] - c3[i]) * t);
        if contrast(m, ground) >= want {
            return Color32::from_rgba_unmultiplied(m[0].round() as u8, m[1].round() as u8, m[2].round() as u8, c.a());
        }
    }
    Color32::from_rgba_unmultiplied(pole[0] as u8, pole[1] as u8, pole[2] as u8, c.a())
}

/// The theme with its grounds moved towards the look's hue, each keeping
/// its own lightness (so cards stay lighter than the page), and its words
/// kept readable on them.
fn tint(base: &Tokens, look: Look) -> Tokens {
    let mut out = base.clone();
    if look.t <= 0.0 {
        return out;
    }
    let max_l = if base.mode == Mode::Dark { DARK_MAX_L } else { 1.0 };
    let move_ = |c: Color32, share: f32| {
        let [r, g, b] = colour::tint([c.r(), c.g(), c.b()], look.hue, look.chroma * share, look.t, max_l);
        Color32::from_rgba_unmultiplied(r, g, b, c.a())
    };
    out.canvas = move_(out.canvas, 1.0);
    out.rail = move_(out.rail, 1.0);
    out.card = move_(out.card, 0.9);
    out.card_soft = move_(out.card_soft, 0.9);
    out.card_hover = move_(out.card_hover, 0.85);
    out.cell = move_(out.cell, 0.8);
    out.viewer_bg = move_(out.viewer_bg, 0.8);
    out.line = move_(out.line, 0.7);
    out.line_strong = move_(out.line_strong, 0.7);
    let ground = rgb(out.card);
    let pole = if base.mode == Mode::Dark { [255.0; 3] } else { [0.0; 3] };
    out.text = readable(out.text, ground, pole, 7.0);
    out.text_soft = readable(out.text_soft, ground, pole, 4.5);
    out.muted = readable(out.muted, ground, pole, 3.6);
    out.rail_text = readable(out.rail_text, rgb(out.rail), pole, 3.6);
    out.accent = readable(out.accent, ground, pole, 3.6);
    out.ns_none = readable(out.ns_none, ground, pole, 5.5);
    for c in [&mut out.ns_creator, &mut out.ns_character, &mut out.ns_series, &mut out.ns_species, &mut out.ns_meta, &mut out.ns_rating, &mut out.ns_source, &mut out.ns_system, &mut out.ns_other] {
        *c = readable(*c, ground, pole, 4.2);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tint_keeps_the_theme_dark_layered_and_readable() {
        let base = Tokens::booru(Mode::Dark);
        let look = Look { hue: 250.0, chroma: colour::ground_chroma(1.0, 1.0), t: 1.0, glow_hue: 0.0, glow: 0.0 };
        let t = tint(&base, look);
        let l = |c: Color32| colour::oklab([c.r(), c.g(), c.b()])[0];
        assert!(l(t.canvas) <= DARK_MAX_L + 0.005 && l(t.card) <= DARK_MAX_L + 0.005);
        assert!(l(t.card) >= l(t.canvas), "cards stay at least as light as the page");
        assert!(contrast(rgb(t.text), rgb(t.card)) >= 7.0);
        assert!(contrast(rgb(t.muted), rgb(t.card)) >= 3.6);
        // off is the theme as it is
        assert_eq!(tint(&base, Look { t: 0.0, ..look }).canvas, base.canvas);
    }

    #[test]
    fn a_small_move_is_ignored_and_a_big_one_fades() {
        let ctx = Context::default();
        let base = Tokens::booru(Mode::Dark);
        let blue = colour::sample(&[30u8, 80, 220, 255].repeat(256), 16, 16);
        let teal = colour::sample(&[20u8, 160, 170, 255].repeat(256), 16, 16);
        let mut a = Ambient::default();
        a.saw(vec![(blue, 1.0)]);
        a.due = Some(Instant::now());
        a.frame(&base, true, 45, true, &ctx);
        let shown = a.to;
        assert!(shown.t == 1.0 && colour::hue_distance(shown.hue, blue.swatches[0].unwrap().hue) < 10.0);
        // the same screen, scrolled a little: no new fade
        a.saw(vec![(blue, 0.9)]);
        a.due = Some(Instant::now());
        let since = a.since;
        a.frame(&base, true, 45, true, &ctx);
        assert_eq!(a.since, since);
        // another hue: a fade towards it
        a.saw(vec![(teal, 1.0)]);
        a.due = Some(Instant::now());
        a.frame(&base, true, 45, true, &ctx);
        assert!(colour::hue_distance(a.to.hue, teal.swatches[0].unwrap().hue) < 10.0);
        // off: the tint fades out
        a.frame(&base, false, 45, true, &ctx);
        assert_eq!(a.to.t, 0.0);
    }
}
