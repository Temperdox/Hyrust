//! What plays across an experiment's row when it is switched on: each
//! experiment its own piece of mathematics, all in the lightwave's pixel
//! look (its grid, ordered dither, ring of hues in OKLab), so they belong
//! together and none is like another (the owner, 2026-12-09: keep the
//! wave for the ambient colour, "different mathematical animations for
//! the other options so they all are unique").
//!
//! - the ambient colour: the lightwave (`lightwave.rs`);
//! - presence: sonar echoes. Ripples (sines of the distance) spread from
//!   the switch and from its mirror images above and below the row, as a
//!   sound bounces off two walls, so they cross and beat into a moire;
//!   the distance is warped by Voronoi noise and drifting sines, so the
//!   rings ripple and tear. They show between a front racing out to the
//!   far end and a back that leaves late, so they stretch over the row;
//! - messages: the connection page's shimmering ground (`backdrop.rs`),
//!   in the row's dots and hues: swells of sines rolling across the row,
//!   broken up by Voronoi noise and bent by more sines so the bands wind
//!   and fray. They show in a band that stretches from the switch over
//!   nearly the whole row, its front racing ahead and its back leaving
//!   late, then shrinks away at the far end as the back catches up (the
//!   owner: "it needs to STRETCH a shit ton");
//! - a locked experiment, pressed: Chladni figures, in reds (the owner,
//!   2026-12-10: the error animation for locked features, "various
//!   shades/hues of red"). Sand on a plate bowed into a note gathers on
//!   the lines that stay still: for a square plate where two modes meet,
//!   cos(n pi u) cos(m pi v) - cos(m pi u) cos(n pi v) = 0. The plate is
//!   the row from the switch outwards, its pitch sliding up so the
//!   figure keeps breaking and re-forming, and it buzzes (a fast tremble
//!   that dies away), as a refused press does;
//! - any other: phyllotaxis, the sunflower's spiral. Seed n sits at
//!   radius c * sqrt(n), turned n golden angles (137.5 degrees), so no
//!   two line up; they come out from the switch in order.
//!
//! Every one follows the wave's rule (the owner, 2026-12-09: "expanding
//! to fill more room before shrinking at the end"): small as it leaves,
//! largest midway, small again as it ends, never simply fading at full
//! size. That is `swell`, the wave's own band thickness g - g^2.5 over
//! its eased way g, scaled to 1 at its peak; each animation sizes its
//! parts by it (the rings' crests and wakes, the cloud and its rain, the
//! seeds' spread).
//!
//! The three are drawn the same way: light gathered on the grid (rings
//! measured at each square, and so are the waves; the seeds spread as soft dots
//! on the squares near them), then each square lit through the dither.

use eframe::egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, vec2};
use std::f32::consts::TAU;

use super::lightwave::{self, CELL, CUT, GHOST, GHOST_SIZE, HALO, HUES, LEAST, LEVELS, LIFT, Lab, PITCH, chance, clamp01, from_lab, inside, mix3, place, ramp, ring_at, smooth, to_lab};

/// The wave's rule, over `part` (0 to 1) of an animation's run: 0 as it
/// leaves, 1 at its largest a little before midway, 0 again at its end.
/// The lightwave's band thickness: `g - g^STRETCH` over the eased way
/// `g = 1 - (1 - part)^EASE`, scaled to 1 at the peak.
pub fn swell(part: f32) -> f32 {
    const EASE: f32 = 2.0;
    const STRETCH: f32 = 2.5;
    let g = 1.0 - (1.0 - clamp01(part)).powf(EASE);
    // the peak of g - g^p is where g^(p-1) = 1/p
    let top = (1.0 / STRETCH).powf(1.0 / (STRETCH - 1.0));
    let peak = top - top.powf(STRETCH);
    clamp01((g - g.powf(STRETCH)) / peak)
}

/// The animations there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Lightwave,
    Pings,
    Waves,
    Bloom,
    /// A locked experiment's switch, pressed: the error.
    Denied,
}

impl Effect {
    /// Each experiment its own (a locked one plays [`Effect::Denied`]
    /// instead, whatever it is).
    pub fn of(feature: &str) -> Self {
        match feature {
            "ambient" => Effect::Lightwave,
            "presence" => Effect::Pings,
            "messages" => Effect::Waves,
            _ => Effect::Bloom,
        }
    }

    /// How long it plays, in seconds.
    pub fn run(self) -> f32 {
        match self {
            Effect::Lightwave => lightwave::RUN,
            Effect::Pings => PINGS_RUN,
            Effect::Waves => WAVES_RUN,
            Effect::Bloom => BLOOM_RUN,
            Effect::Denied => DENIED_RUN,
        }
    }

    /// Draw it over `area` (a card with corners of `radius`), from the
    /// control at `key`, `t` seconds in.
    pub fn paint(self, painter: &Painter, area: Rect, radius: f32, key: Rect, t: f32, dark: bool) {
        if self == Effect::Lightwave {
            return lightwave::paint(painter, area, radius, key, t, dark);
        }
        if !(0.0..self.run()).contains(&t) {
            return;
        }
        let mut grid = Grid::new(area);
        match self {
            Effect::Pings => pings(&mut grid, key.center(), t),
            Effect::Waves => waves(&mut grid, key.center(), t),
            Effect::Denied => denied(&mut grid, key.center(), t),
            _ => bloom(&mut grid, key.center(), t),
        }
        let mesh = grid.mesh(area, radius, dark);
        if !mesh.is_empty() {
            painter.with_clip_rect(area.intersect(painter.clip_rect())).add(Shape::mesh(mesh));
        }
    }
}

/// Light gathered on the grid squares: how much, and a place on the ring
/// of hues (weighted by the light, for the mix where two meet).
struct Grid {
    origin: Pos2,
    cols: usize,
    rows: usize,
    light: Vec<f32>,
    hue: Vec<f32>,
    /// The ring of hues it is coloured from: the lightwave's, or another.
    palette: &'static [[u8; 3]; 7],
    /// How much whiter the brightest squares go.
    whiten: f32,
}

impl Grid {
    fn new(area: Rect) -> Self {
        let cols = (area.width() / PITCH).ceil().max(1.0) as usize;
        let rows = (area.height() / PITCH).ceil().max(1.0) as usize;
        Self { origin: area.min, cols, rows, light: vec![0.0; cols * rows], hue: vec![0.0; cols * rows], palette: &HUES, whiten: 0.4 }
    }

    fn centre(&self, c: usize, r: usize) -> Pos2 {
        self.origin + vec2((c as f32 + 0.5) * PITCH, (r as f32 + 0.5) * PITCH)
    }

    /// Light at one square, adding as light does (never past full).
    fn add(&mut self, i: usize, light: f32, hue: f32) {
        if light <= 0.0 {
            return;
        }
        let was = self.light[i];
        let now = 1.0 - (1.0 - was) * (1.0 - light.min(1.0));
        // the hue leans to whichever light is the stronger
        self.hue[i] = if was <= 0.0 { hue } else { self.hue[i] + (hue - self.hue[i]) * (light / (light + was)) };
        self.light[i] = now;
    }

    /// A soft round dot of light at `p`, `sigma` points across.
    fn splat(&mut self, p: Pos2, sigma: f32, light: f32, hue: f32) {
        let reach = sigma * 2.6;
        let c0 = (((p.x - reach - self.origin.x) / PITCH).floor().max(0.0)) as usize;
        let c1 = (((p.x + reach - self.origin.x) / PITCH).ceil().max(0.0) as usize).min(self.cols);
        let r0 = (((p.y - reach - self.origin.y) / PITCH).floor().max(0.0)) as usize;
        let r1 = (((p.y + reach - self.origin.y) / PITCH).ceil().max(0.0) as usize).min(self.rows);
        for r in r0..r1 {
            for c in c0..c1 {
                let d = self.centre(c, r) - p;
                let k = d.length_sq() / (sigma * sigma);
                self.add(r * self.cols + c, light * (-k).exp(), hue);
            }
        }
    }

    /// The squares lit, as the lightwave lights its own: a 2 point square
    /// where the light passes the square's place in the dither, a faint
    /// dot where it nearly does, a soft halo; colour from the ring of
    /// hues, a little whiter where brightest, cut to a few levels.
    fn mesh(&self, area: Rect, radius: f32, dark: bool) -> Mesh {
        let hues: [Lab; 7] = self.palette.map(to_lab);
        let white: Lab = [0.98, 0.0, 0.0];
        let mut mesh = Mesh::default();
        for r in 0..self.rows {
            for c in 0..self.cols {
                let i = r * self.cols + c;
                let total = self.light[i];
                if total <= 0.0005 {
                    continue;
                }
                let corner = self.origin + vec2(c as f32 * PITCH, r as f32 * PITCH);
                if inside(area, radius, corner + vec2(CELL / 2.0, CELL / 2.0)) < 0.0 {
                    continue;
                }
                let (cx, cy) = (c as i32, r as i32);
                let lifted = if total > 0.004 { (total.powf(LIFT.0) * LIFT.1).min(1.0) } else { 0.0 };
                let own = clamp01(place(cx, cy) + 0.03125 + (chance(cx, cy) - 0.5) * 0.1);
                let on = lifted >= own * CUT.0 + CUT.1;
                if lifted <= 0.0 {
                    continue;
                }
                let mut lab = ring_at(&hues, self.hue[i]);
                lab[1] *= 1.25;
                lab[2] *= 1.25;
                lab = mix3(lab, white, self.whiten * total.powi(3));
                if dark {
                    lab[0] = 0.22 + 0.57 * lab[0];
                }
                let rgb = from_lab(lab).map(|v| ((v * LEVELS + own).floor().min(LEVELS) / LEVELS * 255.0) as u8);
                let halo = HALO * lifted * if on { 0.0 } else { 1.0 };
                if halo > 0.004 {
                    mesh.add_colored_rect(Rect::from_min_size(corner, vec2(PITCH, PITCH)), Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], (halo * 255.0) as u8));
                }
                if on {
                    mesh.add_colored_rect(Rect::from_min_size(corner, vec2(CELL, CELL)), Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                } else if lifted >= LEAST {
                    let at = corner + vec2((CELL - GHOST_SIZE) / 2.0, (CELL - GHOST_SIZE) / 2.0);
                    mesh.add_colored_rect(Rect::from_min_size(at, vec2(GHOST_SIZE, GHOST_SIZE)), Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], (GHOST * 255.0) as u8));
                }
            }
        }
        mesh
    }
}

// ------------------------------------------------------------ presence

const PINGS_RUN: f32 = 4.4;
/// How far apart the ripples are, in points, and how fast they spread.
const RIPPLE: f32 = 26.0;
const RIPPLE_SPEED: f32 = 70.0;
/// How many times the sound bounces between the row's top and bottom:
/// each bounce is one more mirror image of the switch on each side.
const BOUNCES: i32 = 2;
/// How much each bounce is quieter than the one before.
const BOUNCE_LOSS: f32 = 0.6;
/// How far the noise pushes the ripples about, in points.
const WARP: f32 = 22.0;
/// The ripples' front and back (as the waves'): the back's way is the
/// front's to this power, so they stretch over nearly the whole row.
const ECHO_EASE: f32 = 3.6;
const ECHO_LAG: f32 = 9.0;
/// How soft the front and back are, in points.
const ECHO_SOFT: f32 = 34.0;
/// How much rounder the rings are drawn than they are, so they still
/// curve on a row far wider than it is tall.
const ECHO_BOW: f32 = 3.5;

fn pings(grid: &mut Grid, from: Pos2, t: f32) {
    let h = grid.rows as f32 * PITCH;
    let (top, bottom) = (grid.origin.y, grid.origin.y + h);
    let part = clamp01(t / PINGS_RUN);
    let grows = swell(part);
    // the farthest any square is from the switch
    let far = (from.x - grid.origin.x).hypot(h * ECHO_BOW) + ECHO_SOFT * 2.0;
    let front_g = 1.0 - (1.0 - part).powf(ECHO_EASE);
    let front = far * front_g;
    let back = far * front_g.powf(ECHO_LAG);
    // the switch and its mirror images in the top and bottom edges
    let mut sources = vec![(from.y, 1.0f32)];
    let mut loud = 1.0;
    for n in 1..=BOUNCES {
        loud *= BOUNCE_LOSS;
        // reflections alternate between the two walls
        let (mut up, mut down) = (from.y, from.y);
        for k in 0..n {
            if k % 2 == 0 { up = 2.0 * top - up; down = 2.0 * bottom - down; } else { up = 2.0 * bottom - up; down = 2.0 * top - down; }
        }
        sources.push((up, loud));
        sources.push((down, loud));
    }
    let total: f32 = sources.iter().map(|s| s.1).sum();
    for r in 0..grid.rows {
        for c in 0..grid.cols {
            let p = grid.centre(c, r);
            let d = (p.x - from.x).hypot((p.y - from.y) * ECHO_BOW);
            // the noise that tears the rings: Voronoi and drifting sines
            let v = cells(p.x * 0.03 + t * 0.4, p.y * 0.06, t * 1.5);
            let warp = WARP * (v - 0.5) + 6.0 * (p.y * 0.12 + p.x * 0.02 - t * 2.3).sin() + 4.0 * (p.x * 0.045 + t * 1.7).sin();
            let dw = d + warp;
            let band = ramp(back - ECHO_SOFT, back + ECHO_SOFT, dw) * (1.0 - ramp(front - ECHO_SOFT, front + ECHO_SOFT, dw));
            if band <= 0.001 {
                continue;
            }
            // the ripples from every source, crossing
            let mut sum = 0.0;
            for &(sy, loud) in &sources {
                let ds = (p.x - from.x).hypot((p.y - sy) * ECHO_BOW) + warp;
                sum += loud * (TAU * (ds - t * RIPPLE_SPEED) / RIPPLE).sin();
            }
            let beat = 0.5 + 0.5 * sum / total;
            // sharpen the crests, and let the noise break them into lumps
            let lit = smooth((beat * (0.65 + 0.7 * v) - 0.35) / 0.5);
            // brightest just behind the front, as the waves are
            let near_front = 0.55 + 0.45 * ramp(back, front, dw);
            let light = lit * band * near_front * grows.powf(0.3);
            grid.add(r * grid.cols + c, light, dw * 0.0018 + beat * 0.3 + v * 0.25 - t * 0.15);
        }
    }
}

// ------------------------------------------------------------ messages

const WAVES_RUN: f32 = 4.4;
/// The band's front and back: how sharply each eases. The back leaves
/// far later than the front (its way is the front's to this power), so
/// the band stretches over nearly the whole row before it closes.
const FRONT_EASE: f32 = 4.0;
const BACK_LAG: f32 = 10.0;
/// How ragged the band's ends are, in points, and how soft.
const FRAY: f32 = 60.0;
const SOFT: f32 = 26.0;
/// The ground's scale: points to one of the backdrop's squares.
const GROUND: f32 = 7.0;
/// How fast the swells roll.
const ROLL: f32 = 1.6;

/// Fractional part.
fn fract(x: f32) -> f32 {
    x - x.floor()
}

/// A steady pseudo-random point in the unit square for a cell (the
/// backdrop's `sq_hash`).
fn hash2(x: f32, y: f32) -> (f32, f32) {
    (fract((x * 127.1 + y * 311.7).sin() * 43758.547), fract((x * 269.5 + y * 183.3).sin() * 43758.547))
}

/// Voronoi noise: how far the nearest of a field of drifting points is
/// (the backdrop's `sq_cells`).
fn cells(x: f32, y: f32, t: f32) -> f32 {
    let (ix, iy, fx, fy) = (x.floor(), y.floor(), fract(x), fract(y));
    let mut best = 8.0f32;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (gx, gy) = (dx as f32, dy as f32);
            let (hx, hy) = hash2(ix + gx, iy + gy);
            let (ox, oy) = (0.5 + 0.5 * (t + TAU * hx).sin(), 0.5 + 0.5 * (t + TAU * hy).sin());
            let (rx, ry) = (gx + ox - fx, gy + oy - fy);
            best = best.min(rx * rx + ry * ry);
        }
    }
    best.sqrt()
}

/// The backdrop's ground, 0 dark to 1 lit, at `(x, y)` in its squares:
/// swells rolling one way, their crests pushed about and added to by
/// Voronoi noise, the ground under them bent by several sines. Gives
/// the light and the noise (for the hue).
fn ground(x: f32, y: f32, t: f32) -> (f32, f32) {
    // they roll from the switch, right to left
    let along = -x * 0.8 + y * 0.6;
    let side = x * 0.6 + y * 0.8;
    let across = side + 5.0 * (along * 0.04 - t * 0.35).sin() + 2.5 * (along * 0.1 + t * 0.6 + 2.0).sin();
    let bend = 8.0 * (across * 0.045 + t * 0.4).sin() + 4.5 * (across * 0.11 - t * 0.7 + 1.7).sin() + 2.5 * (across * 0.23 + t * 1.1 + 4.1).sin() + 3.0 * (along * 0.05 + across * 0.03 + t * 0.3).sin();
    let v = cells((along + bend) * 0.13 - t * 0.5, across * 0.075, t * 1.3);
    let w = cells(along * 0.05 + 7.0, across * 0.04 - t * 0.2, t * 0.7);
    let phase = (along + bend) * 0.2 - t * 2.0 + 3.2 * v;
    let swell = 0.5 + 0.5 * (0.7 * phase.sin() + 0.3 * (phase * 1.7 + 2.0 * w).sin());
    (clamp01(0.5 * swell + 0.75 * v * (0.4 + 0.6 * swell) + 0.25 * w - 0.12), v)
}

fn waves(grid: &mut Grid, from: Pos2, t: f32) {
    let h = grid.rows as f32 * PITCH;
    let part = clamp01(t / WAVES_RUN);
    // the front races to the far end; the back leaves late and catches up
    let left = grid.origin.x - FRAY - SOFT;
    let way = from.x - left;
    let front_g = 1.0 - (1.0 - part).powf(FRONT_EASE);
    let front = from.x - way * front_g;
    let back = from.x - way * front_g.powf(BACK_LAG);
    // the wave's rule, for its height and light: up to the whole row's height midway
    let grows = swell(part);
    let middle = grid.origin.y + h / 2.0;
    let half = h / 2.0 * (0.25 + 0.85 * grows);
    let roll = t * ROLL;
    for r in 0..grid.rows {
        for c in 0..grid.cols {
            let p = grid.centre(c, r);
            // the band's ends fray with the noise, so they are never straight
            let (gx, gy) = (p.x / GROUND, p.y / GROUND);
            let fray = FRAY * (cells(gx * 0.18, gy * 0.18 + t * 0.6, t * 1.7) - 0.5);
            let x = p.x + fray;
            let inside_band = ramp(front - SOFT, front + SOFT, x) * (1.0 - ramp(back - SOFT, back + SOFT, x));
            let tall = 1.0 - ramp(half * 0.6, half, (p.y - middle).abs() + fray * 0.25);
            let mask = inside_band * tall;
            if mask <= 0.001 {
                continue;
            }
            let (lit, v) = ground(gx, gy, roll);
            let light = smooth((lit - 0.18) / 0.55) * mask * grows.powf(0.3);
            grid.add(r * grid.cols + c, light, p.x * 0.0012 + v * 0.35 - t * 0.12);
        }
    }
}

// ------------------------------------------------------------ locked

const DENIED_RUN: f32 = 3.0;
/// The reds it is drawn in, a ring as the lightwave's hues are: blood,
/// crimson, scarlet, ember, rose, wine, vermilion.
static REDS: [[u8; 3]; 7] = [[150, 12, 28], [220, 22, 60], [255, 40, 18], [255, 96, 64], [238, 66, 96], [118, 8, 24], [255, 70, 36]];
/// The plate's lower mode as it starts, how far its pitch slides up, and
/// how far above it the other mode stays (never 0: two equal modes cancel
/// everywhere and the whole plate would light).
const MODE: f32 = 1.6;
const SLIDE: f32 = 2.2;
const STEP: f32 = 1.5;
/// How thick the lines of sand are (in the figure's own units).
const SAND: f32 = 0.17;
/// The buzz: how far the plate trembles, in plate widths, how fast, and
/// how soon it dies away.
const BUZZ: f32 = 0.035;
const BUZZ_HZ: f32 = 14.0;
const BUZZ_FADE: f32 = 2.2;

fn denied(grid: &mut Grid, from: Pos2, t: f32) {
    (grid.palette, grid.whiten) = (&REDS, 0.18);
    let h = grid.rows as f32 * PITCH;
    let top = grid.origin.y;
    let part = clamp01(t / DENIED_RUN);
    // the wave's rule: the plate spreads from the switch over most of the
    // row, then draws back into it
    let grows = swell(part);
    let reach = (from.x - grid.origin.x) * (0.12 + 0.88 * grows) + PITCH;
    // the pitch slides up, so the figure breaks and forms anew
    let n = MODE + SLIDE * smooth(part);
    let m = n + STEP;
    let buzz = BUZZ * (-t * BUZZ_FADE).exp();
    for r in 0..grid.rows {
        for c in 0..grid.cols {
            let p = grid.centre(c, r);
            // the plate's square is the row's height each way, so its
            // figure comes out square and repeats along the row; `along`
            // is how far across the plate's reach a square is
            let v = (p.y - top) / h;
            let u = (from.x - p.x) / h + buzz * (TAU * BUZZ_HZ * t + v * 9.0).sin() * (from.x - grid.origin.x) / h;
            let along = (from.x - p.x) / reach;
            let edge = ramp(-0.12, 0.0, along) * (1.0 - ramp(0.72, 1.0, along));
            if edge <= 0.001 {
                continue;
            }
            let pi = std::f32::consts::PI;
            let f = (n * pi * u).cos() * (m * pi * v).cos() - (m * pi * u).cos() * (n * pi * v).cos();
            // sand on the still lines, a faint glow where the plate moves
            let sand = (-(f / SAND).powi(2)).exp();
            let glow = 0.12 * (1.0 - f.abs().min(1.0));
            let light = (sand * 0.95 + glow) * edge * grows.powf(0.4);
            grid.add(r * grid.cols + c, light, along * 0.55 + f * 0.12 + t * 0.08);
        }
    }
}

// ------------------------------------------------------------ the others

const BLOOM_RUN: f32 = 3.4;
const SEEDS: usize = 260;
/// The golden angle, in radians.
const GOLDEN: f32 = 2.399_963;

fn bloom(grid: &mut Grid, from: Pos2, t: f32) {
    let h = grid.rows as f32 * PITCH;
    // across a long, low row the spiral is drawn wide
    let spread = h * 0.11;
    let wide = 3.4;
    // the wave's rule: the spiral opens out, then closes up again at the end
    let grows = swell(t / BLOOM_RUN);
    for n in 0..SEEDS {
        let share = n as f32 / SEEDS as f32;
        // seeds come out in order over the first two seconds
        let born = share * 2.0;
        if t < born {
            break;
        }
        let grown = ramp(born, born + 0.35, t);
        let r = spread * (n as f32).sqrt() * (0.6 + 0.4 * grown) * (0.25 + 0.75 * grows);
        let a = n as f32 * GOLDEN + t * 0.35;
        let p = from + vec2(-r * a.cos().abs() * wide, r * a.sin());
        let breath = 0.75 + 0.25 * (t * 4.0 - share * 9.0).sin();
        grid.splat(p, (1.4 + 1.8 * grown) * (0.4 + 0.6 * grows), grows.sqrt() * grown * breath * (1.0 - 0.45 * share), share * 1.4 + t * 0.12);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    /// The locked one is all reds: every hue of its ring is red, well
    /// ahead of green and blue.
    #[test]
    fn the_locked_one_is_red() {
        for [r, g, b] in REDS {
            assert!(r >= 110 && u16::from(r) > 2 * u16::from(g.max(b)) - 30, "{r} {g} {b}");
        }
        let mut grid = Grid::new(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 60.0)));
        denied(&mut grid, pos2(380.0, 30.0), 1.0);
        assert!(std::ptr::eq(grid.palette, &REDS));
    }

    #[test]
    fn each_experiment_has_its_own() {
        let all = ["ambient", "presence", "messages", "anything new"].map(Effect::of);
        for (i, a) in all.iter().enumerate() {
            assert!(all.iter().skip(i + 1).all(|b| b != a), "{all:?}");
        }
        assert_eq!(Effect::of("ambient"), Effect::Lightwave);
    }

    /// The wave's rule: nothing at the ends, largest a little before midway.
    #[test]
    fn the_swell_grows_then_shrinks() {
        assert!(swell(0.0) < 1e-4 && swell(1.0) < 1e-4);
        let (at, top) = (0..=100).map(|i| (i, swell(i as f32 / 100.0))).fold((0, 0.0f32), |a, b| if b.1 > a.1 { b } else { a });
        assert!((top - 1.0).abs() < 0.01, "{top}");
        assert!((20..=50).contains(&at), "{at}");
    }

    #[test]
    fn each_lights_the_row_midway_and_nothing_after() {
        let area = Rect::from_min_size(Pos2::ZERO, vec2(900.0, 70.0));
        let key = Rect::from_center_size(pos2(860.0, 35.0), vec2(40.0, 22.0));
        for e in [Effect::Pings, Effect::Waves, Effect::Bloom, Effect::Denied] {
            let mut grid = Grid::new(area);
            match e {
                Effect::Pings => pings(&mut grid, key.center(), e.run() * 0.4),
                Effect::Waves => waves(&mut grid, key.center(), e.run() * 0.4),
                Effect::Denied => denied(&mut grid, key.center(), e.run() * 0.4),
                _ => bloom(&mut grid, key.center(), e.run() * 0.4),
            }
            assert!(!grid.mesh(area, 14.0, true).is_empty(), "{e:?} lit nothing");
            let mut late = Grid::new(area);
            match e {
                Effect::Pings => pings(&mut late, key.center(), e.run() - 0.001),
                Effect::Waves => waves(&mut late, key.center(), e.run() - 0.001),
                Effect::Denied => denied(&mut late, key.center(), e.run() - 0.001),
                _ => bloom(&mut late, key.center(), e.run() - 0.001),
            }
            assert!(late.light.iter().all(|l| *l < 0.05), "{e:?} still lit at its end");
        }
    }
}

/// Frames of each animation as pictures, to look at by eye:
/// `HYRUST_EFFECT_FRAMES=<dir> cargo test -p hyrust-app effect_frames -- --ignored`.
#[cfg(test)]
mod frames {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    #[ignore]
    fn effect_frames() {
        let Ok(dir) = std::env::var("HYRUST_EFFECT_FRAMES") else { return };
        let (w, h) = (900u32, 76u32);
        let area = Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32));
        let key = Rect::from_center_size(pos2(860.0, 38.0), vec2(40.0, 22.0));
        for e in [Effect::Lightwave, Effect::Pings, Effect::Waves, Effect::Bloom, Effect::Denied] {
            // six moments down one picture
            let mut img = image::RgbaImage::from_pixel(w, h * 6, image::Rgba([24, 25, 32, 255]));
            for k in 0..6 {
                let t = e.run() * (0.08 + 0.16 * k as f32);
                let mesh = if e == Effect::Lightwave {
                    lightwave::mesh_for_test(area, 14.0, key, t)
                } else {
                    let mut g = Grid::new(area);
                    match e {
                        Effect::Pings => pings(&mut g, key.center(), t),
                        Effect::Waves => waves(&mut g, key.center(), t),
                        Effect::Denied => denied(&mut g, key.center(), t),
                        _ => bloom(&mut g, key.center(), t),
                    }
                    g.mesh(area, 14.0, true)
                };
                for quad in mesh.vertices.chunks(4) {
                    // the square's corners, whatever order they are kept in
                    let min = quad.iter().fold(quad[0].pos, |m, v| m.min(v.pos));
                    let max = quad.iter().fold(quad[0].pos, |m, v| m.max(v.pos));
                    let c = quad[0].color;
                    let a = f32::from(c.a()) / 255.0;
                    for y in min.y.max(0.0) as u32..(max.y.ceil() as u32).min(h) {
                        for x in min.x.max(0.0) as u32..(max.x.ceil() as u32).min(w) {
                            let px = img.get_pixel_mut(x, y + k * h);
                            // premultiplied, as egui keeps colours
                            for (i, v) in [c.r(), c.g(), c.b()].into_iter().enumerate() {
                                px.0[i] = (f32::from(v) + f32::from(px.0[i]) * (1.0 - a)).min(255.0) as u8;
                            }
                        }
                    }
                }
            }
            img.save(format!("{dir}/{e:?}.png")).unwrap();
        }
    }
}
