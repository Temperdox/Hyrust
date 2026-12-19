//! The controls of `apps/web/src/controls.css`: one look for buttons, text
//! fields, dropdowns, checkboxes, sliders and the segmented control, plus
//! the card they sit on. Each takes its numbers from the CSS rule named in
//! its comment; change the CSS and the piece together.

use eframe::egui::{
    self, Align, Area, Color32, CursorIcon, Frame, Id, Layout, Margin, Order, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, TextEdit, Ui,
    UiBuilder, Vec2, Widget, pos2, vec2,
};

use super::paint::{self, QUICK, corner, fade, lerp};
use super::text::{self, BODY, BOLD, REGULAR, SEMIBOLD, SMALL};
use super::tokens::{CONTROL_H, RADIUS, RADIUS_SM, brightness, mix, tokens};

// ---------------------------------------------------------------- buttons

/// Which `button` rule: plain, `.primary`, `.link`, `.danger`, or `.on`
/// (a pressed toggle, in the accent gradient).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Primary,
    Link,
    Danger,
    On,
}

/// `button`: a pill, 30 high, semibold text, 14px of padding either side.
#[must_use = "add it to a ui"]
pub struct Button<'a> {
    text: &'a str,
    kind: Kind,
    small: bool,
    enabled: bool,
    width: Option<f32>,
    fill: bool,
    icon: Option<&'a super::icon::Icon>,
}

impl<'a> Button<'a> {
    pub fn new(text: &'a str) -> Self {
        Self { text, kind: Kind::Plain, small: false, enabled: true, width: None, fill: false, icon: None }
    }

    pub fn kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }

    pub fn primary(self) -> Self {
        self.kind(Kind::Primary)
    }

    pub fn link(self) -> Self {
        self.kind(Kind::Link)
    }

    pub fn danger(self) -> Self {
        self.kind(Kind::Danger)
    }

    /// A toggle: in the accent gradient while `on`.
    pub fn on(self, on: bool) -> Self {
        self.kind(if on { Kind::On } else { Kind::Plain })
    }

    /// `button.small`: smaller text, the same height.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// A fixed width, the text centred.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// An icon before the text, 6px from it; the two are centred together.
    pub fn icon(mut self, icon: &'a super::icon::Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// As wide as the space it is in (a button stretched by its grid).
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }
}

impl Widget for Button<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let t = tokens(ui.ctx());
        let (size, pad) = if self.small { (SMALL, 12.0) } else { (BODY, 14.0) };
        let galley = text::line(ui.ctx(), self.text, size, SEMIBOLD, Color32::PLACEHOLDER, 1.2);
        // text, padding, and the 1px border either side
        // an icon alone stands in the middle
        let lead = self.icon.map_or(0.0, |i| if self.text.is_empty() { i.size } else { i.size + 6.0 });
        let natural = lead + galley.size().x + 2.0 * pad + 2.0;
        let sense = if self.enabled { Sense::click() } else { Sense::hover() };
        let width = if self.fill { ui.available_width().max(natural) } else { self.width.unwrap_or(natural) };
        let (rect, response) = ui.allocate_exact_size(vec2(width, CONTROL_H), sense);
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let hovered = self.enabled && response.hovered();
        if hovered {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let h = fade(ui.ctx(), response.id.with("hover"), hovered, QUICK);
        let radius = rect.height() / 2.0;
        // disabled: `opacity: 0.4` on the whole button, so its text fades
        // towards what is behind the button, not towards its own fill
        let dim = |c: Color32| if self.enabled { c } else { faded(c, 0.4, t.card) };
        let painter = ui.painter();

        // focus-visible: box-shadow 0 0 0 3px accent-ring
        if response.has_focus() {
            painter.add(paint::ring_shape(rect, radius, 3.0, t.accent_ring));
        }
        let ink = match self.kind {
            // raised off the card, so it reads as a button and not a label
            // (the owner, 2026-12-15: filled with the card's own colour, only
            // a faint line told them from the text beside them): the hover
            // colour at rest, a brighter edge, a small shadow under it; a
            // hover lifts it further
            Kind::Plain => {
                if self.enabled {
                    paint::shadow(painter, rect, radius, t.shadow[0]);
                }
                let fill = lerp(t.card_hover, mix(t.text, 0.10, t.card_hover), h);
                let edge = mix(t.text, 0.18 + 0.12 * h, t.line_strong);
                painter.rect(rect, corner(radius), dim(fill), Stroke::new(1.0, dim(edge)), StrokeKind::Inside);
                t.text
            }
            Kind::Link => lerp(t.muted, t.text, h),
            Kind::Danger => {
                painter.rect(rect, corner(radius), dim(lerp(t.card, t.card.blend(t.danger_soft), h)), Stroke::new(1.0, dim(t.danger)), StrokeKind::Inside);
                t.danger
            }
            // the app's own (the owner, 2026-12-08: "colored buttons, toggles,
            // etc should be the gradient color"): the web app's primary
            // button is a flat `--primary-bg`
            Kind::Primary | Kind::On => {
                let k = 1.0 + 0.08 * h;
                paint::gradient(painter, rect, radius, 135.0, dim(brightness(t.grad.0, k)), dim(brightness(t.grad.1, k)));
                Color32::WHITE
            }
        };
        // a browser sets body-size text in a 30px control a pixel lower
        // than the exact centre
        let nudge = if self.small { 0.0 } else { 1.0 };
        let at = rect.center() - galley.size() / 2.0 + vec2(lead / 2.0, nudge);
        let light_on_dark = matches!(self.kind, Kind::On | Kind::Primary);
        if let Some(icon) = self.icon {
            let x = if self.text.is_empty() { rect.center().x } else { at.x - 6.0 - icon.size / 2.0 };
            super::icon::paint(painter, icon, egui::pos2(x, rect.center().y), dim(ink));
        }
        if light_on_dark {
            text::paint_on_dark(painter, at, galley, dim(ink));
        } else {
            painter.galley(at, galley, dim(ink));
        }
        response
    }
}

/// A colour as it looks when its whole element has CSS `opacity`, over a
/// surface of colour `behind`. (Controls sit on cards; on another surface
/// pass that.)
pub fn faded(c: Color32, opacity: f32, behind: Color32) -> Color32 {
    mix(behind.blend(c), opacity, behind)
}

// ----------------------------------------------------------------- fields

/// `input`: a pill text field. Soft fill; on focus the card colour, an
/// accent border and the 3px accent ring. As wide as the space it is in
/// unless given a width.
#[must_use = "call show"]
pub struct Field<'a> {
    text: &'a mut String,
    hint: &'a str,
    password: bool,
    width: Option<f32>,
    enabled: bool,
    id: Option<Id>,
    size: f32,
    weight: f32,
}

impl<'a> Field<'a> {
    pub fn new(text: &'a mut String) -> Self {
        Self { text, hint: "", password: false, width: None, enabled: true, id: None, size: BODY, weight: REGULAR }
    }

    /// A field inside a `label` inherits the label's font: 12px semibold.
    /// [`labelled_field`] sets this.
    pub fn in_label(mut self) -> Self {
        (self.size, self.weight) = (SMALL, SEMIBOLD);
        self
    }

    /// The placeholder.
    pub fn hint(mut self, hint: &'a str) -> Self {
        self.hint = hint;
        self
    }

    pub fn password(mut self) -> Self {
        self.password = true;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// The text editor's response: `changed()`, `lost_focus()` and so on.
    pub fn show(self, ui: &mut Ui) -> Response {
        let t = tokens(ui.ctx());
        let width = self.width.unwrap_or_else(|| ui.available_width()).max(40.0);
        let (rect, _) = ui.allocate_exact_size(vec2(width, CONTROL_H), Sense::hover());
        // the background is drawn after the editor says whether it has focus
        let ring = ui.painter().add(Shape::Noop);
        let back = ui.painter().add(Shape::Noop);
        // padding: 6px 12px, inside a 1px border
        let inner = rect.shrink2(vec2(13.0, 0.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
        if !self.enabled {
            child.disable();
        }
        let (size, weight, ink) = (self.size, self.weight, t.text);
        let password = self.password;
        let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
            if password {
                // one bullet per character, as a browser shows a password
                let dots: String = buf.as_str().chars().map(|_| '\u{2022}').collect();
                text::line(ui.ctx(), &dots, size, weight, ink, 1.2)
            } else {
                text::line(ui.ctx(), buf.as_str(), size, weight, ink, 1.2)
            }
        };
        let mut edit = TextEdit::singleline(self.text)
            .frame(Frame::NONE)
            .margin(Margin::ZERO)
            .desired_width(inner.width())
            .font(text::font(size))
            .text_color(t.text)
            .align(egui::Align2::LEFT_CENTER)
            .layouter(&mut layouter)
            .hint_text(RichText::new(self.hint).color(t.muted).size(size).variation(b"wght", weight));
        if let Some(id) = self.id {
            edit = edit.id(id);
        }
        let response = child.add(edit);
        let f = fade(ui.ctx(), response.id.with("focus"), response.has_focus(), QUICK);
        let dim = |c: Color32| if self.enabled { c } else { faded(c, 0.5, t.card) };
        let radius = rect.height() / 2.0;
        let fill = dim(lerp(t.card_soft, t.card, f));
        let line = dim(lerp(t.line_strong, t.accent, f));
        ui.painter().set(back, egui::epaint::RectShape::new(rect, corner(radius), fill, Stroke::new(1.0, line), StrokeKind::Inside));
        if f > 0.0 {
            ui.painter().set(ring, paint::ring_shape(rect, radius, 3.0 * f, t.accent_ring));
        }
        response
    }
}

/// `textarea`: the field's colours with small corners, 12.5px text. As wide
/// as the space it is in unless given a width.
pub fn text_area(ui: &mut Ui, text: &mut String, hint: &str, width: Option<f32>, rows: usize) -> Response {
    let t = tokens(ui.ctx());
    let width = width.unwrap_or_else(|| ui.available_width()).max(60.0);
    let ring = ui.painter().add(Shape::Noop);
    let back = ui.painter().add(Shape::Noop);
    // padding: 8px 12px, inside a 1px border
    let frame = Frame::NONE.inner_margin(Margin::symmetric(13, 9));
    let ink = t.text;
    let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, wrap: f32| text::wrapped(ui.ctx(), buf.as_str(), 12.5, REGULAR, ink, 1.45, wrap);
    let inner = frame.show(ui, |ui| {
        // rows of 12.5px text at line-height 1.45
        ui.set_min_height((12.5 * 1.45 * rows as f32).round());
        ui.add(
            TextEdit::multiline(text)
                .frame(Frame::NONE)
                .margin(Margin::ZERO)
                .desired_width(width - 26.0)
                .desired_rows(rows)
                .font(text::font(12.5))
                .text_color(t.text)
                .layouter(&mut layouter)
                .hint_text(RichText::new(hint).color(t.muted).size(12.5)),
        )
    });
    let (rect, response) = (inner.response.rect, inner.inner);
    let f = fade(ui.ctx(), response.id.with("focus"), response.has_focus(), QUICK);
    let shape = egui::epaint::RectShape::new(rect, corner(RADIUS_SM), lerp(t.card_soft, t.card, f), Stroke::new(1.0, lerp(t.line_strong, t.accent, f)), StrokeKind::Inside);
    ui.painter().set(back, shape);
    if f > 0.0 {
        ui.painter().set(ring, paint::ring_shape(rect, RADIUS_SM, 3.0 * f, t.accent_ring));
    }
    response
}

/// `label`: the small muted caption over a field.
pub fn caption(ui: &mut Ui, text: &str) -> Response {
    let t = tokens(ui.ctx());
    let galley = text::line(ui.ctx(), text, SMALL, SEMIBOLD, t.muted, text::NORMAL);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, t.muted);
    response
}

/// A caption with its control under it, 4px apart (`label { display: grid;
/// gap: 4px }`).
pub fn labelled<R>(ui: &mut Ui, text: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        caption(ui, text);
        control(ui)
    })
    .inner
}

/// A caption over a text field, which takes the label's font as in CSS.
pub fn labelled_field(ui: &mut Ui, text: &str, field: Field<'_>) -> Response {
    labelled(ui, text, |ui| field.in_label().show(ui))
}

/// Text at the page's own line height, in a colour and weight.
pub fn say(ui: &mut Ui, text: &str, size: f32, weight: f32, color: Color32) -> Response {
    let galley = text::line(ui.ctx(), text, size, weight, color, text::NORMAL);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
    response
}

/// [`say`] wrapped to the room there is, so a long line never makes its
/// card wider than the page's column.
pub fn say_wrapped(ui: &mut Ui, text: &str, size: f32, weight: f32, color: Color32) -> Response {
    let galley = text::wrapped(ui.ctx(), text, size, weight, color, text::NORMAL, ui.available_width().max(40.0));
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
    response
}

// ------------------------------------------------------- segmented control

/// `.seg`: a pill of options with a thumb that slides to the chosen one.
/// True when the choice changed.
pub fn segmented(ui: &mut Ui, id_salt: &str, chosen: &mut usize, options: &[&str]) -> bool {
    segmented_sized(ui, id_salt, chosen, options, None)
}

/// [`segmented`] at a height of the caller's, to sit level with what is
/// beside it (the pills of the top bar).
pub fn segmented_sized(ui: &mut Ui, id_salt: &str, chosen: &mut usize, options: &[&str], height: Option<f32>) -> bool {
    segmented_at(ui, id_salt, chosen, options, height, (SMALL, SEMIBOLD, 10.0), None)
}

/// [`segmented_sized`] as a box shaped like the tabs (12px corners, its
/// thumb's following them), for the top bar.
pub fn segmented_boxed(ui: &mut Ui, id_salt: &str, chosen: &mut usize, options: &[&str], height: f32) -> bool {
    segmented_at(ui, id_salt, chosen, options, Some(height), (SMALL, SEMIBOLD, 12.0), Some(12.0))
}

/// [`segmented`] made large, for a choice that leads the page (which of
/// the app's two views a connection page is for): 48px high, 17px bold
/// words, 30px of padding at each side of them. The app's own; the web
/// app has no such size.
pub fn segmented_large(ui: &mut Ui, id_salt: &str, chosen: &mut usize, options: &[&str]) -> bool {
    segmented_at(ui, id_salt, chosen, options, Some(48.0), (17.0, BOLD, 30.0), None)
}

/// `words` is the text's size and weight and the padding at each side;
/// `round` the corners' radius, else a pill.
fn segmented_at(ui: &mut Ui, id_salt: &str, chosen: &mut usize, options: &[&str], height: Option<f32>, (size, weight, pad): (f32, f32, f32), round: Option<f32>) -> bool {
    let t = tokens(ui.ctx());
    let id = ui.scope_id().with(id_salt);
    // buttons: 12px semibold, line-height 1.3, padding 2px 10px
    let galleys: Vec<_> = options.iter().map(|o| text::line(ui.ctx(), o, size, weight, Color32::PLACEHOLDER, 1.3)).collect();
    let widths: Vec<f32> = galleys.iter().map(|g| g.size().x + 2.0 * pad).collect();
    // padding 3px and a 1px border around; 2px between buttons
    let (edge, gap) = (4.0, 2.0);
    let button_h = height.map_or(size * 1.3 + 4.0, |h| h - 2.0 * edge);
    let total = widths.iter().sum::<f32>() + gap * (options.len().saturating_sub(1)) as f32 + 2.0 * edge;
    let (rect, _) = ui.allocate_exact_size(vec2(total, button_h + 2.0 * edge), Sense::hover());
    let painter = ui.painter().clone();
    let outer = round.unwrap_or(rect.height() / 2.0);
    if round.is_some() {
        // on the card ground, with its shadow, as the tabs and boxes beside it
        paint::shadow(&painter, rect, outer, t.shadow[1]);
        paint::shadow(&painter, rect, outer, t.shadow[0]);
    }
    painter.rect(rect, corner(outer), if round.is_some() { t.card } else { t.card_soft }, Stroke::new(1.0, t.line), StrokeKind::Inside);

    let mut lefts = Vec::with_capacity(options.len());
    let mut x = rect.left() + edge;
    for w in &widths {
        lefts.push(x);
        x += w + gap;
    }
    let at = (*chosen).min(options.len().saturating_sub(1));
    // the thumb, in the accent gradient (the web app's is the text
    // colour; the owner asked for the gradient): transform and width
    // over 0.22s
    if !options.is_empty() {
        let left = paint::transition(ui.ctx(), id.with("left"), lefts[at] - rect.left(), 0.22, paint::SLIDE) + rect.left();
        let width = paint::transition(ui.ctx(), id.with("width"), widths[at], 0.22, paint::SLIDE);
        let thumb = Rect::from_min_size(pos2(left, rect.top() + edge), vec2(width, button_h));
        paint::gradient(&painter, thumb, round.map_or(button_h / 2.0, |r| r - edge), 135.0, t.grad.0, t.grad.1);
    }
    let mut changed = false;
    for (i, galley) in galleys.into_iter().enumerate() {
        let cell = Rect::from_min_size(pos2(lefts[i], rect.top() + edge), vec2(widths[i], button_h));
        let response = ui.interact(cell, id.with(i), Sense::click());
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if response.clicked() && *chosen != i {
            *chosen = i;
            changed = true;
        }
        // colour over 0.2s: muted, the text colour under the pointer,
        // white on the thumb
        let on = fade(ui.ctx(), id.with(("on", i)), i == at, 0.2);
        let hover = fade(ui.ctx(), id.with(("hover", i)), response.hovered(), 0.2);
        let ink = lerp(lerp(t.muted, t.text, hover), Color32::WHITE, on);
        // on the thumb the text is light on dark
        // and this text a pixel higher
        let at = cell.center() - galley.size() / 2.0 - vec2(0.0, 1.0);
        if on > 0.5 {
            text::paint_on_dark(&painter, at, galley, ink);
        } else {
            painter.galley(at, galley, ink);
        }
    }
    changed
}

// --------------------------------------------------------------- checkbox

/// `input[type="checkbox"]`: an 18px rounded box that fills with the accent
/// and scales its tick in. With `label`, the `label.inline` beside it.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, label: &str) -> Response {
    let t = tokens(ui.ctx());
    let galley = (!label.is_empty()).then(|| text::line(ui.ctx(), label, SMALL, SEMIBOLD, t.muted, 1.2));
    let text_w = galley.as_ref().map_or(0.0, |g| g.size().x + 6.0);
    let (rect, mut response) = ui.allocate_exact_size(vec2(18.0 + text_w, 18.0), Sense::click());
    if response.clicked() {
        *checked = !*checked;
        response.mark_changed();
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let boxed = Rect::from_min_size(rect.min, Vec2::splat(18.0));
    let on = fade(ui.ctx(), response.id.with("on"), *checked, QUICK);
    let hover = fade(ui.ctx(), response.id.with("hover"), response.hovered(), QUICK);
    let painter = ui.painter();
    if response.has_focus() {
        painter.add(paint::ring_shape(boxed, 6.0, 3.0, t.accent_ring));
    }
    let line = lerp(lerp(t.line_strong, t.accent, hover), t.accent, on);
    painter.rect(boxed, corner(6.0), t.card_soft, Stroke::new(2.0, line), StrokeKind::Inside);
    if on > 0.0 {
        // ticked: the accent gradient over the whole box (the web app's is
        // the flat accent)
        paint::gradient(painter, boxed, 6.0, 135.0, t.grad.0.gamma_multiply(on), t.grad.1.gamma_multiply(on));
        // the tick: a 10px clip-path polygon, scaled from the centre
        const TICK: [(f32, f32); 6] = [(0.14, 0.44), (0.0, 0.65), (0.5, 1.0), (1.0, 0.16), (0.8, 0.0), (0.43, 0.62)];
        let centre = boxed.center();
        let point = |(x, y): (f32, f32)| centre + vec2(x - 0.5, y - 0.5) * 10.0 * on;
        // the polygon is concave at its last point: two convex pieces
        let p: Vec<_> = TICK.iter().map(|&q| point(q)).collect();
        painter.add(Shape::convex_polygon(vec![p[0], p[1], p[2], p[5]], Color32::WHITE, Stroke::NONE));
        painter.add(Shape::convex_polygon(vec![p[5], p[2], p[3], p[4]], Color32::WHITE, Stroke::NONE));
    }
    if let Some(g) = galley {
        painter.galley(pos2(boxed.right() + 6.0, rect.center().y - g.size().y / 2.0), g, t.muted);
    }
    response
}

// ------------------------------------------------------------------ stars

/// A rating's gold.
pub const STAR_GOLD: u32 = 0xffd166;
const STAR: f32 = 22.0;
const STAR_GAP: f32 = 5.0;

/// The rating a pointer `x` from the stars' left edge means: a star's left
/// half is the half, its right half the whole.
fn star_at(x: f32) -> f32 {
    let star = (x / (STAR + STAR_GAP)).floor().clamp(0.0, 4.0);
    let within = x - star * (STAR + STAR_GAP);
    star + if within < STAR / 2.0 { 0.5 } else { 1.0 }
}

/// A rating out of five by halves. The stars fill up to the pointer; a
/// press gives that rating, and a press on the rating it has takes it
/// away (0, unrated).
pub fn stars(ui: &mut Ui, rating: &mut f32) -> Response {
    let t = tokens(ui.ctx());
    let (rect, mut response) = ui.allocate_exact_size(vec2(5.0 * STAR + 4.0 * STAR_GAP, STAR + 4.0), Sense::click());
    let over = response.hover_pos().map(|p| star_at(p.x - rect.left()));
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        let chosen = star_at(p.x - rect.left());
        *rating = if (chosen - *rating).abs() < 0.01 { 0.0 } else { chosen };
        response.mark_changed();
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let gold = super::tokens::hex(STAR_GOLD);
    let hover = fade(ui.ctx(), response.id.with("hover"), over.is_some(), QUICK);
    let shown = over.unwrap_or(*rating);
    let icon = super::icon::Icon { size: STAR, ..super::icon::STAR_FILLED };
    for i in 0..5 {
        let cell = Rect::from_min_size(pos2(rect.left() + i as f32 * (STAR + STAR_GAP), rect.center().y - STAR / 2.0), Vec2::splat(STAR));
        super::icon::paint(ui.painter(), &icon, cell.center(), lerp(t.line_strong, gold, 0.18 * hover));
        let part = (shown - i as f32).clamp(0.0, 1.0);
        if part > 0.0 {
            let lit = Rect::from_min_max(cell.min, pos2(cell.left() + STAR * part, cell.bottom()));
            super::icon::paint(&ui.painter().with_clip_rect(lit.intersect(ui.clip_rect())), &icon, cell.center(), gold);
        }
    }
    let says = match over {
        Some(v) if (v - *rating).abs() < 0.01 => "Click to clear the rating".to_string(),
        Some(v) => format!("{v:.1} / 5"),
        None => String::new(),
    };
    if says.is_empty() { response } else { response.on_hover_text(says) }
}

// -------------------------------------------------------------- drop area

/// A place files are dropped on, or pressed to choose them. Gives the
/// press's response and the files dropped on it this frame.
pub fn drop_area(ui: &mut Ui, size: Vec2, words: &str, release: &str) -> (Response, Vec<std::path::PathBuf>) {
    let t = tokens(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let over = ui.rect_contains_pointer(rect);
    let dragging = over && ui.input(|i| !i.raw.hovered_files.is_empty());
    let h = fade(ui.ctx(), response.id.with("hover"), response.hovered() || dragging, QUICK);
    let fill = if dragging { mix(t.accent, 0.14, t.card_soft) } else { t.card_soft };
    let edge = lerp(t.line_strong, t.accent, h);
    ui.painter().rect(rect, corner(12.0), fill, Stroke::new(if dragging { 2.0 } else { 1.2 }, edge), StrokeKind::Inside);
    let ink = if dragging { t.accent } else { lerp(t.muted, t.text, h) };
    let icon = super::icon::Icon { size: 20.0, stroke: Some(1.8), ..super::icon::UPLOAD };
    let g = text::line(ui.ctx(), if dragging { release } else { words }, 12.5, SEMIBOLD, t.text, 1.2);
    // the icon over the words where there is room, else beside them
    if size.y >= 72.0 {
        super::icon::paint(ui.painter(), &icon, pos2(rect.center().x, rect.center().y - 13.0), ink);
        ui.painter().galley(pos2(rect.center().x - g.size().x / 2.0, rect.center().y + 7.0), g, t.text);
    } else {
        let left = rect.center().x - (g.size().x + 28.0) / 2.0;
        super::icon::paint(ui.painter(), &icon, pos2(left + 10.0, rect.center().y), ink);
        ui.painter().galley(pos2(left + 28.0, rect.center().y - g.size().y / 2.0), g, t.text);
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let files = if over { ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect()) } else { Vec::new() };
    (response, files)
}

// ----------------------------------------------------------------- slider

/// `input[type="range"]`: a 6px track filled in the accent up to an 18px
/// round thumb. 180 wide unless `width` says otherwise.
pub fn slider(ui: &mut Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, width: Option<f32>) -> Response {
    let t = tokens(ui.ctx());
    let (rect, mut response) = ui.allocate_exact_size(vec2(width.unwrap_or(180.0), 20.0), Sense::click_and_drag());
    let (lo, hi) = (*range.start(), *range.end());
    // the thumb's centre travels between half a thumb from each end
    let (x0, x1) = (rect.left() + 9.0, rect.right() - 9.0);
    if let Some(p) = response.interact_pointer_pos() {
        let share = ((p.x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        let new = lo + (hi - lo) * share;
        if new != *value {
            *value = new;
            response.mark_changed();
        }
    }
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let share = if hi > lo { ((*value - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
    let painter = ui.painter();
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), 6.0));
    painter.rect_filled(track, corner(3.0), t.line_strong);
    // Slider.tsx's --fill: the track's share, in the accent
    let filled = Rect::from_min_max(track.min, pos2(track.left() + track.width() * share, track.bottom()));
    painter.rect_filled(filled, corner(3.0), t.accent);
    let centre = pos2(x0 + (x1 - x0) * share, rect.center().y);
    // hover: transform scale(1.1) over 0.12s
    let grow = 1.0 + 0.1 * fade(ui.ctx(), response.id.with("hover"), response.hovered() || response.dragged(), QUICK);
    let r = 9.0 * grow;
    if response.has_focus() {
        painter.circle_filled(centre, r + 4.0, t.accent_ring);
    }
    // box-shadow: 0 1px 3px rgba(0, 0, 0, 0.3)
    let around = Rect::from_center_size(centre, Vec2::splat(2.0 * r));
    paint::shadow(painter, around, r, super::tokens::Shade { y: 1.0, blur: 3.0, color: super::tokens::rgba(0, 0, 0, 0.3) });
    painter.circle(centre, r - 1.0, t.card, Stroke::new(2.0, t.accent));
    response
}

// --------------------------------------------------------------- dropdown

/// `button.select` and `.select-list` (components/Select.tsx): a pill with
/// a chevron that opens the app's own list. True when the choice changed.
pub fn select(ui: &mut Ui, id_salt: &str, chosen: &mut usize, options: &[&str], width: f32) -> bool {
    let t = tokens(ui.ctx());
    let id = ui.scope_id().with(id_salt);
    let open_id = id.with("open");
    let mut open = ui.ctx().data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    let (rect, response) = ui.allocate_exact_size(vec2(width, CONTROL_H), Sense::click());
    if response.clicked() {
        open = !open;
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let lit = open || response.has_focus();
    let f = fade(ui.ctx(), id.with("focus"), lit, QUICK);
    let radius = rect.height() / 2.0;
    let painter = ui.painter().clone();
    if f > 0.0 {
        painter.add(paint::ring_shape(rect, radius, 3.0 * f, t.accent_ring));
    }
    painter.rect(rect, corner(radius), lerp(t.card_soft, t.card, f), Stroke::new(1.0, lerp(t.line_strong, t.accent, f)), StrokeKind::Inside);
    // padding: 6px 32px 6px 12px, inside the border
    let label = options.get(*chosen).copied().unwrap_or("");
    let galley = text::line(ui.ctx(), label, BODY, REGULAR, t.text, 1.2);
    let clip = Rect::from_min_max(pos2(rect.left() + 13.0, rect.top()), pos2(rect.right() - 33.0, rect.bottom()));
    painter.with_clip_rect(clip).galley(pos2(clip.left(), rect.center().y - galley.size().y / 2.0 + 1.0), galley, t.text);
    // the chevron: two 5px gradient squares, their left edges 23px and
    // 18px from the right, that make a 10 by 5 triangle pointing down at
    // 55% of the height
    let ink = if lit || response.hovered() { t.text } else { t.muted };
    let inner = rect.shrink(1.0);
    let top = inner.top() + (inner.height() - 5.0) * 0.55 + 0.5;
    let left = inner.right() - 23.0;
    painter.add(Shape::convex_polygon(vec![pos2(left, top), pos2(left + 10.0, top), pos2(left + 5.0, top + 5.0)], ink, Stroke::NONE));

    let mut changed = false;
    if open {
        // options: 13px, padding 7px 28px 7px 10px; the list pads 6px
        let row_h = (13.0f32 * 1.2).round() + 14.0;
        let galleys: Vec<_> = options.iter().map(|o| text::line(ui.ctx(), o, 13.0, REGULAR, Color32::PLACEHOLDER, 1.2)).collect();
        // measured as the chosen one is drawn (semibold, wider), so the tick
        // never sits on its words
        let widest = options.iter().map(|o| text::line(ui.ctx(), o, 13.0, SEMIBOLD, Color32::PLACEHOLDER, 1.2).size().x).fold(0.0, f32::max) + 44.0;
        let list_w = (widest + 14.0).max(rect.width());
        let list_h = row_h * options.len() as f32 + 14.0;
        let at = pos2(rect.left(), rect.bottom() + 4.0);
        let area = Area::new(id.with("list")).order(Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
            let (list, _) = ui.allocate_exact_size(vec2(list_w, list_h), Sense::click());
            let painter = ui.painter().clone();
            paint::shadow(&painter, list, 14.0, t.shadow_pop);
            painter.rect(list, corner(14.0), t.card, Stroke::new(1.0, t.line_strong), StrokeKind::Inside);
            let mut picked = None;
            for (i, galley) in galleys.into_iter().enumerate() {
                let row = Rect::from_min_size(pos2(list.left() + 7.0, list.top() + 7.0 + row_h * i as f32), vec2(list_w - 14.0, row_h));
                let r = ui.interact(row, id.with(("option", i)), Sense::click());
                let current = i == *chosen;
                if r.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                let fill = match (current, r.hovered()) {
                    (true, true) => Some(mix(t.select(), 0.24, t.card)),
                    (true, false) => Some(t.select_soft()),
                    (false, true) => Some(t.card_hover),
                    (false, false) => None,
                };
                if let Some(fill) = fill {
                    painter.rect_filled(row, corner(9.0), fill);
                }
                let ink = if current { t.select() } else { t.text };
                let galley = if current { text::line(ui.ctx(), options[i], 13.0, SEMIBOLD, ink, 1.2) } else { galley };
                painter.galley(pos2(row.left() + 10.0, row.center().y - galley.size().y / 2.0), galley, ink);
                if current {
                    // the tick: a 9 by 5 box's left and bottom borders, turned 45 degrees
                    let c = pos2(row.right() - 15.5, row.center().y - 1.5);
                    let pts = vec![c + vec2(-4.6, -0.6), c + vec2(-1.2, 2.8), c + vec2(4.6, -3.0)];
                    painter.add(Shape::line(pts, Stroke::new(2.0, ink)));
                }
                if r.clicked() {
                    picked = Some(i);
                }
            }
            picked
        });
        if let Some(i) = area.inner {
            changed = *chosen != i;
            *chosen = i;
            open = false;
        } else if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        } else if ui.input(|i| i.pointer.any_pressed()) {
            // a press anywhere else closes the list
            let p = ui.input(|i| i.pointer.interact_pos());
            if p.is_some_and(|p| !area.response.rect.contains(p) && !rect.contains(p)) {
                open = false;
            }
        }
    }
    ui.ctx().data_mut(|d| d.insert_temp(open_id, open));
    changed
}

// ------------------------------------------------------------------- card

/// A column in the middle of the space: `width: min(<max>, <share> of the
/// space)`, as the connect form's `min(440px, 90vw)`. What is inside
/// follows the window as it narrows.
pub fn column<R>(ui: &mut Ui, max: f32, share: f32, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let space = ui.available_rect_before_wrap();
    let width = max.min(space.width() * share);
    let rect = Rect::from_min_size(pos2(space.center().x - width / 2.0, space.top()), vec2(width, space.height()));
    ui.scope_builder(UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)), |ui| {
        ui.set_width(width);
        contents(ui)
    })
    .inner
}

/// A card: the card colour inside a 1px line, 18px corners, the two-layer
/// soft shadow. `padding` is the space inside (the connect form uses 28).
/// As wide as the space it is in, like a block in a page.
/// `.card.attention`: a card with something waiting in it, in the accent
/// gradient so it is seen (while `on`; otherwise a [`card`]). What is drawn
/// on the gradient itself takes [`Tokens::on_gradient`].
pub fn attention_card<R>(ui: &mut Ui, padding: f32, on: bool, contents: impl FnOnce(&mut Ui) -> R) -> R {
    if !on {
        return card(ui, padding, contents);
    }
    let t = tokens(ui.ctx());
    let far = ui.painter().add(Shape::Noop);
    let ground = ui.painter().add(Shape::Noop);
    let out = Frame::NONE.inner_margin(Margin::same(padding.round() as i8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        contents(ui)
    });
    let rect = out.response.rect;
    ui.painter().set(far, paint::shadow_shape(rect, RADIUS, t.shadow[1]));
    ui.painter().set(ground, paint::gradient_shape(ui.ctx(), rect, RADIUS, 135.0, t.grad.0, t.grad.1));
    out.inner
}

pub fn card<R>(ui: &mut Ui, padding: f32, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let t = tokens(ui.ctx());
    let far = ui.painter().add(Shape::Noop);
    let near = ui.painter().add(Shape::Noop);
    let frame = Frame::NONE.fill(t.card).stroke(Stroke::new(1.0, t.line)).corner_radius(corner(RADIUS)).inner_margin(Margin::same(padding.round() as i8));
    let out = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        contents(ui)
    });
    let rect = out.response.rect;
    ui.painter().set(far, paint::shadow_shape(rect, RADIUS, t.shadow[1]));
    ui.painter().set(near, paint::shadow_shape(rect, RADIUS, t.shadow[0]));
    out.inner
}

#[cfg(test)]
mod star_tests {
    use super::*;

    /// One frame with the pointer at `at`, pressed or let go.
    fn frame(ctx: &egui::Context, rating: &mut f32, at: egui::Pos2, pressed: Option<bool>) -> Rect {
        let mut raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))), ..Default::default() };
        raw.events.push(egui::Event::PointerMoved(at));
        if let Some(pressed) = pressed {
            raw.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        }
        let mut rect = Rect::NOTHING;
        let mut full = ctx.run_ui(raw, |ui| rect = stars(ui, rating).rect);
        full.textures_delta.clear();
        rect
    }

    #[test]
    fn a_press_rates_by_halves_and_the_same_again_clears() {
        let ctx = egui::Context::default();
        let mut rating = 0.0;
        let rect = frame(&ctx, &mut rating, pos2(0.0, 0.0), None);
        let press = |x: f32, rating: &mut f32| {
            let at = pos2(rect.left() + x, rect.center().y);
            frame(&ctx, rating, at, None);
            frame(&ctx, rating, at, Some(true));
            frame(&ctx, rating, at, Some(false));
        };
        // the fourth star's right half, then the third's left
        press(3.0 * (STAR + STAR_GAP) + 18.0, &mut rating);
        assert_eq!(rating, 4.0);
        press(2.0 * (STAR + STAR_GAP) + 4.0, &mut rating);
        assert_eq!(rating, 2.5);
        press(2.0 * (STAR + STAR_GAP) + 6.0, &mut rating);
        assert_eq!(rating, 0.0, "the same again clears it");
        press(1.0, &mut rating);
        assert_eq!(rating, 0.5);
        press(rect.width() - 1.0, &mut rating);
        assert_eq!(rating, 5.0);
    }
}
