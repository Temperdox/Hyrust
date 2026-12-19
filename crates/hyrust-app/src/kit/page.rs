//! What a page is made of, from `apps/web/src/styles.css`: sections with a
//! head, the tag list, thumbnail cells, the status bar's pills, and
//! dialogs. As elsewhere, each piece names the CSS rule it copies.

use eframe::egui::{self, Area, Color32, CursorIcon, Frame, Id, Margin, Order, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, TextureId, Ui, Vec2, pos2, vec2};

use super::paint::{self, corner, fade, lerp};
use super::text::{self, BODY, BOLD, SEMIBOLD, SMALL};
use super::tokens::{self, RADIUS, RADIUS_SM, Tokens, mix, rgba, tokens};

// --------------------------------------------------------------- sections

/// `.section`: a card with a head (`.section-head`: 14px bold, padding
/// 12px 16px 8px; `tools` sit at its right) over a body with no padding
/// of its own. As wide as the space it is in.
pub fn section<R>(ui: &mut Ui, title: &str, tools: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui) -> R) -> R {
    let t = tokens(ui.ctx());
    let far = ui.painter().add(Shape::Noop);
    let near = ui.painter().add(Shape::Noop);
    let frame = Frame::NONE.fill(t.card).stroke(Stroke::new(1.0, t.line)).corner_radius(corner(RADIUS));
    let out = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        Frame::NONE.inner_margin(Margin { left: 16, right: 16, top: 12, bottom: 8 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                super::widgets::say(ui, title, 14.0, BOLD, t.text);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), tools);
            });
        });
        body(ui)
    });
    let rect = out.response.rect;
    ui.painter().set(far, paint::shadow_shape(rect, RADIUS, t.shadow[1]));
    ui.painter().set(near, paint::shadow_shape(rect, RADIUS, t.shadow[0]));
    out.inner
}

// --------------------------------------------------------------- tag list

/// The colour of a tag by its namespace (`.ns-creator .tag` and the
/// rest): plain tags, the named namespaces, and one colour for any other.
pub fn namespace_color(t: &Tokens, tag: &str) -> Color32 {
    let ns = match tag.find(':') {
        Some(i) if i > 0 => &tag[..i],
        _ => "",
    };
    match ns {
        "" => t.ns_none,
        "creator" => t.ns_creator,
        "character" => t.ns_character,
        "series" | "copyright" => t.ns_series,
        "species" => t.ns_species,
        "meta" => t.ns_meta,
        "rating" => t.ns_rating,
        "source" => t.ns_source,
        "system" => t.ns_system,
        _ => t.ns_other,
    }
}

/// `.listbox`: the soft box a list of tags sits in (8px in from the
/// section's sides and bottom, 4px of padding), scrolling when the list
/// is taller than `height`.
pub fn listbox<R>(ui: &mut Ui, id_salt: &str, height: f32, rows: impl FnOnce(&mut Ui) -> R) -> R {
    let t = tokens(ui.ctx());
    Frame::NONE
        .outer_margin(Margin { left: 8, right: 8, top: 0, bottom: 8 })
        .inner_margin(Margin::same(5))
        .fill(t.card_soft)
        .stroke(Stroke::new(1.0, t.line))
        .corner_radius(corner(RADIUS_SM))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let room = keep_bar_room(ui);
            egui::ScrollArea::vertical()
                .id_salt(id_salt)
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width() - room);
                    rows(ui)
                })
                .inner
        })
        .inner
}

/// [`listbox`] that lays out only the rows in sight: `rows(ui, range)`
/// draws rows `range` of `count`, each `row_height` high.
pub fn listbox_rows(ui: &mut Ui, id_salt: &str, height: f32, row_height: f32, count: usize, rows: impl FnOnce(&mut Ui, std::ops::Range<usize>)) {
    let t = tokens(ui.ctx());
    Frame::NONE
        .outer_margin(Margin { left: 8, right: 8, top: 0, bottom: 8 })
        .inner_margin(Margin::same(5))
        .fill(t.card_soft)
        .stroke(Stroke::new(1.0, t.line))
        .corner_radius(corner(RADIUS_SM))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(height);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let room = keep_bar_room(ui);
            egui::ScrollArea::vertical().id_salt(id_salt).max_height(height).auto_shrink([false, true]).show_rows(ui, row_height, count, |ui, range| {
                ui.set_max_width(ui.available_width() - room);
                rows(ui, range)
            });
        });
}

/// The scroll bar's room, kept in a list box whether the bar shows or not:
/// egui gives it only once the rows outgrow the box, and every row's
/// right-hand side (a tag's count) then jumped left by it, the frame after
/// the rows came (the owner, 2026-12-15). Returns the room, and has the
/// box's scroll area take none of its own.
fn keep_bar_room(ui: &mut Ui) -> f32 {
    let scroll = &mut ui.spacing_mut().scroll;
    let room = scroll.allocated_width();
    scroll.floating_allocated_width = 0.0;
    room
}

/// What happened to a row of the tag list.
pub struct TagRow {
    pub response: Response,
    /// Its small cross (shown under the pointer) was clicked.
    pub remove: bool,
}

/// `.listbox li`: one tag in its namespace colour, its count in muted
/// small text, and a cross under the pointer when `removable`. The chosen
/// row has the soft accent behind it. `negative` strikes the tag through.
pub fn tag_row(ui: &mut Ui, tag: &str, count: Option<&str>, selected: bool, removable: bool, negative: bool) -> TagRow {
    tag_row_marked(ui, tag, count, selected, removable.then_some("\u{d7}"), negative)
}

/// A tag row's height: padding 3px 10px, line-height 1.5.
pub fn tag_row_height() -> f32 {
    (BODY * 1.5).round() + 6.0
}

/// [`tag_row`] with its own mark at the right (such as "\u{2212}" to
/// exclude the tag), shown under the pointer.
pub fn tag_row_marked(ui: &mut Ui, tag: &str, count: Option<&str>, selected: bool, mark: Option<&str>, negative: bool) -> TagRow {
    let t = tokens(ui.ctx());
    // padding 3px 10px, line-height 1.5, 6px between the parts
    let height = tag_row_height();
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    // The pointer over the cross is still over the row: the cross takes the
    // hover from the row's own response, so asking only the row's hover
    // dropped the cross the frame after it showed, and it flickered in and
    // out under the pointer and could not be clicked (the owner, 2026-12-15).
    let over = response.hovered() || (mark.is_some() && ui.rect_contains_pointer(rect));
    let painter = ui.painter().clone();
    if selected {
        painter.rect_filled(rect, corner(8.0), t.select_soft());
    } else if over {
        painter.rect_filled(rect, corner(8.0), t.card_hover);
    }
    let mid = rect.center().y;
    let mut right = rect.right() - 10.0;
    let mut remove = false;
    if let Some(mark) = mark {
        // .x: a bare multiplication-sign button, padding 0 4px, seen only under the pointer
        let g = text::line(ui.ctx(), mark, BODY, SEMIBOLD, Color32::PLACEHOLDER, 1.5);
        let cross = Rect::from_min_max(pos2(right - g.size().x - 8.0, rect.top()), pos2(right, rect.bottom()));
        if over {
            let r = ui.interact(cross, response.id.with("x"), Sense::click());
            remove = r.clicked();
            if r.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            painter.galley(pos2(cross.left() + 4.0, mid - g.size().y / 2.0), g, if r.hovered() { t.text } else { t.muted });
        }
        right = cross.left() - 6.0;
    }
    if let Some(count) = count {
        let g = text::line(ui.ctx(), count, SMALL, text::REGULAR, t.muted, 1.5);
        right -= g.size().x;
        painter.galley(pos2(right, mid - g.size().y / 2.0), g, t.muted);
        right -= 6.0;
    }
    let mut ink = namespace_color(&t, tag);
    if negative {
        ink = ink.gamma_multiply(0.8);
    }
    let g = text::line(ui.ctx(), tag, BODY, 500.0, ink, 1.5);
    let left = rect.left() + 10.0;
    let clip = Rect::from_min_max(pos2(left, rect.top()), pos2(right.max(left), rect.bottom()));
    let (w, at) = (g.size().x.min(clip.width()), pos2(left, mid - g.size().y / 2.0));
    painter.with_clip_rect(clip).galley(at, g, ink);
    if negative {
        painter.line_segment([pos2(left, mid + 1.0), pos2(left + w, mid + 1.0)], Stroke::new(1.0, ink));
    }
    TagRow { response, remove }
}

// -------------------------------------------------------- loading rows

/// The sheen: a band this wide (its soft half-width), one every `PERIOD`
/// points across the list, moving left to right at `SPEED` points a second.
const SHEEN_HALF: f32 = 34.0;
const SHEEN_PERIOD: f32 = 240.0;
const SHEEN_SPEED: f32 = 150.0;
/// How far the bands lean: each row down starts them this much further left.
const SHEEN_LEAN: f32 = 0.35;

/// How strongly a loading stand-in shows: fully from its first frame. A
/// fade-in hid it behind an empty box for loads quicker than the fade, which
/// was the very flicker the pills are there to end (the owner, 2026-12-15).
fn skeleton_shown(ctx: &egui::Context, _id: Id) -> f32 {
    // the sheen moves
    ctx.request_repaint();
    1.0
}

/// How much sheen is at a point now: the nearest band, soft edged.
fn sheen_now(ctx: &egui::Context, shown: f32) -> impl Fn(Pos2) -> f32 {
    let now = ctx.input(|i| i.time);
    let offset = (now as f32 * SHEEN_SPEED).rem_euclid(SHEEN_PERIOD);
    move |p: Pos2| {
        let x = (p.x + p.y * SHEEN_LEAN - offset).rem_euclid(SHEEN_PERIOD);
        let d = x.min(SHEEN_PERIOD - x) / SHEEN_HALF;
        (1.0_f32 - d * d).max(0.0).powi(2) * shown
    }
}

/// The stand-in colours: the shape's, a softer one, and the sheen's.
fn skeleton_colours(t: &Tokens, shown: f32, on_dark: bool) -> (Color32, Color32, Color32) {
    if on_dark {
        return (Color32::from_white_alpha(18).gamma_multiply(shown), Color32::from_white_alpha(12).gamma_multiply(shown), Color32::from_white_alpha(34));
    }
    let base = lerp(t.card_soft, t.text, 0.10).gamma_multiply(shown);
    let soft = lerp(t.card_soft, t.text, 0.06).gamma_multiply(shown);
    (base, soft, Color32::from_white_alpha(if t.mode == super::Mode::Dark { 40 } else { 90 }))
}

/// One shape with the sheen over it.
fn skeleton_shape(painter: &egui::Painter, rect: Rect, radius: f32, fill: Color32, shine: Color32, sheen: &impl Fn(Pos2) -> f32) {
    painter.rect_filled(rect, corner(radius), fill);
    painter.add(sheen_strips(rect, radius, shine, sheen));
}

/// Stand-ins for tag rows while they load: a pill for the tag (each row its
/// own width) and a small one for its count, as tall as [`tag_row`]'s, with
/// a sheen running across them all left to right. `id` keeps when this
/// loading began.
pub fn skeleton_tag_rows(ui: &mut Ui, id: Id, rows: usize) {
    let t = tokens(ui.ctx());
    let ctx = ui.ctx().clone();
    let shown = skeleton_shown(&ctx, id);
    let (base, soft, shine) = skeleton_colours(&t, shown, false);
    let sheen = sheen_now(&ctx, shown);
    let painter = ui.painter().clone();
    let height = tag_row_height();
    for i in 0..rows {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let (part0, part1) = (row_part(i, 0), row_part(i, 8));
        let room = (rect.width() - 20.0 - 50.0).max(40.0);
        let name = Rect::from_min_size(pos2(rect.left() + 10.0, rect.center().y - 5.0), vec2(room * (0.32 + 0.45 * part0), 10.0));
        let count_w = 20.0 + 18.0 * part1;
        let count = Rect::from_min_size(pos2(rect.right() - 10.0 - count_w, rect.center().y - 4.0), vec2(count_w, 8.0));
        skeleton_shape(&painter, name, 5.0, base, shine, &sheen);
        skeleton_shape(&painter, count, 4.0, soft, shine, &sheen);
    }
}

/// Stand-in lines of text in `rect`, top down: pills of varied widths, a
/// short one now and then as a paragraph's end.
pub fn skeleton_lines(ui: &Ui, id: Id, rect: Rect, lines: usize) {
    let t = tokens(ui.ctx());
    let ctx = ui.ctx().clone();
    let shown = skeleton_shown(&ctx, id);
    let (base, _, shine) = skeleton_colours(&t, shown, false);
    let sheen = sheen_now(&ctx, shown);
    let painter = ui.painter().with_clip_rect(rect);
    for i in 0..lines {
        let y = rect.top() + i as f32 * 22.0;
        if y + 10.0 > rect.bottom() {
            break;
        }
        let short = i % 4 == 3;
        let w = rect.width() * if short { 0.25 + 0.2 * row_part(i, 0) } else { 0.7 + 0.28 * row_part(i, 0) };
        skeleton_shape(&painter, Rect::from_min_size(pos2(rect.left(), y), vec2(w, 10.0)), 5.0, base, shine, &sheen);
    }
}

/// A stand-in picture: one rounded block with the sheen. `on_dark`: over
/// the full-window viewer's black.
pub fn skeleton_block(ui: &Ui, id: Id, rect: Rect, radius: f32, on_dark: bool) {
    let t = tokens(ui.ctx());
    let ctx = ui.ctx().clone();
    let shown = skeleton_shown(&ctx, id);
    let (base, _, shine) = skeleton_colours(&t, shown, on_dark);
    let sheen = sheen_now(&ctx, shown);
    skeleton_shape(&ui.painter().with_clip_rect(rect.expand(1.0)), rect, radius, base, shine, &sheen);
}

/// Stand-in thumbnails filling `rect`: square cells `cell` wide, `gap`
/// apart, one sheen across them all.
pub fn skeleton_cells(ui: &Ui, id: Id, rect: Rect, cell: f32, gap: f32) {
    let t = tokens(ui.ctx());
    let ctx = ui.ctx().clone();
    let shown = skeleton_shown(&ctx, id);
    let (base, _, shine) = skeleton_colours(&t, shown, false);
    let sheen = sheen_now(&ctx, shown);
    let painter = ui.painter().with_clip_rect(rect);
    let across = (((rect.width() - gap) / (cell + gap)).floor() as usize).max(1);
    let cell = ((rect.width() - gap * (across + 1) as f32) / across as f32).floor();
    let down = ((rect.height() - gap) / (cell + gap)).ceil().max(1.0) as usize;
    for r in 0..down {
        for c in 0..across {
            let at = pos2(rect.left() + gap + c as f32 * (cell + gap), rect.top() + gap + r as f32 * (cell + gap));
            skeleton_shape(&painter, Rect::from_min_size(at, vec2(cell, cell)), RADIUS_SM, base, shine, &sheen);
        }
    }
}

/// A steady number from 0 to 1 for row `i` (8 bits from `bits` on).
fn row_part(i: usize, bits: u32) -> f32 {
    let h = (i as u32).wrapping_mul(2_654_435_761).rotate_left(13);
    (h >> bits & 0xff) as f32 / 255.0
}

/// The sheen over a rounded rectangle: thin upright strips inside its
/// outline, each lit by `sheen` at its middle (a band narrower than the
/// shape needs more than its corners to show).
fn sheen_strips(rect: Rect, radius: f32, shine: Color32, sheen: &impl Fn(Pos2) -> f32) -> Shape {
    const STEP: f32 = 3.0;
    let r = radius.min(rect.height() / 2.0).min(rect.width() / 2.0);
    let mut mesh = egui::Mesh::default();
    let columns = (rect.width() / STEP).ceil().max(1.0) as u32;
    // the half height at x: less within a corner
    let half = |x: f32| {
        let from_end = (x - rect.left()).min(rect.right() - x);
        let flat = rect.height() / 2.0 - r;
        if from_end >= r { flat + r } else { flat + (r * r - (r - from_end).powi(2)).max(0.0).sqrt() }
    };
    let mid = rect.center().y;
    // a tall shape: the band's lean followed down it, a few points a column
    let rows: u32 = if rect.height() > 40.0 { (rect.height() / 24.0).ceil() as u32 } else { 1 };
    for c in 0..=columns {
        let x = (rect.left() + c as f32 * STEP).min(rect.right());
        let hh = (half(x) - 0.5).max(0.0);
        for k in 0..=rows {
            let y = mid - hh + 2.0 * hh * k as f32 / rows as f32;
            mesh.colored_vertex(pos2(x, y), shine.gamma_multiply(sheen(pos2(x, y))));
        }
        if c > 0 {
            let (a, b) = ((c - 1) * (rows + 1), c * (rows + 1));
            for k in 0..rows {
                mesh.add_triangle(a + k, a + k + 1, b + k);
                mesh.add_triangle(a + k + 1, b + k + 1, b + k);
            }
        }
    }
    Shape::mesh(mesh)
}

// -------------------------------------------------------- thumbnail cells

/// What a thumbnail cell shows.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cell<'a> {
    /// The thumbnail and its size in pixels; `None` while it loads.
    pub picture: Option<(TextureId, Vec2)>,
    /// In the inbox: the warmer cell colour.
    pub inbox: bool,
    pub selected: bool,
    /// The creator banner across the top (`.banner`), if any.
    pub banner: Option<&'a str>,
    /// Small text at the banner's right, such as a video's length.
    pub duration: Option<&'a str>,
    /// The picture fills the cell, cut to fit (the booru's "crop"); else it
    /// shows whole.
    pub crop: bool,
    /// For a file with no picture to wait for: what it is, a line each, in
    /// the picture's place.
    pub note: Option<&'a str>,
}

/// `.cell`: one thumbnail in the grid. A 2px line, 14px corners; the
/// picture fits inside whole, never stretched or cropped. Under the
/// pointer the line darkens and the card shadow shows; chosen, the line
/// is the accent with its ring. While the picture loads a shimmer crosses.
pub fn thumb_cell(ui: &mut Ui, size: Vec2, cell: Cell<'_>) -> Response {
    let t = tokens(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(rect.expand(40.0)) {
        return response;
    }
    let painter = ui.painter().clone();
    // box-shadow and border-color over 0.12s
    let h = fade(ui.ctx(), response.id.with("hover"), response.hovered(), paint::QUICK);
    let s = fade(ui.ctx(), response.id.with("selected"), cell.selected, paint::QUICK);
    if h > 0.0 && s < 1.0 {
        let k = h * (1.0 - s);
        for shade in [t.shadow[1], t.shadow[0]] {
            paint::shadow(&painter, rect, 14.0, tokens::Shade { color: shade.color.gamma_multiply(k), ..shade });
        }
    }
    if s > 0.0 {
        painter.add(paint::ring_shape(rect, 14.0, 3.0 * s, t.select_ring()));
    }
    let line = lerp(lerp(t.line, t.line_strong, h), t.select(), s);
    painter.rect(rect, corner(14.0), if cell.inbox { t.cell_inbox } else { t.cell }, Stroke::new(2.0, line), StrokeKind::Inside);
    // inside the border; its corners are the cell's less the border
    let inner = rect.shrink(2.0);
    match cell.picture {
        Some((texture, pixels)) if pixels.x > 0.0 && pixels.y > 0.0 && cell.crop => {
            // object-fit: cover, cut evenly on both sides
            let scale = (inner.width() / pixels.x).max(inner.height() / pixels.y);
            let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(inner.width() / (pixels.x * scale), inner.height() / (pixels.y * scale)));
            painter.add(egui::epaint::RectShape::filled(inner, corner(12.0), Color32::WHITE).with_texture(texture, uv));
        }
        Some((texture, pixels)) if pixels.x > 0.0 && pixels.y > 0.0 => {
            // object-fit: contain
            let scale = (inner.width() / pixels.x).min(inner.height() / pixels.y);
            let fit = Rect::from_center_size(inner.center(), pixels * scale);
            // round the picture's corners only as far as it reaches the cell's
            let gap = (inner.width() - fit.width()).max(inner.height() - fit.height()) / 2.0;
            let radius = (12.0 - gap).max(0.0);
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.add(egui::epaint::RectShape::filled(fit, corner(radius), Color32::WHITE).with_texture(texture, uv));
        }
        _ if let Some(note) = cell.note => {
            let lines: Vec<_> = note.lines().enumerate().map(|(i, line)| text::line(ui.ctx(), line, if i == 0 { BODY } else { SMALL }, if i == 0 { SEMIBOLD } else { text::REGULAR }, if i == 0 { t.text } else { t.muted }, text::NORMAL)).collect();
            let mut y = inner.center().y - lines.iter().map(|g| g.size().y).sum::<f32>() / 2.0;
            for g in lines {
                painter.galley(pos2(inner.center().x - g.size().x / 2.0, y), g.clone(), t.text);
                y += g.size().y;
            }
        }
        _ => {
            // .loading-thumb: a faint band crossing every 1.1s
            let phase = (ui.input(|i| i.time) / 1.1).fract() as f32;
            let band = mix(t.text, 0.05, Color32::TRANSPARENT);
            // background-size 250%, position from 120% to -120%
            let centre = inner.left() + inner.width() * (-0.55 + 2.1 * phase);
            let half = inner.width() * 0.5;
            paint::gradient_by(&painter, inner, 12.0, |p| {
                let d = ((p.x - centre) / half).abs();
                lerp(band, Color32::TRANSPARENT, d.min(1.0))
            });
            ui.ctx().request_repaint();
        }
    }
    if let Some(name) = cell.banner {
        // .banner: 22px of the accent gradient over the top, 12px bold
        // white text with a shadow, padding 0 8px 0 10px
        let bar = Rect::from_min_size(inner.min, vec2(inner.width(), 22.0));
        let (from, to) = t.grad;
        let dir = vec2(1.0, 1.0).normalized();
        let len = (bar.width() + bar.height()) * std::f32::consts::FRAC_1_SQRT_2;
        paint::gradient_corners(&painter, bar, [12.0, 12.0, 0.0, 0.0], |p| lerp(from, to, (p - bar.center()).dot(dir) / len + 0.5));
        let mut right = bar.right() - 8.0;
        let shadow = rgba(0, 0, 0, 0.6);
        if let Some(d) = cell.duration {
            let g = text::line(ui.ctx(), d, 11.0, SEMIBOLD, Color32::PLACEHOLDER, 1.2);
            right -= g.size().x;
            let at = pos2(right, bar.center().y - g.size().y / 2.0);
            painter.galley(at + vec2(0.0, 1.0), g.clone(), shadow);
            painter.galley(at, g, Color32::WHITE);
            right -= 8.0;
        }
        let g = text::line(ui.ctx(), name, SMALL, BOLD, Color32::PLACEHOLDER, 1.2);
        let left = bar.left() + 10.0;
        let clipped = painter.with_clip_rect(Rect::from_min_max(pos2(left, bar.top()), pos2(right.max(left), bar.bottom())));
        let at = pos2(left, bar.center().y - g.size().y / 2.0);
        // text-shadow: 0 1px 2px rgba(0, 0, 0, 0.6)
        clipped.galley(at + vec2(0.0, 1.0), g.clone(), shadow);
        clipped.galley(at, g, Color32::WHITE);
    } else if let Some(d) = cell.duration {
        // no banner: the length sits alone in the top right corner
        let g = text::line(ui.ctx(), d, 11.0, SEMIBOLD, Color32::PLACEHOLDER, 1.2);
        let pill = Rect::from_min_size(pos2(inner.right() - 18.0 - g.size().x, inner.top() + 6.0), vec2(g.size().x + 12.0, 18.0));
        painter.rect_filled(pill, 9.0, rgba(0, 0, 0, 0.6));
        painter.galley(pos2(pill.left() + 6.0, pill.center().y - g.size().y / 2.0), g, Color32::WHITE);
    }
    response
}

// ------------------------------------------------------------- status bar

/// What a status pill says: `.live` and `.sync` and their states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Not known yet: grey.
    Waiting,
    Good,
    Busy,
    Paused,
    Dead,
    Failed,
}

impl State {
    pub fn color(self, t: &Tokens) -> Color32 {
        match self {
            State::Waiting => t.muted,
            State::Good => tokens::STATE_GOOD,
            State::Busy => tokens::STATE_CHECKING,
            State::Paused => tokens::STATE_PAUSED,
            State::Dead => tokens::STATE_DEAD,
            State::Failed => tokens::STATE_FAILED,
        }
    }
}

/// `.statusbar .live`: a small pill in its state's colour (the text, a
/// wash behind and a line around). Never a dot before the text (the
/// owner, 2026-12-08: no status dots anywhere).
pub fn state_pill(ui: &mut Ui, label: &str, state: State) -> Response {
    let t = tokens(ui.ctx());
    let ink = state.color(&t);
    // 12px semibold, padding 2px 10px inside a 1px border
    let g = text::line(ui.ctx(), label, SMALL, SEMIBOLD, ink, text::NORMAL);
    let size = vec2(g.size().x + 22.0, g.size().y + 6.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let (wash, line) = if state == State::Waiting { (0.12, 0.40) } else { (0.14, 0.50) };
    let painter = ui.painter();
    painter.rect(rect, corner(rect.height() / 2.0), mix(ink, wash, Color32::TRANSPARENT), Stroke::new(1.0, mix(ink, line, Color32::TRANSPARENT)), StrokeKind::Inside);
    painter.galley(pos2(rect.left() + 11.0, rect.center().y - g.size().y / 2.0), g, ink);
    response
}

/// `.statusbar`'s text: 12px, muted.
pub fn status_text(ui: &mut Ui, text_: &str) -> Response {
    let t = tokens(ui.ctx());
    super::widgets::say(ui, text_, SMALL, text::REGULAR, t.muted)
}

/// `.empty`: the muted line in the middle of a page with nothing on it.
pub fn empty(ui: &mut Ui, text_: &str) -> Response {
    let t = tokens(ui.ctx());
    ui.vertical_centered(|ui| {
        ui.add_space(40.0);
        super::widgets::say(ui, text_, BODY, text::REGULAR, t.muted)
    })
    .inner
}

// ---------------------------------------------------------------- dialogs

/// `.modal` and `.dialog`: a dialog in the middle of the window over a
/// half-dark veil. `width` is its widest (620 for most, 460 to confirm
/// something); it narrows to 94% of a small window. `head` is the bold
/// line at its top. Gives what `contents` gave and whether the dialog was
/// dismissed (Escape, or a press on the veil).
pub fn dialog<R>(ctx: &egui::Context, id: Id, width: f32, head: &str, contents: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let t = tokens(ctx);
    let screen = ctx.content_rect();
    // the veil takes every press under the dialog
    let veil = Area::new(id.with("veil")).order(Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
        let (rect, response) = ui.allocate_exact_size(screen.size(), Sense::click());
        ui.painter().rect_filled(rect, 0.0, rgba(0, 0, 0, 0.5));
        response.clicked()
    });
    let width = width.min(screen.width() * 0.94);
    let area = Area::new(id).order(Order::Foreground).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
        let far = ui.painter().add(Shape::Noop);
        let frame = Frame::NONE.fill(t.card).stroke(Stroke::new(1.0, t.line_strong)).corner_radius(corner(RADIUS)).inner_margin(Margin::same(17));
        let out = frame.show(ui, |ui| {
            ui.set_width(width - 34.0);
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            if !head.is_empty() {
                // .dialog-head: 15px bold
                super::widgets::say(ui, head, 15.0, BOLD, t.text);
            }
            contents(ui)
        });
        ui.painter().set(far, paint::shadow_shape(out.response.rect, RADIUS, t.shadow_pop));
        out.inner
    });
    let dismissed = veil.inner || ctx.input(|i| i.key_pressed(egui::Key::Escape));
    // Enter, once the dialog has been up a frame and no text is being typed:
    // read by [`dialog_enter`]
    let frame = ctx.cumulative_frame_nr();
    let shown_before = ctx.data(|d| d.get_temp::<u64>(id.with("shown"))).is_some_and(|f| f + 1 == frame);
    let enter = shown_before && !ctx.text_edit_focused() && ctx.input(|i| i.key_pressed(egui::Key::Enter));
    ctx.data_mut(|d| {
        d.insert_temp(id.with("shown"), frame);
        d.insert_temp(id.with("enter"), enter);
    });
    (area.inner, dismissed)
}

/// A card in the middle of `over` (a page's area), on a veil that takes
/// every press on the page under it: the rail and the top bar beside it
/// stay usable. As [`dialog`], without dismissing.
pub fn cover<R>(ctx: &egui::Context, id: Id, over: Rect, width: f32, head: &str, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let t = tokens(ctx);
    Area::new(id.with("veil")).order(Order::Middle).fixed_pos(over.min).show(ctx, |ui| {
        let (rect, _) = ui.allocate_exact_size(over.size(), Sense::click_and_drag());
        ui.painter().rect_filled(rect, corner(RADIUS), rgba(0, 0, 0, 0.45));
    });
    let width = width.min(over.width() * 0.94);
    let area = Area::new(id).order(Order::Foreground).pivot(egui::Align2::CENTER_CENTER).fixed_pos(over.center()).show(ctx, |ui| {
        let far = ui.painter().add(Shape::Noop);
        let frame = Frame::NONE.fill(t.card).stroke(Stroke::new(1.0, t.line_strong)).corner_radius(corner(RADIUS)).inner_margin(Margin::same(17));
        let out = frame.show(ui, |ui| {
            ui.set_width(width - 34.0);
            ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
            if !head.is_empty() {
                super::widgets::say(ui, head, 15.0, BOLD, t.text);
            }
            contents(ui)
        });
        ui.painter().set(far, paint::shadow_shape(out.response.rect, RADIUS, t.shadow_pop));
        out.inner
    });
    area.inner
}

/// Enter was pressed in the dialog `id` this frame (not while typing, and
/// not the press that opened it): a yes/no dialog takes it as yes, as the
/// web's ConfirmDialog with its confirm button focused.
pub fn dialog_enter(ctx: &egui::Context, id: Id) -> bool {
    ctx.data(|d| d.get_temp::<bool>(id.with("enter"))).unwrap_or(false)
}

/// A paragraph in a dialog: `line-height: 1.5`, wrapped to the space.
pub fn paragraph(ui: &mut Ui, text_: &str) -> Response {
    let t = tokens(ui.ctx());
    let g = text::wrapped(ui.ctx(), text_, BODY, text::REGULAR, t.text, 1.5, ui.available_width());
    let (rect, response) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(rect.min, g, t.text);
    response
}

/// Test help: paint tessellated `prims` (vertex colours only, no textures)
/// into `img` at row `y0`, `h` rows tall, over what is there.
#[cfg(test)]
pub(crate) fn raster(img: &mut image::RgbaImage, y0: u32, h: u32, prims: Vec<egui::ClippedPrimitive>) {
    let w = img.width();
    for prim in prims {
        let egui::epaint::Primitive::Mesh(m) = prim.primitive else { continue };
        for tri in m.indices.as_chunks::<3>().0 {
            let v = [m.vertices[tri[0] as usize], m.vertices[tri[1] as usize], m.vertices[tri[2] as usize]];
            let (lo, hi) = (v.iter().fold(vec2(f32::MAX, f32::MAX), |a, p| a.min(p.pos.to_vec2())), v.iter().fold(vec2(f32::MIN, f32::MIN), |a, p| a.max(p.pos.to_vec2())));
            let area = (v[1].pos - v[0].pos).x * (v[2].pos - v[0].pos).y - (v[1].pos - v[0].pos).y * (v[2].pos - v[0].pos).x;
            if area.abs() < 1e-6 {
                continue;
            }
            for py in lo.y.floor().max(0.0) as u32..(hi.y.ceil() as u32).min(h) {
                for px in lo.x.floor().max(0.0) as u32..(hi.x.ceil() as u32).min(w) {
                    let p = pos2(px as f32 + 0.5, py as f32 + 0.5);
                    let wt = |a: Pos2, b: Pos2| ((b - a).x * (p - a).y - (b - a).y * (p - a).x) / area;
                    let (l0, l1, l2) = (wt(v[1].pos, v[2].pos), wt(v[2].pos, v[0].pos), wt(v[0].pos, v[1].pos));
                    if l0 < 0.0 || l1 < 0.0 || l2 < 0.0 {
                        continue;
                    }
                    let c: [f32; 4] = std::array::from_fn(|i| l0 * v[0].color.to_array()[i] as f32 + l1 * v[1].color.to_array()[i] as f32 + l2 * v[2].color.to_array()[i] as f32);
                    let under = img.get_pixel(px, y0 + py).0;
                    // premultiplied over
                    let a = c[3] / 255.0;
                    let mixed: [u8; 4] = std::array::from_fn(|i| if i == 3 { 255 } else { (c[i] + under[i] as f32 * (1.0 - a)).round().clamp(0.0, 255.0) as u8 });
                    img.put_pixel(px, y0 + py, image::Rgba(mixed));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::{Accent, Mode};

    /// The cross holds still under the pointer, frame after frame, and a
    /// click on it removes the tag: it once took the row's hover, went out
    /// the next frame and flickered (the owner, 2026-12-15).
    #[test]
    fn a_tag_rows_cross_stays_under_the_pointer_and_clicks() {
        let ctx = egui::Context::default();
        Tokens::new(Mode::Dark, Accent::Rose).apply(&ctx);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 100.0));
        // the cross sits at the row's right, 10 in from the edge
        let at = pos2(300.0 - 16.0, tag_row_height() / 2.0);
        let mut removed = 0;
        for frame in 0..12 {
            let mut events = vec![egui::Event::PointerMoved(at)];
            if frame == 8 {
                events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
            }
            if frame == 9 {
                events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
            }
            let input = egui::RawInput { time: Some(frame as f64 / 60.0), screen_rect: Some(screen), events, ..Default::default() };
            let mut full = ctx.run_ui(input, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                let row = tag_row(ui, "a tag", Some("233"), false, true, false);
                removed += row.remove as usize;
            });
            full.textures_delta.clear();
            if frame >= 2 {
                let shown = full.shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "\u{d7}")).count();
                assert_eq!(shown, 1, "frame {frame}: the cross is not shown");
            }
        }
        assert_eq!(removed, 1);
    }

    /// Where a tag row's right edge (where its count ends) sits, frame by
    /// frame, as the box goes from loading to a list taller than itself.
    #[test]
    fn tag_counts_hold_still_when_the_tags_come() {
        let ctx = egui::Context::default();
        Tokens::new(Mode::Dark, Accent::Rose).apply(&ctx);
        let mut edges = Vec::new();
        for frame in 0..30 {
            let input = egui::RawInput { time: Some(frame as f64 / 60.0), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))), ..Default::default() };
            let mut edge = 0.0;
            let mut full = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    listbox(ui, "probe-tags", 250.0, |ui| {
                        ui.set_min_height(250.0);
                        if frame < 5 {
                            skeleton_tag_rows(ui, Id::unique("probe-loading"), 6);
                        } else {
                            for i in 0..40 {
                                let r = tag_row(ui, &format!("tag {i}"), Some("1,234"), false, false, false).response;
                                if i == 0 {
                                    edge = r.rect.right();
                                }
                            }
                        }
                    });
                });
            });
            full.textures_delta.clear();
            if frame >= 5 {
                edges.push(edge);
            }
        }
        println!("{edges:?}");
        assert!(edges.windows(2).all(|w| (w[0] - w[1]).abs() < 0.01), "the rows' right edge moved: {edges:?}");
    }

    /// The loading rows drawn at five moments, one under the other, to
    /// `HYRUST_SKELETON_FRAMES/skeleton.png` (dark and light), for looking at.
    #[test]
    #[ignore]
    fn skeleton_frames() {
        let Some(dir) = std::env::var_os("HYRUST_SKELETON_FRAMES") else { return };
        let (w, h) = (380u32, 200u32);
        for (scene, mode) in [(0, Mode::Dark), (0, Mode::Light), (1, Mode::Dark), (2, Mode::Light)] {
            let mut img = image::RgbaImage::new(w, h * 5);
            for (k, time) in [0.05, 0.3, 0.8, 1.3, 1.8].into_iter().enumerate() {
                let ctx = egui::Context::default();
                Tokens::new(mode, Accent::Rose).apply(&ctx);
                let bg = tokens(&ctx).card_soft;
                // a frame at 0 to begin the loading, then the moment wanted
                let mut out = None;
                for at in [0.0, time] {
                    let input = egui::RawInput { time: Some(at), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32))), ..Default::default() };
                    let mut full = ctx.run_ui(input, |ui| {
                        egui::CentralPanel::default().frame(Frame::NONE.fill(bg)).show(ui, |ui| match scene {
                            0 => skeleton_tag_rows(ui, Id::unique("probe"), 7),
                            1 => {
                                skeleton_cells(ui, Id::unique("probe"), Rect::from_min_size(pos2(0.0, 0.0), vec2(220.0, 200.0)), 60.0, 8.0);
                                skeleton_block(ui, Id::unique("probe"), Rect::from_min_size(pos2(232.0, 20.0), vec2(136.0, 160.0)), 10.0, false);
                            }
                            _ => skeleton_lines(ui, Id::unique("probe"), Rect::from_min_size(pos2(14.0, 14.0), vec2(350.0, 180.0)), 12),
                        });
                    });
                    full.textures_delta.clear();
                    out = Some(ctx.tessellate(full.shapes, 1.0));
                }
                let y0 = k as u32 * h;
                for x in 0..w {
                    for y in 0..h {
                        img.put_pixel(x, y0 + y, image::Rgba(bg.to_array()));
                    }
                }
                raster(&mut img, y0, h, out.unwrap());
            }
            img.save(std::path::Path::new(&dir).join(format!("skeleton-{scene}-{mode:?}.png"))).unwrap();
        }
    }

    #[test]
    fn tags_take_their_namespace_colour() {
        let t = Tokens::new(Mode::Light, Accent::Rose);
        assert_eq!(namespace_color(&t, "tree"), t.ns_none);
        assert_eq!(namespace_color(&t, "creator:x"), t.ns_creator);
        assert_eq!(namespace_color(&t, "copyright:x"), t.ns_series);
        assert_eq!(namespace_color(&t, "page:3"), t.ns_other);
        // a tag that starts with a colon has no namespace
        assert_eq!(namespace_color(&t, ":3"), t.ns_none);
    }
}
