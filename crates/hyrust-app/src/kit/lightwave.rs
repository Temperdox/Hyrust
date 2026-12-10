//! A lightwave: a wave of pixel light that leaves a control and crosses its
//! card, after the owner's "lightwave" effect (`lightwave-effect.html`, an
//! export from a design tool). Played on the Experiments page when an
//! experiment is switched on.
//!
//! This follows the export's own mechanics and constants (its "pixels"
//! look, classic palette), drawn on the CPU as an egui mesh:
//!
//! - the arc: the control's pill, grown. A point's `ahead` is how far it
//!   is in front of the arc (behind: below 0); the arc sways along its
//!   length, and here it is bowed, so it stays round across a low row;
//! - the band: light on the arc, 78 points ahead of it and trailing off
//!   behind in lobes that drift along it (rounded layers, not a line);
//! - the edge: when the arc has passed, light stays by the card's rounded
//!   edge, deep where one of seven drifting, breathing lumps is and thin
//!   elsewhere, with a line on the outermost ring of pixels. A second arc
//!   follows the first and clears the edge behind it, softly over 400
//!   points, and a third clears the line: the tails that chase the wave;
//! - the colour, in OKLab: a ring of seven hues running along the arc and
//!   with time, a warm fringe ahead of the arc, a violet one behind, a
//!   near-white core on it; the edge has its own run of the ring round
//!   the card;
//! - the pixels, three layers a grid square: a lit 2 point square where
//!   the light passes the square's place in a 4 by 4 ordered dither (its
//!   colour cut to six levels a channel through the same dither), a faint
//!   small dot where it does not quite, and a soft halo under both;
//! - the sparks: sixty single pixels that hop in to the control while it
//!   charges and fly out with the wave.
//!
//! What differs from the export, and why:
//! - it does not bend or colour-split what is under the wave (the export
//!   reads the screen as a texture; egui cannot);
//! - the wave is slower and eases less sharply (the owner: "a bit too
//!   fast"), and the band lasts to the far end and gives out there (the
//!   owner: "when the wave hits the end, it should trickle away");
//! - the export's card is about as wide as tall; a row here is long and
//!   low, so what runs along the arc (sway, lobes, hues) is drawn finer
//!   (`ALONG`) and the arc is bowed (`BOW`).

use eframe::egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, pos2, vec2};
use std::f32::consts::{PI, TAU};

/// The grid's pitch and a lit square's side, in points.
pub(crate) const PITCH: f32 = 3.0;
pub(crate) const CELL: f32 = 2.0;
/// The charge before the wave leaves, and how long it then travels, in
/// seconds (the export: 0.5 and 2.3).
const CHARGE: f32 = 0.5;
const TRAVEL: f32 = 3.6;
/// How much slower than the export this runs.
const SLOWER: f32 = TRAVEL / 2.3;
/// How long after the wave the arcs that clear the edge and its line
/// leave. (The export's clear slowly over its small card; over a long row
/// that left a border standing, so here they follow the wave the same way
/// it goes, a little behind: the owner's "long fading tails around the
/// border that try to catch up to the wave".)
const EDGE_CLEAR: f32 = 0.3;
const LINE_CLEAR: f32 = 0.5;
pub const RUN: f32 = CHARGE + LINE_CLEAR + TRAVEL;
/// How sharply the wave eases off (the export: 4.6, over a shorter way).
const EASE: f32 = 2.0;
/// How much more height counts than width in the arc's measure, and how
/// much finer what runs along the arc is drawn, for a long, low card.
const BOW: f32 = 2.4;
const ALONG: f32 = 5.0;
/// How far the arc's ends by the card's edges lag its middle, in points:
/// a round nose that keeps its shape all the way (a grown pill alone
/// flattens to a straight line far from the control; the owner: "the
/// leading wave is not curved enough").
const NOSE: f32 = 70.0;
/// The back of the band leaves slower than its front: where the front is
/// `g` of its way, the back is `g` to this power, so the band is thickest
/// (about a third of the way's length) mid-way and the back catches up at
/// the end. (The owner: "the front of the wave should accelerate faster
/// than the back to cover more of the tab".)
const STRETCH: f32 = 2.5;

/// The arc: its sway, how far past the card it runs, how far out it
/// waits while charging.
const SWAY: f32 = 13.0;
const PAST: f32 = 60.0;
const WAITS: f32 = 34.0;
/// The band on the arc.
const BAND_AHEAD: f32 = 78.0;
const BAND_BEHIND: f32 = 180.0;
const BAND_STRENGTH: f32 = 0.92;
const BAND_DIMS_BY: f32 = 84.0;
const CHARGE_GLOW: f32 = 0.165;
/// The fringes and the core: where from the arc, and how wide.
const LEAD: (f32, f32) = (18.0, 30.0);
const TRAIL: (f32, f32) = (-50.0, 43.0);
const CORE: (f32, f32) = (-5.0, 15.6);
/// The edge.
const EDGE_DEEP: f32 = 18.0;
const EDGE_WITHIN: f32 = 54.0;
const EDGE_ARRIVES: (f32, f32) = (-55.0, 39.0);
const EDGE_CLEARS: f32 = 206.0;
const EDGE_STRENGTH: f32 = 0.82;
const EDGE_LINE: f32 = 0.6;
const LINE_WHITE: f32 = 0.95;
const LUMPS: usize = 7;
const LUMP_FLOOR: f32 = 0.08;
/// The pixels' look.
pub(crate) const GHOST: f32 = 0.16;
pub(crate) const GHOST_SIZE: f32 = 1.0;
pub(crate) const LEVELS: f32 = 5.0;
pub(crate) const HALO: f32 = 0.22;
pub(crate) const LIFT: (f32, f32) = (0.65, 1.15);
pub(crate) const CUT: (f32, f32) = (0.92, 0.03);
const PIXEL_EDGE: f32 = 0.39;
pub(crate) const LEAST: f32 = 0.06;
/// The sparks.
const SPARKS: usize = 60;
const SPARK_LIFE: f32 = 2.2 * SLOWER;

/// The classic palette: the ring of hues, the fringes.
pub(crate) const HUES: [[u8; 3]; 7] = [[128, 216, 238], [234, 102, 160], [255, 200, 24], [156, 160, 255], [255, 176, 124], [178, 44, 228], [126, 194, 255]];
const LEADING: [u8; 3] = [255, 178, 92];
const TRAILING: [u8; 3] = [150, 112, 255];
const CORE_LAB: [f32; 3] = [0.98, 0.0, 0.0];

pub(crate) type Lab = [f32; 3];

pub(crate) fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

/// Smoothstep of 0..1.
pub(crate) fn smooth(x: f32) -> f32 {
    let t = clamp01(x);
    t * t * (3.0 - 2.0 * t)
}

/// Smoothstep from `a` to `b`.
pub(crate) fn ramp(a: f32, b: f32, x: f32) -> f32 {
    smooth((x - a) / (b - a))
}

/// A steady pseudo-random number in 0..1 for a seed (the export's own).
fn noise(seed: f32) -> f32 {
    let x = (seed * 91.3458 + 47.853).sin() * 24634.635;
    x - x.floor()
}

/// A grid square's own random number in 0..1.
pub(crate) fn chance(x: i32, y: i32) -> f32 {
    let v = ((x as f32) * 12.9898 + (y as f32) * 78.233).sin() * 43758.547;
    v - v.floor()
}

/// A grid square's place in the 4 by 4 ordered dither, 0 to 1.
pub(crate) fn place(x: i32, y: i32) -> f32 {
    const M: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    f32::from(M[((x & 3) + 4 * (y & 3)) as usize]) / 16.0
}

pub(crate) fn mix3(a: Lab, b: Lab, t: f32) -> Lab {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// A screen colour to OKLab.
pub(crate) fn to_lab(rgb: [u8; 3]) -> Lab {
    let lin = rgb.map(|c| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    let l = (0.412_221_47 * lin[0] + 0.536_332_54 * lin[1] + 0.051_445_993 * lin[2]).cbrt();
    let m = (0.211_903_5 * lin[0] + 0.680_699_5 * lin[1] + 0.107_396_96 * lin[2]).cbrt();
    let s = (0.088_302_46 * lin[0] + 0.281_718_85 * lin[1] + 0.629_978_7 * lin[2]).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// OKLab to the screen's colour, 0 to 1 a channel.
pub(crate) fn from_lab(lab: Lab) -> [f32; 3] {
    let l = (lab[0] + 0.396_337_78 * lab[1] + 0.215_803_76 * lab[2]).powi(3);
    let m = (lab[0] - 0.105_561_346 * lab[1] - 0.063_854_17 * lab[2]).powi(3);
    let s = (lab[0] - 0.089_484_18 * lab[1] - 1.291_485_5 * lab[2]).powi(3);
    let lin = [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_93 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ];
    lin.map(|c| {
        let c = clamp01(c);
        if c < 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
    })
}

/// The ring of hues at a place on it: each hue's share falls smoothly to
/// nothing one hue away.
pub(crate) fn ring_at(hues: &[Lab; 7], x: f32) -> Lab {
    let at = x.rem_euclid(1.0) * hues.len() as f32;
    let first = (at.floor() as usize).min(hues.len() - 1);
    let t = at - at.floor();
    mix3(hues[first], hues[(first + 1) % hues.len()], t * t * (3.0 - 2.0 * t))
}

/// How far inside a rounded rectangle a point is (negative: outside).
pub(crate) fn inside(area: Rect, radius: f32, p: Pos2) -> f32 {
    let c = area.center();
    let half = area.size() / 2.0 - vec2(radius, radius);
    let q = vec2((p.x - c.x).abs() - half.x, (p.y - c.y).abs() - half.y);
    let outside = vec2(q.x.max(0.0), q.y.max(0.0)).length() + q.x.max(q.y).min(0.0);
    radius - outside
}

/// How far the wave has got, 0 to 1, `part` of the way through its time.
fn out(part: f32) -> f32 {
    1.0 - (1.0 - clamp01(part)).powf(EASE)
}

/// A lump of colour on the edge at `clock`: where round the card, how
/// wide, how deep.
fn lump(k: usize, clock: f32) -> (f32, f32, f32) {
    let n = |i: f32| noise(200.0 + k as f32 * 5.9 + i * 2.3);
    let at = (k as f32 + 0.35 * n(1.0)) / LUMPS as f32 * TAU;
    let width = TAU / LUMPS as f32 * (0.2 + 0.25 * n(2.0));
    let depth = 0.2 + 2.6 * n(3.0);
    let drift = (n(4.0) * 2.0 - 1.0) * 0.17;
    let breath = 1.1 + 1.2 * n(5.0);
    (at + drift * clock, width, depth * (1.0 + 0.43 * (clock * breath * 1.6 + k as f32 * 2.4).sin()))
}

/// The wave at a moment: everything that is the same for every pixel.
struct Wave {
    centre: Pos2,
    cap: f32,
    straight: f32,
    bow: f32,
    /// Half the card's height, and how much of the nose there is yet.
    half: f32,
    nose: f32,
    /// How much longer than the export's the band is behind the arc now.
    thick: f32,
    size: f32,
    swell: f32,
    clock: f32,
    glow: f32,
    edge: f32,
    edge_clear: f32,
    line_clear: f32,
}

impl Wave {
    /// How far ahead of an arc of `size` the point is, with the arc's sway
    /// there; and the point's place along the arc.
    fn arc(&self, p: Pos2) -> (f32, f32, f32) {
        let (dx, dy) = (p.x - self.centre.x, p.y - self.centre.y);
        let past = vec2((dx.abs() - self.straight).max(0.0), dy * self.bow);
        // the nose: half an ellipse across the card's height
        let u = (dy / self.half).abs().min(0.985);
        let reach = (past.length() + self.nose * (1.0 - (1.0 - u * u).sqrt())).max(0.001);
        let slope = (vec2(past.x, past.y * self.bow) / reach).length().max(0.001);
        let along = dy * ALONG;
        let sway = 0.6 * (along * 0.0105 + self.clock * 1.15).sin() + 0.4 * (along * 0.0205 - self.clock * 1.45 + 1.9).sin();
        (reach, slope, self.swell * sway)
    }
}

fn ahead_of(arc: (f32, f32, f32), size: f32) -> f32 {
    (arc.0 - size) / arc.1 + arc.2
}

/// The sparks at this moment: the grid square each is on, and how bright.
fn sparks(area: Rect, w: &Wave, key: Rect, flown: f32, part: f32) -> Vec<((i32, i32), f32)> {
    let mut all = Vec::with_capacity(SPARKS);
    let cell = |p: Pos2| (((p.x - area.left()) / PITCH).floor() as i32, ((p.y - area.top()) / PITCH).floor() as i32);
    let half = area.height() / 2.0;
    for e in 0..SPARKS {
        let n = |i: f32| noise(e as f32 * 13.7 + i * 3.1);
        let bright = (0.3 + 0.7 * n(9.0)) * (0.85 + 0.15 * (w.clock * (8.0 + 12.0 * n(6.0)) + n(7.0) * TAU).sin());
        if flown > 0.0 {
            // flying out with the wave, each at its own pace, swaying
            let across = (n(1.0) * 2.0 - 1.0) * 0.92;
            let pace = 0.35 + 0.72 * n(2.0).sqrt();
            let life = SPARK_LIFE * (0.4 + 0.6 * n(8.0));
            let lit = (1.0 - ramp(life * 0.55, life, flown)) * bright;
            let sway = (1.8 + 6.6 * n(4.0)) * ((2.5 + 3.5 * n(5.0)) * flown + n(7.0) * TAU).sin() * (flown / 0.25).min(1.0);
            let side = across * half * (1.0 + 0.22 * out(part) * pace) + sway;
            let forward = (w.cap + (w.size - w.cap) * pace) * (across * 0.8).cos() + (9.0 + 30.0 * n(3.0)) * flown;
            // out from the control, the way the card is longer
            let way = if w.centre.x > area.center().x { -1.0 } else { 1.0 };
            all.push((cell(pos2(w.centre.x + way * forward, area.center().y + side)), lit));
        } else {
            // hopping in to the control from round it
            let at = w.clock / (0.16 + 0.14 * n(10.0)) + n(11.0);
            let (hop, t) = (at.floor(), at - at.floor());
            let lit = ramp(0.0, 0.25, t) * (1.0 - ramp(0.55, 1.0, t)) * (1.0 - ramp(CHARGE * 0.75, CHARGE, w.clock)) * ramp(0.0, CHARGE * 0.35, w.clock) * bright;
            let far = 32.0 + 58.0 * noise(e as f32 * 2.9 + hop * 4.1 + 0.5) - 18.0 * t * t;
            let round = noise(e as f32 * 7.7 + hop * 2.3);
            let (cap, straight) = (key.height() / 2.0, (key.width() - key.height()).max(0.0) / 2.0);
            let s = round * (4.0 * straight + TAU * cap);
            let (x, y, nx, ny) = if s < 2.0 * straight {
                (s - straight, -cap, 0.0, -1.0)
            } else if s < 2.0 * straight + PI * cap {
                let a = -PI / 2.0 + (s - 2.0 * straight) / cap;
                (straight + cap * a.cos(), cap * a.sin(), a.cos(), a.sin())
            } else if s < 4.0 * straight + PI * cap {
                (straight - (s - 2.0 * straight - PI * cap), cap, 0.0, 1.0)
            } else {
                let a = PI / 2.0 + (s - 4.0 * straight - PI * cap) / cap;
                (-straight + cap * a.cos(), cap * a.sin(), a.cos(), a.sin())
            };
            all.push((cell(pos2(key.center().x + x + nx * far, key.center().y + y + ny * far)), lit));
        }
    }
    all.retain(|(_, lit)| *lit > 0.002);
    all
}

/// The wave `t` seconds into its run, over the card `area` (rounded by
/// `radius`), from the control at `key`; `dark` in a dark theme (the
/// pixels are dimmer there). Nothing once the run is over.
pub fn paint(painter: &Painter, area: Rect, radius: f32, key: Rect, t: f32, dark: bool) {
    let mesh = mesh(area, radius, key, t, dark);
    if !mesh.is_empty() {
        painter.with_clip_rect(area.intersect(painter.clip_rect())).add(Shape::mesh(mesh));
    }
}

/// The mesh, for the effects' frame pictures.
#[cfg(test)]
pub(crate) fn mesh_for_test(area: Rect, radius: f32, key: Rect, t: f32) -> Mesh {
    mesh(area, radius, key, t, true)
}

/// The wave's pixels at a moment, as a mesh.
fn mesh(area: Rect, radius: f32, key: Rect, t: f32, dark: bool) -> Mesh {
    if !(0.0..RUN).contains(&t) {
        return Mesh::default();
    }
    let flown = t - CHARGE;
    let charged = ramp(0.0, CHARGE, t);
    let part = clamp01(flown / TRAVEL);
    let gone = if flown > 0.0 { out(part) } else { 0.0 };
    let centre = key.center();
    let cap = (key.height() / 2.0).max(4.0);
    let bow = 1.0 + (BOW - 1.0) * ramp(0.0, 0.5, gone);
    // how far the arc has to go: past the card's farthest corner
    let far = [area.left_top(), area.right_top(), area.left_bottom(), area.right_bottom()]
        .iter()
        .map(|c| (c.x - centre.x).hypot((c.y - centre.y) * BOW))
        .fold(0.0f32, f32::max);
    // (it stops just past the far end, slowing as it comes, so the band
    // gives out there instead of running off)
    let end = far + NOSE + SWAY + PAST * 0.5;
    // the band's light: faint while charging, full as it leaves, giving
    // out as it reaches the far end
    let fades = ramp(0.72, 1.0, part);
    let clears = |after: f32| cap - EDGE_CLEARS + (far + NOSE + EDGE_CLEARS + SWAY * BOW + 40.0 - (cap - EDGE_CLEARS)) * out((flown - after) / TRAVEL).powf(STRETCH);
    let w = Wave {
        centre,
        cap,
        straight: ((key.width() / 2.0 - cap).max(0.0)) * (1.0 - ramp(0.0, 0.45, gone)),
        bow,
        half: (area.height() / 2.0).max(1.0),
        nose: NOSE * ramp(0.0, 0.25, gone),
        thick: (end - cap) * (gone - gone.powf(STRETCH)),
        size: if flown < 0.0 { cap + WAITS * (1.0 - charged) } else { cap + (end - cap) * gone },
        swell: SWAY * ramp(0.0, 0.3, gone),
        clock: t,
        glow: if flown < 0.0 { CHARGE_GLOW * charged } else { (CHARGE_GLOW + (1.0 - CHARGE_GLOW) * ramp(0.0, 0.07, part)) * (1.0 - fades) },
        edge: EDGE_STRENGTH * ramp(0.0, 0.1, part) * (1.0 - ramp(0.9, 1.0, t / RUN)),
        edge_clear: clears(EDGE_CLEAR),
        line_clear: clears(LINE_CLEAR),
    };
    let hues = HUES.map(to_lab);
    let (leading, trailing, white) = (to_lab(LEADING), to_lab(TRAILING), to_lab([255, 255, 255]));
    let lumps: [(f32, f32, f32); LUMPS] = std::array::from_fn(|k| lump(k, t));
    let sparks = sparks(area, &w, key, flown, part);
    let middle = area.center();
    let mut mesh = Mesh::default();
    let (cols, rows) = ((area.width() / PITCH).ceil() as i32, (area.height() / PITCH).ceil() as i32);
    for cy in 0..rows {
        for cx in 0..cols {
            let corner = pos2(area.left() + cx as f32 * PITCH, area.top() + cy as f32 * PITCH);
            let p = corner + vec2(PITCH / 2.0, PITCH / 2.0);
            let within = inside(area, radius, p);
            if within < 0.0 || key.expand(1.5).contains(p) {
                continue;
            }
            let arc = w.arc(p);
            let ahead = ahead_of(arc, w.size);
            let along = (p.y - centre.y) * ALONG;
            let across = p.x - centre.x;

            // the band on the arc
            let mut band = 0.0;
            if w.glow > 0.0 && ahead < BAND_AHEAD {
                band = if ahead >= 0.0 {
                    smooth(1.0 - ahead / BAND_AHEAD)
                } else {
                    // behind the arc it trails off in lobes that drift along it
                    let lobe = 0.5 + 0.5 * (along * 0.0145 + t * 1.35).sin() * (along * 0.0072 - t * 0.75 + 1.1).cos();
                    (1.0 - clamp01(-ahead / ((BAND_BEHIND + w.thick) * (0.6 + 0.7 * lobe)))).powf(2.4)
                };
                band *= w.glow * BAND_STRENGTH * (0.6 + 0.4 * (-within / BAND_DIMS_BY).exp());
            }

            // what it leaves on the edge
            let angle = ((p.y - middle.y) / area.height()).atan2((p.x - middle.x) / area.width());
            let (mut shimmer, mut rim, mut line) = (0.5, 0.0, 0.0);
            if w.edge > 0.0 && within < EDGE_WITHIN {
                let mut deep = LUMP_FLOOR;
                for (at, width, depth) in lumps {
                    let mut off = angle - at;
                    off -= TAU * (off / TAU + 0.5).floor();
                    let k = off / width;
                    deep += depth * (-k * k).exp();
                }
                let deep = (deep / 1.05).max(0.04);
                let arrived = 1.0 - ramp(EDGE_ARRIVES.0, EDGE_ARRIVES.1, ahead);
                let kept = ramp(-EDGE_CLEARS, EDGE_CLEARS, ahead_of(arc, w.edge_clear));
                shimmer = 0.5 + 0.5 * (t * 3.3 - 2.0 * angle).sin();
                let there = arrived * kept * w.edge * (0.8 + 0.2 * shimmer);
                rim = (-within / (EDGE_DEEP * PIXEL_EDGE * deep)).exp() * there;
                let line_kept = ramp(-EDGE_CLEARS, EDGE_CLEARS, ahead_of(arc, w.line_clear));
                if within < PITCH {
                    line = arrived * line_kept * w.edge * EDGE_LINE * (0.5 + 0.5 * ramp(0.1, 1.5, deep)) * (0.73 + 0.27 * shimmer);
                }
            }
            let total = 1.0 - (1.0 - band) * (1.0 - rim) * (1.0 - line);

            // the spark on this square, if one is
            let spark = sparks.iter().filter(|(at, _)| *at == (cx, cy)).map(|(_, lit)| *lit).fold(0.0f32, f32::max);
            if total <= 0.0005 && spark <= 0.0 {
                continue;
            }

            // the pixel: on where the light, lifted a little, passes the
            // square's own place in the order
            let lifted = if total > 0.004 { (total.powf(LIFT.0) * LIFT.1).min(1.0) } else { 0.0 };
            // (a little of the square's own chance in its place, so the
            // last pixels do not give out in step)
            let own = clamp01(place(cx, cy) + 0.03125 + (chance(cx, cy) - 0.5) * 0.1);
            let on = lifted >= own * CUT.0 + CUT.1;

            if lifted > 0.0 {
                // the colour: the ring along the arc and with time, leaning to
                // the fringes ahead and behind and to the core on the arc
                let hue_along = 0.15 - (along * 0.001 + t * 0.13) + ahead * 0.0025 + 0.05 * (across * 0.015 + t).sin();
                let edge_along = 0.5 - (angle / TAU + t * 0.27) + within * 0.002;
                let leads = (-((ahead - LEAD.0) / LEAD.1).powi(2)).exp();
                let trails = (-((ahead - TRAIL.0) / TRAIL.1).powi(2)).exp();
                let core = (ahead - CORE.0) / CORE.1;
                let ring = ring_at(&hues, hue_along);
                let mut lab = [0, 1, 2].map(|i| (ring[i] + leads * leading[i] + trails * trailing[i]) / (1.0 + leads + trails));
                lab[1] *= 1.25;
                lab[2] *= 1.25;
                lab = mix3(lab, CORE_LAB, 0.45 * (-core * core).exp());
                let edge_hue = ring_at(&hues, edge_along);
                lab = mix3(lab, edge_hue, rim / (rim + band + 0.0001));
                if line > 0.0 {
                    lab = mix3(lab, mix3(edge_hue, white, LINE_WHITE * (0.5 + 0.5 * shimmer)), line / total.max(0.0001));
                }
                if dark {
                    lab[0] = 0.22 + 0.57 * lab[0];
                }
                // cut to a few levels a channel on the same place, so the
                // steps between hues dither
                let rgb = from_lab(lab).map(|c| ((c * LEVELS + own).floor().min(LEVELS) / LEVELS * 255.0) as u8);
                // the halo under the pixels, in their colours
                let halo = HALO * lifted * if on { 0.0 } else { 1.0 };
                if halo > 0.004 {
                    mesh.add_colored_rect(Rect::from_min_size(corner, vec2(PITCH, PITCH)), Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], (halo * 255.0) as u8));
                }
                if on {
                    mesh.add_colored_rect(Rect::from_min_size(corner, vec2(CELL, CELL)), Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                } else if lifted >= LEAST {
                    // the faint dot of a pixel not quite lit
                    let at = corner + vec2((CELL - GHOST_SIZE) / 2.0, (CELL - GHOST_SIZE) / 2.0);
                    mesh.add_colored_rect(Rect::from_min_size(at, vec2(GHOST_SIZE, GHOST_SIZE)), Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], (GHOST * 255.0) as u8));
                }
            }
            if spark > 0.0 {
                let lit = (clamp01(spark * 0.5) * 255.0) as u8;
                mesh.add_colored_rect(Rect::from_min_size(corner, vec2(CELL, CELL)), Color32::from_rgba_unmultiplied(255, 255, 255, lit));
            }
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dither_spreads_evenly() {
        let mut all: Vec<f32> = (0..4).flat_map(|y| (0..4).map(move |x| place(x, y))).collect();
        all.sort_by(f32::total_cmp);
        for (i, v) in all.iter().enumerate() {
            assert!((v - i as f32 / 16.0).abs() < 1e-6);
        }
    }

    #[test]
    fn oklab_goes_there_and_back() {
        for rgb in HUES.iter().chain([LEADING, TRAILING, [255, 255, 255], [0, 0, 0]].iter()) {
            let back = from_lab(to_lab(*rgb));
            for i in 0..3 {
                assert!((back[i] * 255.0 - f32::from(rgb[i])).abs() < 1.0, "{rgb:?} came back {back:?}");
            }
        }
        // white is the top of the lightness, with no colour
        let white = to_lab([255, 255, 255]);
        assert!((white[0] - 1.0).abs() < 0.001 && white[1].abs() < 0.001 && white[2].abs() < 0.001);
    }

    #[test]
    fn the_ring_passes_through_each_hue() {
        let hues = HUES.map(to_lab);
        for (k, hue) in hues.iter().enumerate() {
            let at = ring_at(&hues, k as f32 / 7.0 + 1e-4);
            assert!((0..3).all(|i| (at[i] - hue[i]).abs() < 0.01));
        }
        assert!((0..3).all(|i| (ring_at(&hues, -0.25)[i] - ring_at(&hues, 0.75)[i]).abs() < 1e-4));
    }

    #[test]
    fn a_rounded_card_measures_inside_and_out() {
        let card = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 40.0));
        assert!((inside(card, 10.0, pos2(50.0, 20.0)) - 20.0).abs() < 1e-4);
        assert!(inside(card, 10.0, pos2(0.5, 0.5)) < 0.0, "a rounded corner is outside");
        assert!(inside(card, 10.0, pos2(50.0, 1.0)) > 0.0);
    }

    /// How many corners a moment of the run draws.
    fn drawn(t: f32) -> usize {
        let area = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 90.0));
        mesh(area, 12.0, Rect::from_center_size(pos2(740.0, 45.0), vec2(40.0, 22.0)), t, true).vertices.len()
    }

    #[test]
    fn the_run_lights_up_and_ends_dark() {
        assert_eq!(drawn(-1.0), 0);
        assert!(drawn(CHARGE + 0.6) > 2000, "the wave is on its way");
        assert!(drawn(CHARGE + TRAVEL * 0.5) > 2000);
        // near the end only a little is left, and then nothing
        assert!(drawn(RUN - 0.05) < drawn(CHARGE + TRAVEL * 0.5) / 20);
        assert_eq!(drawn(RUN), 0);
        assert_eq!(drawn(9.0), 0);
    }
}
