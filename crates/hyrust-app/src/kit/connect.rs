//! The pieces of the two connection pages.
//!
//! The management app's is `Connect.tsx` (`.connect` and `.connect-modes`
//! in `styles.css`): a card built from the usual controls, plus the two
//! pieces here. The booru's is `apps/booru/login.html`, a page with its
//! own small style sheet; its pieces are in [`booru`].

use eframe::egui::{CursorIcon, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::paint::{QUICK, corner, fade, lerp};
use super::text::{self, BODY, REGULAR, SEMIBOLD};
use super::tokens::tokens;

/// `.connect-modes`: a pill as wide as the form, its choices sharing the
/// width; the chosen one is filled with the accent gradient. True when the
/// choice changed.
pub fn modes(ui: &mut Ui, id_salt: &str, chosen: &mut usize, labels: &[&str]) -> bool {
    let t = tokens(ui.ctx());
    let id = ui.scope_id().with(id_salt);
    // buttons: 13.5px semibold at line-height 1.2, padding 6px 12px; the
    // pill has 3px of padding inside a 1px border
    let button_h = BODY * 1.2 + 12.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), button_h + 8.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(rect, corner(rect.height() / 2.0), t.card_soft, Stroke::new(1.0, t.line), StrokeKind::Inside);
    let each = (rect.width() - 8.0) / labels.len().max(1) as f32;
    let mut changed = false;
    for (i, label) in labels.iter().enumerate() {
        let part = Rect::from_min_size(pos2(rect.left() + 4.0 + each * i as f32, rect.top() + 4.0), vec2(each, button_h));
        let response = ui.interact(part, id.with(i), Sense::click());
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if response.clicked() && *chosen != i {
            *chosen = i;
            changed = true;
        }
        let on = i == *chosen;
        let h = fade(ui.ctx(), id.with(("hover", i)), response.hovered() && !on, QUICK);
        if on {
            // the accent gradient (the web app's is the soft accent)
            super::paint::gradient(&painter, part, button_h / 2.0, 135.0, t.grad.0, t.grad.1);
        } else if h > 0.0 {
            // button:hover: the card's hover colour
            painter.rect_filled(part, corner(button_h / 2.0), lerp(t.card_soft, t.card_hover, h));
        }
        let ink = if on { eframe::egui::Color32::WHITE } else { t.muted };
        let g = text::line(ui.ctx(), label, BODY, SEMIBOLD, ink, 1.2);
        painter.galley(part.center() - g.size() / 2.0, g, ink);
    }
    changed
}

/// `p.error`: what went wrong, in the danger colour, 8px above and below
/// and 12px either side.
pub fn error(ui: &mut Ui, text_: &str) -> Response {
    let t = tokens(ui.ctx());
    let g = text::wrapped(ui.ctx(), text_, BODY, REGULAR, t.danger, text::NORMAL, ui.available_width() - 24.0);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + 16.0), Sense::hover());
    ui.painter().galley(rect.min + vec2(12.0, 8.0), g, t.danger);
    response
}

/// The booru's sign-in page (`apps/booru/login.html`). The app's booru
/// view no longer uses it: its connection page is the management card in
/// the booru's palette.
#[allow(dead_code)]
pub mod booru {
    use eframe::egui::text::{LayoutJob, TextFormat};
    use eframe::egui::{self, Color32, CursorIcon, Frame, Margin, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

    use crate::kit::booru::look;
    use crate::kit::paint::{self, QUICK, corner, fade, lerp};
    use crate::kit::text::{self, MONO_NORMAL};
    use crate::kit::tokens::{Shade, hex, mix, rgba};

    /// The page behind the box, and the inside of its fields: the same
    /// near-black in every theme.
    pub const GROUND: Color32 = hex(0x05070d);

    /// `.box`: the panel in the middle of the page. As wide as the space
    /// it is in (the page gives it `min(360px, 100%)`); what is inside is
    /// 12px apart.
    pub fn sign_box<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
        let l = look(ui.ctx());
        let shade = ui.painter().add(Shape::Noop);
        // padding 24px 22px inside a 1px border
        let frame = Frame::NONE.fill(l.bg2).stroke(Stroke::new(1.0, l.box_)).corner_radius(corner(14.0)).inner_margin(Margin::symmetric(22, 24));
        let out = frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(0.0, 12.0);
            contents(ui)
        });
        // box-shadow: 0 16px 60px rgba(0,0,0,.6)
        ui.painter().set(shade, paint::shadow_shape(out.response.rect, 14.0, Shade { y: 16.0, blur: 60.0, color: rgba(0, 0, 0, 0.6) }));
        out.inner
    }

    /// A `form` inside the box: its fields are 10px apart.
    pub fn form<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 10.0);
            contents(ui)
        })
        .inner
    }

    /// `h1`: the name in the accent, widely spaced, its dot in the text
    /// colour.
    pub fn title(ui: &mut Ui, name: &str) -> Response {
        let l = look(ui.ctx());
        // 15px bold, letter-spacing .16em
        let part = |color: Color32| TextFormat { font_id: text::mono_font(15.0, true), line_height: Some(text::mono_line(15.0)), color, extra_letter_spacing: 0.16 * 15.0, ..TextFormat::default() };
        let mut job = LayoutJob::default();
        job.append(name, 0.0, part(l.accent));
        job.append("\u{b7}", 0.0, part(l.fg));
        let g = ui.ctx().fonts_mut(|f| f.layout_job(job));
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
        ui.painter().galley(rect.min, g, Color32::WHITE);
        response
    }

    /// `.tabs`: sign in or sign up, sharing the width; the open one is
    /// filled with the accent. True when the choice changed.
    pub fn tabs(ui: &mut Ui, id_salt: &str, chosen: &mut usize, labels: &[&str]) -> bool {
        let l = look(ui.ctx());
        let id = ui.scope_id().with(id_salt);
        // buttons: 13px, padding 8px; the row has a 1px border, radius 8
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), text::mono_line(13.0) + 18.0), Sense::hover());
        let painter = ui.painter().clone();
        painter.rect(rect, corner(8.0), GROUND, Stroke::new(1.0, l.box_), StrokeKind::Inside);
        let inside = rect.shrink(1.0);
        let each = inside.width() / labels.len().max(1) as f32;
        let last = labels.len().saturating_sub(1);
        let mut changed = false;
        for (i, label) in labels.iter().enumerate() {
            let part = Rect::from_min_size(pos2(inside.left() + each * i as f32, inside.top()), vec2(each, inside.height()));
            let response = ui.interact(part, id.with(i), Sense::click());
            if response.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if response.clicked() && *chosen != i {
                *chosen = i;
                changed = true;
            }
            let on = i == *chosen;
            if on {
                // the row clips its buttons: only the ends are rounded
                let (a, b) = (if i == 0 { 7.0 } else { 0.0 }, if i == last { 7.0 } else { 0.0 });
                paint::gradient_corners(&painter, part, [a, b, b, a], |_| l.accent);
            }
            let ink = if on { l.bg } else { l.fg };
            let g = text::mono(ui.ctx(), label, 13.0, if on { 700.0 } else { 400.0 }, ink, MONO_NORMAL, 0.0);
            painter.galley(part.center() - g.size() / 2.0, g, ink);
        }
        changed
    }

    /// `input`: a field on the page's near-black, its line turning to the
    /// accent while typing in it. `password` shows dots.
    pub fn input(ui: &mut Ui, id_salt: &str, value: &mut String, hint: &str, password: bool) -> Response {
        let l = look(ui.ctx());
        let id = ui.scope_id().with(id_salt);
        let focused = ui.memory(|m| m.has_focus(id));
        // 14px, padding 11px inside a 1px border, radius 7
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), text::mono_line(14.0) + 24.0), Sense::hover());
        ui.painter().rect(rect, corner(7.0), GROUND, Stroke::new(1.0, if focused { l.accent } else { l.box_ }), StrokeKind::Inside);
        let inner = rect.shrink2(vec2(12.0, 1.0));
        let mut field = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        field.visuals_mut().selection.bg_fill = mix(l.accent, 0.30, GROUND);
        field.visuals_mut().override_text_color = Some(l.fg);
        field.add_sized(
            inner.size(),
            egui::TextEdit::singleline(value)
                .id(id)
                .password(password)
                .frame(Frame::NONE)
                .font(text::mono_font(14.0, false))
                // the page does not colour its placeholders: a browser's grey
                .hint_text(egui::RichText::new(hint).font(text::mono_font(14.0, false)).color(hex(0x757575)))
                .align(egui::Align2::LEFT_CENTER),
        )
    }

    /// `.go`: the form's button, the accent's line and text on a tint of
    /// it. As wide as the form.
    pub fn go(ui: &mut Ui, label: &str, enabled: bool) -> Response {
        let l = look(ui.ctx());
        // 14px semibold, padding 11px inside a 1px border, radius 7
        let g = text::mono(ui.ctx(), label, 14.0, 600.0, Color32::PLACEHOLDER, MONO_NORMAL, 0.0);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + 24.0), if enabled { Sense::click() } else { Sense::hover() });
        let hovered = enabled && response.hovered();
        if hovered {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let h = fade(ui.ctx(), response.id.with("hover"), hovered, QUICK);
        // disabled: opacity .5 over the box
        let dim = |c: Color32| if enabled { c } else { mix(c, 0.5, l.bg2) };
        let fill = lerp(mix(l.accent, 0.14, l.bg2), mix(l.accent, 0.24, l.bg2), h);
        ui.painter().rect(rect, corner(7.0), dim(fill), Stroke::new(1.0, dim(l.accent)), StrokeKind::Inside);
        ui.painter().galley(rect.center() - g.size() / 2.0, g, dim(l.accent));
        response
    }

    /// `.alt`: another way in (a guest, single sign-on): outlined, its
    /// line and text turning to the accent under the pointer.
    pub fn alt(ui: &mut Ui, label: &str) -> Response {
        let l = look(ui.ctx());
        // 13px, padding 10px inside a 1px border, radius 7
        let g = text::mono(ui.ctx(), label, 13.0, 400.0, Color32::PLACEHOLDER, MONO_NORMAL, 0.0);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y + 22.0), Sense::click());
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let (line, ink) = if response.hovered() { (l.accent, l.accent) } else { (l.box_, l.fg) };
        ui.painter().rect_stroke(rect, corner(7.0), Stroke::new(1.0, line), StrokeKind::Inside);
        ui.painter().galley(rect.center() - g.size() / 2.0, g, ink);
        response
    }

    /// `.lnk`: a dim link in the middle of the box, 12px.
    pub fn link(ui: &mut Ui, label: &str) -> Response {
        let l = look(ui.ctx());
        let g = text::mono(ui.ctx(), label, 12.0, 400.0, Color32::PLACEHOLDER, MONO_NORMAL, 0.0);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::click());
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        ui.painter().galley(pos2(rect.center().x - g.size().x / 2.0, rect.top()), g, if response.hovered() { l.accent } else { l.dim });
        response
    }

    /// What a line of words under the form is.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Tone {
        /// `.note`: an explanation, dim, 11.5px.
        Note,
        /// `.err`: what went wrong, 12px.
        Err,
        /// `.ok`: what went right, 12.5px.
        Ok,
    }

    /// `.note`, `.err` or `.ok`: words wrapped to the box.
    pub fn words(ui: &mut Ui, text_: &str, tone: Tone) -> Response {
        let l = look(ui.ctx());
        let (size, line, color) = match tone {
            Tone::Note => (11.5, 11.5 * 1.55, l.dim),
            Tone::Err => (12.0, text::mono_line(12.0), l.g3),
            Tone::Ok => (12.5, 12.5 * 1.55, l.g1),
        };
        let mut job = LayoutJob::single_section(text_.to_string(), TextFormat { font_id: text::mono_font(size, false), line_height: Some(line), color, ..TextFormat::default() });
        job.wrap.max_width = ui.available_width();
        let g = ui.ctx().fonts_mut(|f| f.layout_job(job));
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
        ui.painter().galley(rect.min, g, color);
        response
    }

    /// `.or`: the word between two rules.
    pub fn or(ui: &mut Ui) -> Response {
        let l = look(ui.ctx());
        // 11px, 10px between the word and each rule
        let g = text::mono(ui.ctx(), "or", 11.0, 400.0, Color32::PLACEHOLDER, MONO_NORMAL, 0.0);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
        let (mid, half) = (rect.center(), g.size().x / 2.0);
        let painter = ui.painter();
        // the rules are the top borders of two boxes centred on the line
        let y = mid.y.floor() + 0.5;
        painter.line_segment([pos2(rect.left(), y), pos2(mid.x - half - 10.0, y)], Stroke::new(1.0, l.box_));
        painter.line_segment([pos2(mid.x + half + 10.0, y), pos2(rect.right(), y)], Stroke::new(1.0, l.box_));
        painter.galley(pos2(mid.x - half, rect.top()), g, l.dim);
        response
    }
}
