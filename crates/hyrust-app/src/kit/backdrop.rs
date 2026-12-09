//! The ground of the connection pages: a grid of small squares that
//! shimmers in waves, and parts around the pointer. The owner asked for it
//! (2026-12-08): "a grid of small squares", animated by noise ("voronoi
//! or other things"; Voronoi alone looked like circles and waves alone like
//! lines, so it is waves broken up by Voronoi), and under the pointer "the squares uniformly
//! separate in a bubble away from the cursor with the distance between
//! squares greater closer to the mouse". No web page has it.
//!
//! It is one shader ([`super::shader`]). Every square keeps its size; only
//! where it is drawn changes. A square at rest `r` from the pointer is
//! drawn at `r * (1 + SPREAD * (1 - r / REACH)^2)`, so squares are furthest
//! apart at the pointer, and from `REACH` outward nothing moves.

use eframe::egui::{Color32, Id, Pos2, Rect, Ui};

use super::paint::fade;
use super::shader::{self, Draw, Effect, rgba};
use super::tokens::tokens;

/// From one square to the next, and a square's side, in points.
const PITCH: f32 = 22.0;
const SIDE: f32 = 9.0;
/// How far from the pointer squares move, and how much further apart the
/// ones at the pointer are (0.9: nearly twice).
const REACH: f32 = 210.0;
const SPREAD: f32 = 0.9;
/// How fast the waves roll.
const SPEED: f32 = 0.45;

/// `a` is a resting square's colour and `b` a lit one's; `c` is the
/// pointer (x, y), how open the bubble is (0 to 1) and its reach; `d` is
/// the pitch, the side, the spread and the speed.
const SQUARES: &str = r#"
fn sq_hash(p: vec2<f32>) -> vec2<f32> {
    let q = vec2<f32>(dot(p, vec2<f32>(127.1, 311.7)), dot(p, vec2<f32>(269.5, 183.3)));
    return fract(sin(q) * 43758.5453);
}

// Voronoi noise: how far the nearest of a field of drifting points is
fn sq_cells(x: vec2<f32>, t: f32) -> f32 {
    let i = floor(x);
    let f = fract(x);
    var best = 8.0;
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let g = vec2<f32>(f32(dx), f32(dy));
            let o = 0.5 + 0.5 * sin(vec2<f32>(t) + 6.2831853 * sq_hash(i + g));
            let r = g + o - f;
            best = min(best, dot(r, r));
        }
    }
    return sqrt(best);
}

// Waves broken up by Voronoi noise, 0 dark to 1 lit. `x` is in squares.
// The swells roll one way; the noise is measured along and across that
// way (its cells longer along the crests, and carried with the swell),
// pushes each crest forward and back, and is added on top, so a crest is
// a ragged, shifting band and not a line; the ground under it all is
// bent by several sines, so the bands wind.
fn sq_waves(x: vec2<f32>, t: f32) -> f32 {
    let way = vec2<f32>(0.8, 0.6);
    let along = dot(x, way);
    let side = dot(x, vec2<f32>(-0.6, 0.8));
    // the crests snake: sines of unrelated lengths and speeds push the
    // ground sideways and forward, so no crest keeps a straight run
    let across = side + 5.0 * sin(along * 0.04 - t * 0.35) + 2.5 * sin(along * 0.1 + t * 0.6 + 2.0);
    let bend = 8.0 * sin(across * 0.045 + t * 0.4) + 4.5 * sin(across * 0.11 - t * 0.7 + 1.7) + 2.5 * sin(across * 0.23 + t * 1.1 + 4.1) + 3.0 * sin(along * 0.05 + across * 0.03 + t * 0.3);
    let v = sq_cells(vec2<f32>((along + bend) * 0.13 - t * 0.5, across * 0.075), t * 1.3);
    let w = sq_cells(vec2<f32>(along * 0.05 + 7.0, across * 0.04 - t * 0.2), t * 0.7);
    let phase = (along + bend) * 0.2 - t * 2.0 + 3.2 * v;
    let swell = 0.5 + 0.5 * (0.7 * sin(phase) + 0.3 * sin(phase * 1.7 + 2.0 * w));
    return clamp(0.5 * swell + 0.75 * v * (0.4 + 0.6 * swell) + 0.25 * w - 0.12, 0.0, 1.0);
}

// how much further from the pointer something `r` away is drawn
fn sq_scale(r: f32) -> f32 {
    let k = 1.0 - min(r / u.c.w, 1.0);
    return 1.0 + u.d.z * u.c.z * k * k;
}

fn effect(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
    let pitch = u.d.x;
    let m = u.c.xy;
    // undo the push, near enough, to find the squares that can reach here
    var q = p;
    for (var n = 0; n < 4; n++) {
        q = m + (p - m) / sq_scale(length(q - m));
    }
    let origin = size() * 0.5;
    let near = round((q - origin) / pitch);
    var colour = vec4<f32>(0.0);
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let id = near + vec2<f32>(f32(dx), f32(dy));
            let rest = origin + id * pitch;
            let away = length(rest - m);
            let at = m + (rest - m) * sq_scale(away);
            // the shimmer: waves, broken up by Voronoi noise
            let lit = smoothstep(0.38, 0.9, sq_waves(id, time() * u.d.w));
            let k = 1.0 - min(away / u.c.w, 1.0);
            let lift = k * k * u.c.z;
            let half = u.d.y * 0.5 * (0.72 + 0.28 * lit);
            let round_ = 2.0;
            let e = abs(p - at) - vec2<f32>(half - round_);
            let dist = length(max(e, vec2<f32>(0.0))) + min(max(e.x, e.y), 0.0) - round_;
            let cover = clamp(0.5 - dist * u.misc.y, 0.0, 1.0);
            let tone = mix(u.a, u.b, clamp(lit * 0.55 + lift * 0.8, 0.0, 1.0));
            colour = max(colour, tone * cover * (0.22 + 0.43 * lit + 0.35 * lift));
        }
    }
    return colour;
}
"#;

/// Paint the squares over `rect`, the lit ones in `lit`. The bubble
/// opens under the pointer wherever it is over `rect`, on the ground or
/// on a card over it, and closes where it last was when the pointer
/// leaves. Gives `false`, having drawn nothing, where there are no
/// shaders.
pub fn squares(ui: &Ui, rect: Rect, lit: Color32) -> bool {
    let ctx = ui.ctx();
    let id = Id::unique("hyrust_backdrop");
    let effect = match ctx.data(|d| d.get_temp::<Option<Effect>>(id)) {
        Some(effect) => effect,
        None => {
            let effect = shader::register(ctx, "hyrust_squares", SQUARES);
            ctx.data_mut(|d| d.insert_temp(id, effect));
            effect
        }
    };
    let Some(effect) = effect else { return false };
    let t = tokens(ctx);
    let pointer = ctx.pointer_hover_pos().filter(|p| rect.contains(*p));
    let at = match pointer {
        Some(p) => {
            ctx.data_mut(|d| d.insert_temp(id.with("at"), p));
            p
        }
        None => ctx.data(|d| d.get_temp::<Pos2>(id.with("at"))).unwrap_or(rect.center()),
    };
    let open = fade(ctx, id.with("open"), pointer.is_some(), 0.3);
    let draw = Draw { a: rgba(t.line_strong), b: rgba(lit), c: [at.x - rect.left(), at.y - rect.top(), open, REACH], d: [PITCH, SIDE, SPREAD, SPEED], animated: true, ..Draw::new(effect) };
    shader::paint(ui.painter(), rect, draw)
}
