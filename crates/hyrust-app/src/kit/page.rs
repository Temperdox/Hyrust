//! What a page is made of, from `apps/web/src/styles.css`: sections with a
//! head, the tag list, thumbnail cells, the status bar's pills, and
//! dialogs. As elsewhere, each piece names the CSS rule it copies.

use eframe::egui::{self, Area, Color32, CursorIcon, Frame, Id, Margin, Order, Rect, Response, Sense, Shape, Stroke, StrokeKind, TextureId, Ui, Vec2, pos2, vec2};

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
            egui::ScrollArea::vertical().id_salt(id_salt).max_height(height).auto_shrink([false, true]).show(ui, rows).inner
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
            egui::ScrollArea::vertical().id_salt(id_salt).max_height(height).auto_shrink([false, true]).show_rows(ui, row_height, count, rows);
        });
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
    let painter = ui.painter().clone();
    if selected {
        painter.rect_filled(rect, corner(8.0), t.select_soft());
    } else if response.hovered() {
        painter.rect_filled(rect, corner(8.0), t.card_hover);
    }
    let mid = rect.center().y;
    let mut right = rect.right() - 10.0;
    let mut remove = false;
    if let Some(mark) = mark {
        // .x: a bare multiplication-sign button, padding 0 4px, seen only under the pointer
        let g = text::line(ui.ctx(), mark, BODY, SEMIBOLD, Color32::PLACEHOLDER, 1.5);
        let cross = Rect::from_min_max(pos2(right - g.size().x - 8.0, rect.top()), pos2(right, rect.bottom()));
        if response.hovered() {
            let r = ui.interact(cross, response.id.with("x"), Sense::click());
            remove = r.clicked();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::{Accent, Mode};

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
