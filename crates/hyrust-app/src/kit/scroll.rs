//! A page that scrolls on the app's ground, fading out at its top and
//! bottom as the web's does (`mask-image: linear-gradient(...)`): what
//! scrolls out goes transparent, so whatever is behind the page (the
//! ground, or the background pictures) shows through. egui's own fade
//! paints a bar of the ground colour over the content instead, which is a
//! dark band across a picture (the owner, 2026-12-09).
//!
//! egui has no masks, so the page's shapes are turned into triangles
//! here, cut along the two lines where the fades begin, and the corners
//! inside the fades are made as transparent as they are near the edge.

use eframe::egui::epaint::{ClippedShape, Mesh, Primitive, Vertex};
use eframe::egui::layers::ShapeIdx;
use eframe::egui::scroll_area::ScrollAreaOutput;
use eframe::egui::{Color32, Context, LayerId, Rect, ScrollArea, Shape, Ui, pos2};

/// A vertical scroll area filling the room, whose content fades out at
/// the top and the bottom. Scroll areas inside it fade as usual (into
/// their card's colour).
pub fn page<R>(ui: &mut Ui, salt: impl std::hash::Hash + std::fmt::Debug, body: impl FnOnce(&mut Ui) -> R) -> ScrollAreaOutput<R> {
    area(ui, ScrollArea::vertical().id_salt(salt).auto_shrink(false), body)
}

/// [`page`] for a vertical scroll area of the caller's. For anything read
/// on a ground of its own (a story's page): egui's fade would paint the
/// app's ground over it, which the booru's ambient colour made a red glow
/// (the owner, 2026-12-17).
pub fn area<R>(ui: &mut Ui, scroll: ScrollArea, body: impl FnOnce(&mut Ui) -> R) -> ScrollAreaOutput<R> {
    let layer = ui.layer_id();
    let fade = ui.spacing().scroll.fade;
    let start = ui.painter().add(Shape::Noop);
    let out = ui
        .scope(|ui| {
            // no bar of colour over the page
            ui.spacing_mut().scroll.fade.strength = 0.0;
            scroll.show(ui, |ui| {
                ui.spacing_mut().scroll.fade = fade;
                body(ui)
            })
        })
        .inner;
    let end = ui.painter().add(Shape::Noop);
    let rect = out.inner_rect;
    // as egui's: none at an end the page is scrolled fully to
    let top = (out.state.clamped_offset().y / fade.size).clamp(0.0, 1.0) * fade.strength;
    let bottom = ((out.content_size.y - rect.height() - out.state.clamped_offset().y) / fade.size).clamp(0.0, 1.0) * fade.strength;
    if (top > 0.0 || bottom > 0.0) && end.0 > start.0 + 1 && fade.size > 0.0 {
        mask(ui.ctx(), layer, start.0 + 1..end.0, rect, fade.size, top, bottom);
    }
    out
}

/// Make what the shapes `range` of `layer` paint fade out towards the
/// top and the bottom of `rect`.
pub(super) fn mask(ctx: &Context, layer: LayerId, range: std::ops::Range<usize>, rect: Rect, size: f32, top: f32, bottom: f32) {
    let taken: Vec<ClippedShape> = ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        let mut taken = Vec::with_capacity(range.len());
        for at in range.clone() {
            list.mutate_shape(ShapeIdx(at), |held| {
                let empty = ClippedShape::new(held.clip_rect, Shape::Noop);
                taken.push(std::mem::replace(held, empty));
            });
        }
        taken
    });
    let (upper, lower) = (rect.top() + size, rect.bottom() - size);
    let mut slots = range;
    let made = ctx.tessellate(taken, ctx.pixels_per_point());
    ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        for piece in made {
            let shape = match piece.primitive {
                Primitive::Mesh(mut mesh) => {
                    // cut where a fade begins and where it ends (the page's edge):
                    // a tall card reaches far past the edge, and a fade laid
                    // from corner to corner of its triangles would be spread
                    // over all of that instead of the fade's own height
                    if top > 0.0 {
                        split(&mut mesh, rect.top());
                        split(&mut mesh, upper);
                    }
                    if bottom > 0.0 {
                        split(&mut mesh, lower);
                        split(&mut mesh, rect.bottom());
                    }
                    for v in &mut mesh.vertices {
                        let mut keep = 1.0;
                        if top > 0.0 && v.pos.y < upper {
                            keep *= 1.0 - top * (1.0 - (v.pos.y - rect.top()) / size).clamp(0.0, 1.0);
                        }
                        if bottom > 0.0 && v.pos.y > lower {
                            keep *= 1.0 - bottom * (1.0 - (rect.bottom() - v.pos.y) / size).clamp(0.0, 1.0);
                        }
                        if keep < 1.0 {
                            v.color = v.color.gamma_multiply(keep.max(0.0));
                        }
                    }
                    Shape::mesh(mesh)
                }
                Primitive::Callback(callback) => Shape::Callback(callback),
                _ => continue,
            };
            // in the order they were made: into the places the shapes had,
            // and after them when one shape became several pieces
            match slots.next() {
                Some(at) => list.set(ShapeIdx(at), piece.clip_rect, shape),
                None => drop(list.add(piece.clip_rect, shape)),
            }
        }
    });
}

/// Cut every triangle of `mesh` that crosses the line at `y` into ones
/// that do not, so a change that begins at the line is exact.
fn split(mesh: &mut Mesh, y: f32) {
    let mut indices = Vec::with_capacity(mesh.indices.len());
    for at in (0..mesh.indices.len().saturating_sub(2)).step_by(3) {
        let v = [mesh.indices[at], mesh.indices[at + 1], mesh.indices[at + 2]];
        let above = v.map(|i| mesh.vertices[i as usize].pos.y < y);
        let n = above.iter().filter(|a| **a).count();
        if n == 0 || n == 3 {
            indices.extend(v);
            continue;
        }
        // the corner alone on its side of the line
        let lone = (0..3).find(|k| above[*k] == (n == 1)).unwrap_or(0);
        let (a, b, c) = (v[lone], v[(lone + 1) % 3], v[(lone + 2) % 3]);
        let (ab, ac) = (cut(mesh, a, b, y), cut(mesh, a, c, y));
        indices.extend([a, ab, ac, ab, b, c, ab, c, ac]);
    }
    mesh.indices = indices;
}

/// A new corner where the edge from `a` to `b` meets the line at `y`.
fn cut(mesh: &mut Mesh, a: u32, b: u32, y: f32) -> u32 {
    let (p, q) = (mesh.vertices[a as usize], mesh.vertices[b as usize]);
    let span = q.pos.y - p.pos.y;
    let t = if span.abs() < f32::EPSILON { 0.0 } else { ((y - p.pos.y) / span).clamp(0.0, 1.0) };
    let mix = |from: f32, to: f32| from + (to - from) * t;
    let channel = |from: u8, to: u8| mix(f32::from(from), f32::from(to)).round() as u8;
    mesh.vertices.push(Vertex {
        pos: pos2(mix(p.pos.x, q.pos.x), y),
        uv: pos2(mix(p.uv.x, q.uv.x), mix(p.uv.y, q.uv.y)),
        color: Color32::from_rgba_premultiplied(channel(p.color.r(), q.color.r()), channel(p.color.g(), q.color.g()), channel(p.color.b(), q.color.b()), channel(p.color.a(), q.color.a())),
    });
    (mesh.vertices.len() - 1) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_triangle_across_the_line_is_cut_into_three() {
        let mut mesh = Mesh::default();
        for (x, y) in [(0.0, 0.0), (10.0, 0.0), (0.0, 10.0)] {
            mesh.colored_vertex(pos2(x, y), Color32::WHITE);
        }
        mesh.add_triangle(0, 1, 2);
        split(&mut mesh, 4.0);
        assert_eq!(mesh.indices.len(), 9);
        assert_eq!(mesh.vertices.len(), 5);
        // no triangle crosses the line now
        for tri in mesh.indices.chunks(3) {
            let ys: Vec<f32> = tri.iter().map(|i| mesh.vertices[*i as usize].pos.y).collect();
            assert!(ys.iter().all(|y| *y <= 4.0) || ys.iter().all(|y| *y >= 4.0));
        }
        // one that does not cross it is left alone
        split(&mut mesh, 40.0);
        assert_eq!(mesh.indices.len(), 9);
    }
}
