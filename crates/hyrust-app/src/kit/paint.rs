//! What CSS draws for free and egui does not: gradient fills on rounded
//! shapes, layered box shadows, focus rings, and timed transitions.

use eframe::egui::epaint::{Mesh, RectShape, Shadow};
use eframe::egui::{Color32, Context, Id, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, vec2};

use super::tokens::Shade;

/// CSS's `ease`, the default timing of a `transition`.
pub const EASE: [f32; 4] = [0.25, 0.1, 0.25, 1.0];
/// The segmented control's thumb: `cubic-bezier(0.2, 0.7, 0.2, 1)`.
pub const SLIDE: [f32; 4] = [0.2, 0.7, 0.2, 1.0];
/// The time most controls take to change colour (`transition: … 0.12s`).
pub const QUICK: f32 = 0.12;

/// `cubic-bezier(x1, y1, x2, y2)` at time `t` (0 to 1).
pub fn bezier([x1, y1, x2, y2]: [f32; 4], t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let curve = |a: f32, b: f32, s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    // find the curve parameter whose x is t: x is monotonic, so bisect
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.0;
        if curve(x1, x2, mid) < t { lo = mid } else { hi = mid }
    }
    curve(y1, y2, (lo + hi) / 2.0)
}

#[derive(Clone, Copy)]
struct Run {
    from: f32,
    to: f32,
    start: f64,
}

/// A CSS transition on one number: gives the value now as it moves to
/// `target` over `seconds` with `easing`, restarting from wherever it is
/// when the target changes. The first call starts at the target.
pub fn transition(ctx: &Context, id: Id, target: f32, seconds: f32, easing: [f32; 4]) -> f32 {
    let now = ctx.input(|i| i.time);
    let at = |r: Run| {
        let t = ((now - r.start) as f32 / seconds).clamp(0.0, 1.0);
        r.from + (r.to - r.from) * bezier(easing, t)
    };
    let mut run = ctx.data(|d| d.get_temp::<Run>(id)).unwrap_or(Run { from: target, to: target, start: now - seconds as f64 });
    if run.to != target {
        run = Run { from: at(run), to: target, start: now };
    }
    ctx.data_mut(|d| d.insert_temp(id, run));
    if (now - run.start) < seconds as f64 {
        ctx.request_repaint();
    }
    at(run)
}

/// A transition between off (0) and on (1).
pub fn fade(ctx: &Context, id: Id, on: bool, seconds: f32) -> f32 {
    transition(ctx, id, if on { 1.0 } else { 0.0 }, seconds, EASE)
}

/// `linear-gradient(90deg, color-mix(tint strength, transparent),
/// transparent reach)`: a state's colour washing in from the left of a
/// row and gone by `reach` of its width. How a row says its state: never
/// a dot, never a strip down its edge.
pub fn wash(painter: &Painter, rect: Rect, radius: f32, tint: Color32, strength: f32, reach: f32) {
    let from = super::tokens::mix(tint, strength, Color32::TRANSPARENT);
    let width = (rect.width() * reach).max(1.0);
    gradient_by(painter, rect, radius, |p| lerp(from, Color32::TRANSPARENT, (p.x - rect.left()) / width));
}

/// Between two colours, `t` from 0 to 1.
pub fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    super::tokens::mix(b, t.clamp(0.0, 1.0), a)
}

/// The outline of a rounded rectangle, clockwise from the top-left
/// corner's left end, with each point's outward normal. `radii` are the
/// corners in CSS order: top left, top right, bottom right, bottom left.
fn outline(rect: Rect, radii: [f32; 4]) -> Vec<(Pos2, Vec2)> {
    let most = (rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    let starts = [std::f32::consts::PI, 1.5 * std::f32::consts::PI, 0.0, 0.5 * std::f32::consts::PI];
    let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
    // towards the inside from each corner
    let inward = [vec2(1.0, 1.0), vec2(-1.0, 1.0), vec2(-1.0, -1.0), vec2(1.0, -1.0)];
    let mut out = Vec::new();
    for i in 0..4 {
        let r = radii[i].min(most).max(0.0);
        if r <= 0.01 {
            // a square corner: one point, its normal along the diagonal
            out.push((corners[i], -inward[i] * std::f32::consts::FRAC_1_SQRT_2));
            continue;
        }
        // about one point per pixel and a half of arc, as the tessellator does
        let steps = ((r * std::f32::consts::FRAC_PI_2 / 1.5).ceil() as usize).clamp(4, 32);
        let centre = corners[i] + inward[i] * r;
        for k in 0..=steps {
            let a = starts[i] + std::f32::consts::FRAC_PI_2 * k as f32 / steps as f32;
            let n = vec2(a.cos(), a.sin());
            out.push((centre + n * r, n));
        }
    }
    out
}

/// A soft round glow: `colour` at `alpha` in the middle, fading to nothing
/// at `reach` (a CSS `radial-gradient(circle, colour, transparent)` with a
/// smooth falloff). Rings of vertices, so the fade is round, not a cone.
pub fn glow(painter: &Painter, centre: Pos2, reach: f32, colour: Color32, alpha: f32) {
    const RINGS: u32 = 14;
    const SIDES: u32 = 64;
    let at = |k: u32| {
        let x = k as f32 / RINGS as f32;
        let a = alpha.clamp(0.0, 1.0) * (1.0 - x).powi(2) * (1.0 + 2.0 * x);
        Color32::from_rgba_unmultiplied(colour.r(), colour.g(), colour.b(), (a * 255.0).round() as u8)
    };
    let mut mesh = Mesh::default();
    mesh.colored_vertex(centre, at(0));
    for k in 1..=RINGS {
        let r = reach * k as f32 / RINGS as f32;
        for i in 0..SIDES {
            let a = std::f32::consts::TAU * i as f32 / SIDES as f32;
            mesh.colored_vertex(centre + vec2(a.cos(), a.sin()) * r, at(k));
        }
    }
    let ring = |k: u32, i: u32| 1 + (k - 1) * SIDES + i % SIDES;
    for i in 0..SIDES {
        mesh.add_triangle(0, ring(1, i), ring(1, i + 1));
    }
    for k in 1..RINGS {
        for i in 0..SIDES {
            let (a, b, c, d) = (ring(k, i), ring(k, i + 1), ring(k + 1, i), ring(k + 1, i + 1));
            mesh.add_triangle(a, c, d);
            mesh.add_triangle(a, d, b);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// `linear-gradient(<angle>, from, to)` filling a rounded rectangle, with
/// anti-aliased edges. `degrees` is the CSS angle: 135 runs from the top
/// left to the bottom right, 90 from left to right, 180 from top to bottom.
pub fn gradient(painter: &Painter, rect: Rect, radius: f32, degrees: f32, from: Color32, to: Color32) {
    let a = degrees.to_radians();
    let dir = vec2(a.sin(), -a.cos());
    // the gradient line's length, as CSS defines it
    let len = (rect.width() * dir.x.abs() + rect.height() * dir.y.abs()).max(0.001);
    let centre = rect.center();
    gradient_by(painter, rect, radius, |p| lerp(from, to, (p - centre).dot(dir) / len + 0.5));
}

/// An SVG `linearGradient` from (0, 0) to (1, 1) of the shape's own box:
/// corner to corner, whatever the shape's proportions.
pub fn gradient_to_corner(painter: &Painter, rect: Rect, radius: f32, from: Color32, to: Color32) {
    gradient_by(painter, rect, radius, |p| lerp(from, to, ((p.x - rect.left()) / rect.width() + (p.y - rect.top()) / rect.height()) / 2.0));
}

/// A rounded rectangle whose colour at each point `colour` gives, with
/// anti-aliased edges.
pub fn gradient_by(painter: &Painter, rect: Rect, radius: f32, colour: impl Fn(Pos2) -> Color32) {
    gradient_corners(painter, rect, [radius; 4], colour);
}

/// [`gradient_by`] with a radius for each corner, in CSS order: top left,
/// top right, bottom right, bottom left.
pub fn gradient_corners(painter: &Painter, rect: Rect, radii: [f32; 4], colour: impl Fn(Pos2) -> Color32) {
    painter.add(gradient_mesh(painter.ctx().pixels_per_point(), rect, radii, colour));
}

/// [`gradient_corners`] as a shape, to set into a place kept under what is
/// drawn after it.
pub fn gradient_corners_shape(ctx: &eframe::egui::Context, rect: Rect, radii: [f32; 4], colour: impl Fn(Pos2) -> Color32) -> Shape {
    gradient_mesh(ctx.pixels_per_point(), rect, radii, colour)
}

/// [`gradient`] as a shape, to set into a place kept under what is drawn
/// after it.
pub fn gradient_shape(ctx: &eframe::egui::Context, rect: Rect, radius: f32, degrees: f32, from: Color32, to: Color32) -> Shape {
    let a = degrees.to_radians();
    let dir = vec2(a.sin(), -a.cos());
    let len = (rect.width() * dir.x.abs() + rect.height() * dir.y.abs()).max(0.001);
    let centre = rect.center();
    gradient_mesh(ctx.pixels_per_point(), rect, [radius; 4], |p| lerp(from, to, (p - centre).dot(dir) / len + 0.5))
}

fn gradient_mesh(pixels_per_point: f32, rect: Rect, radii: [f32; 4], colour: impl Fn(Pos2) -> Color32) -> Shape {
    let centre = rect.center();
    // half a pixel of feathering either side of the edge
    let feather = 0.5 / pixels_per_point;
    let ring = outline(rect, radii);
    let n = ring.len() as u32;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(centre, colour(centre));
    for (p, normal) in &ring {
        let inner = *p - *normal * feather;
        mesh.colored_vertex(inner, colour(inner));
        mesh.colored_vertex(*p + *normal * feather, Color32::TRANSPARENT);
    }
    for i in 0..n {
        let j = (i + 1) % n;
        let (ia, oa, ib, ob) = (1 + 2 * i, 2 + 2 * i, 1 + 2 * j, 2 + 2 * j);
        mesh.add_triangle(0, ia, ib);
        mesh.add_triangle(ia, oa, ob);
        mesh.add_triangle(ia, ob, ib);
    }
    Shape::mesh(mesh)
}

/// One layer of a CSS `box-shadow` (no spread) under a rounded rectangle.
pub fn shadow_shape(rect: Rect, radius: f32, shade: Shade) -> Shape {
    // CSS's blur radius is twice the standard deviation of the blur; the
    // edge is soft over about twice the radius, which is egui's `blur`.
    let s = Shadow { offset: [0, shade.y.round() as i8], blur: (shade.blur * 2.0).round().min(255.0) as u8, spread: 0, color: shade.color };
    let shape: RectShape = s.as_shape(rect, corner(radius));
    shape.into()
}

pub fn shadow(painter: &Painter, rect: Rect, radius: f32, shade: Shade) {
    painter.add(shadow_shape(rect, radius, shade));
}

/// `box-shadow: 0 0 0 <width> colour`: the focus ring around a control.
pub fn ring_shape(rect: Rect, radius: f32, width: f32, color: Color32) -> Shape {
    RectShape::stroke(rect, corner(radius), Stroke::new(width, color), StrokeKind::Outside).into()
}

/// A corner radius for egui, which keeps them in a byte. A pill is any
/// radius of half the height or more.
pub fn corner(radius: f32) -> eframe::egui::CornerRadius {
    eframe::egui::CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8)
}

/// WGSL shader for the multicolored pastel favourite glow: uses the same
/// winding pastel rainbow waves as `kit::shimmer` with a smooth SDF halo
/// radiating behind a rounded rectangle (zero at the outer edge, so no
/// rectangular cutoff ever shows).
const SHIMMER_GLOW_WGSL: &str = r#"
fn sg_hsl(h_deg: f32, s: f32, l: f32) -> vec3<f32> {
    let h = h_deg - 360.0 * floor(h_deg / 360.0);
    let a = s * min(l, 1.0 - l);
    let k = vec3<f32>(0.0, 8.0, 4.0) + vec3<f32>(h / 30.0);
    let km = k - 12.0 * floor(k / 12.0);
    let m = min(km - vec3<f32>(3.0), vec3<f32>(9.0) - km);
    return vec3<f32>(l) - a * clamp(m, vec3<f32>(-1.0), vec3<f32>(1.0));
}

fn effect(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
    let spread = max(u.a.y, 1.0);
    let half = max(size() * 0.5 - vec2<f32>(spread), vec2<f32>(1.0));
    let r = min(u.a.x, min(half.x, half.y));
    let q = abs(p - size() * 0.5) - (half - vec2<f32>(r));
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;

    let t = time();
    let sp = p + u.b.xy;
    let x = sp.x * 0.011;
    let y = sp.y * 0.011;
    let bend = 0.9 * sin(x * 0.7 - t * 0.31 + y) + 0.5 * sin(x * 1.9 + t * 0.47 - y * 1.6);
    let deg = t * 24.0 + (x + bend) * 95.0 + 40.0 * sin(y * 2.0 + t * 0.8 + x);
    let sat = mix(0.72, 0.88, u.a.w);
    let lit = mix(0.54, 0.76, u.a.w);
    let col = sg_hsl(deg, sat, lit);

    let norm = clamp(d / spread, 0.0, 1.0);
    let halo = pow(1.0 - norm, 1.85) * exp(-norm * 1.15);
    let outside = smoothstep(-1.5, 0.5, d);
    let rim = exp(-pow((d - 0.5) / 1.8, 2.0)) * u.b.z;
    let alpha = clamp((halo * 0.78 * outside + rim * 0.52) * u.a.z, 0.0, 1.0);
    return vec4<f32>(col * alpha, alpha);
}
"#;

/// Paint an animated multicolored pastel glow radiating behind `rect`
/// (with corners of `radius`), using the same rolling wave colours as
/// `kit::shimmer`. Uses a WGSL fragment shader when `wgpu` is available,
/// falling back to a soft multi-ring egui mesh otherwise.
pub fn shimmer_glow(painter: &Painter, rect: Rect, radius: f32, spread: f32, strength: f32, seed: f32, dark: bool) {
    let ctx = painter.ctx();
    let outer = rect.expand(spread);
    if !ctx.input(|i| i.viewport().minimized.unwrap_or(false)) {
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
    }
    let id = Id::unique("hyrust_shimmer_glow_shader");
    let effect = match ctx.data(|d| d.get_temp::<Option<super::shader::Effect>>(id)) {
        Some(e) => e,
        None => {
            let e = super::shader::register(ctx, "hyrust_shimmer_glow", SHIMMER_GLOW_WGSL);
            ctx.data_mut(|d| d.insert_temp(id, e));
            e
        }
    };
    if let Some(effect) = effect {
        let draw = super::shader::Draw {
            a: [radius, spread, strength.clamp(0.0, 1.0), if dark { 1.0 } else { 0.0 }],
            b: [seed * 53.7, seed * 31.3, 0.85, 0.0],
            ..super::shader::Draw::new(effect)
        };
        if super::shader::paint(painter, outer, draw) {
            return;
        }
    }
    // Software / non-wgpu fallback: concentric feathered rings sampled with `kit::shimmer`.
    let time = ctx.input(|i| i.time) as f32;
    let ring_base = outline(rect, [radius; 4]);
    let n = ring_base.len() as u32;
    if n < 3 {
        return;
    }
    const RINGS: u32 = 6;
    let mut mesh = Mesh::default();
    let phase = vec2(seed * 53.7, seed * 31.3);
    for k in 0..=RINGS {
        let u = k as f32 / RINGS as f32;
        let dist = u * spread;
        let a = ((1.0 - u).powf(2.1) * (-u * 1.45).exp() * 0.58 * strength).clamp(0.0, 1.0);
        for (p, normal) in &ring_base {
            let pt = *p + *normal * dist;
            let base = super::chrome::shimmer(pt - rect.min + phase, time, dark);
            let col = Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), (a * 255.0).round() as u8);
            mesh.colored_vertex(pt, col);
        }
    }
    for k in 0..RINGS {
        for i in 0..n {
            let j = (i + 1) % n;
            let (a0, b0) = (k * n + i, k * n + j);
            let (a1, b1) = ((k + 1) * n + i, (k + 1) * n + j);
            mesh.add_triangle(a0, a1, b1);
            mesh.add_triangle(a0, b1, b0);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Paint a crisp, subtly animated multicolored iridescent border stroke
/// around `rect` (matching `shimmer_glow`), so a favourited cover sits
/// cleanly inside its glow.
pub fn shimmer_border(painter: &Painter, rect: Rect, radius: f32, width: f32, alpha: f32, seed: f32, dark: bool) {
    let ctx = painter.ctx();
    let time = ctx.input(|i| i.time) as f32;
    let ring = outline(rect, [radius; 4]);
    let n = ring.len() as u32;
    if n < 3 {
        return;
    }
    let feather = 0.5 / ctx.pixels_per_point().max(1.0);
    let half = width * 0.5;
    let phase = vec2(seed * 53.7, seed * 31.3);
    let mut mesh = Mesh::default();
    for (p, normal) in &ring {
        let base = super::chrome::shimmer(*p - rect.min + phase, time, dark);
        let col = Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), (alpha.clamp(0.0, 1.0) * 255.0).round() as u8);
        mesh.colored_vertex(*p - *normal * (half + feather), Color32::TRANSPARENT);
        mesh.colored_vertex(*p - *normal * half, col);
        mesh.colored_vertex(*p + *normal * half, col);
        mesh.colored_vertex(*p + *normal * (half + feather), Color32::TRANSPARENT);
    }
    for i in 0..n {
        let j = (i + 1) % n;
        for band in 0..3 {
            let (a0, a1) = (4 * i + band, 4 * i + band + 1);
            let (b0, b1) = (4 * j + band, 4 * j + band + 1);
            mesh.add_triangle(a0, a1, b1);
            mesh.add_triangle(a0, b1, b0);
        }
    }
    painter.add(Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_starts_and_ends_where_css_does() {
        assert!(bezier(EASE, 0.0).abs() < 1e-3);
        assert!((bezier(EASE, 1.0) - 1.0).abs() < 1e-3);
        // `ease` is past four fifths of the way at half time
        assert!((bezier(EASE, 0.5) - 0.8024).abs() < 5e-3);
    }

    #[test]
    fn an_outline_closes_on_the_rectangle() {
        let r = Rect::from_min_size(eframe::egui::pos2(10.0, 10.0), vec2(100.0, 30.0));
        let pts = outline(r, [999.0; 4]);
        assert!(pts.iter().all(|(p, _)| r.expand(0.01).contains(*p)));
        assert!(pts.iter().any(|(p, _)| (p.x - r.left()).abs() < 0.01));
        assert!(pts.iter().any(|(p, _)| (p.x - r.right()).abs() < 0.01));
    }
}
