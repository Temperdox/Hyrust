//! The app frame's pieces, from `apps/web/src/styles.css`: the rail and
//! its buttons, tabs, stat pills, chips, tag colours, tooltips and toasts
//! (the context menu is in `menu`). As in `widgets`, each names the CSS rule it copies.

use eframe::egui::{self, Area, Color32, CursorIcon, Order, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use super::icon::{self, Icon};
use super::paint::{self, corner, fade, lerp};
use super::text::{self, BODY, BOLD, SEMIBOLD, SMALL};
use super::tokens::{Mode, RADIUS_SM, hex, mix, rgba, tokens};

// ------------------------------------------------------------------- rail

/// `.rail`'s width: the dark strip down the left, a button and 11 either
/// side.
pub const RAIL_W: f32 = 86.0;

/// `.rail-btn`'s size: room enough that a count in its corner's notch
/// keeps clear of the icon, which stays in the middle.
pub const RAIL_BTN: f32 = 64.0;

/// The small rail's, for a window too short for the full one: buttons as
/// they were, the count a small pill on the corner, no notch.
pub const RAIL_W_SMALL: f32 = 76.0;
pub const RAIL_BTN_SMALL: f32 = 46.0;

/// Which rail this frame has: the frame decides from the window's height
/// before drawing it (`set_rail_small`), the buttons follow.
pub fn set_rail_small(ctx: &egui::Context, small: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("rail-small"), small));
}

pub fn rail_small(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::unique("rail-small"))).unwrap_or(false)
}

/// This frame's rail button size and rail width.
pub fn rail_btn(ctx: &egui::Context) -> f32 {
    if rail_small(ctx) { RAIL_BTN_SMALL } else { RAIL_BTN }
}

pub fn rail_w(ctx: &egui::Context) -> f32 {
    if rail_small(ctx) { RAIL_W_SMALL } else { RAIL_W }
}

/// `LogoMark`: three rounded bars in the fixed rose gradient, 30px.
pub fn logo(ui: &mut Ui) -> Response {
    logo_in(ui, hex(0xff8a5c), hex(0xff4f93))
}

/// The logo in another pair of colours (the booru's is in its accent).
pub fn logo_in(ui: &mut Ui, from: Color32, to: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
    let s = 30.0 / 32.0;
    let bar = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(rect.min + vec2(x, y) * s, vec2(w, h) * s);
    // the gradient runs corner to corner of each bar (objectBoundingBox)
    let painter = ui.painter();
    paint::gradient_to_corner(painter, bar(4.0, 4.0, 9.0, 24.0), 4.5 * s, from, to);
    paint::gradient_to_corner(painter, bar(19.0, 4.0, 9.0, 24.0), 4.5 * s, from, to);
    paint::gradient_to_corner(painter, bar(4.0, 12.0, 24.0, 8.0), 4.0 * s, from.gamma_multiply(0.9), to.gamma_multiply(0.9));
    response
}

/// `.rail-btn`: a [`RAIL_BTN`] rounded square holding an icon. The open page's is
/// filled with the accent gradient; `badge` is the count in a notch in its
/// corner ([`notched_box`]; `None` or empty for none).
pub fn rail_button(ui: &mut Ui, icon: &Icon, active: bool, badge: Option<&str>) -> Response {
    let t = tokens(ui.ctx());
    let small = rail_small(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(if small { RAIL_BTN_SMALL } else { RAIL_BTN }), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let h = fade(ui.ctx(), response.id.with("hover"), response.hovered(), paint::QUICK);
    let painter = ui.painter();
    if response.has_focus() {
        painter.add(paint::ring_shape(rect, 14.0, 3.0, t.accent_ring));
    }
    let badge = badge.filter(|b| !b.is_empty());
    if small {
        // the small rail's: a plain box, the count a pill on its corner
        let ink = if active {
            paint::gradient(painter, rect, 14.0, 135.0, t.grad.0, t.grad.1);
            Color32::WHITE
        } else {
            painter.rect_filled(rect, corner(14.0), rgba(255, 255, 255, 0.08 * h));
            lerp(t.rail_text, Color32::WHITE, h)
        };
        icon::paint(painter, icon, rect.center(), ink);
        if let Some(count) = badge {
            // .badge: 10px bold, line-height 1, padding 3px 5px, 4px in from the corner
            let galley = text::line(ui.ctx(), count, 10.0, BOLD, Color32::WHITE, 1.0);
            let size = galley.size() + vec2(10.0, 6.0);
            let pill = Rect::from_min_size(pos2(rect.right() - 4.0 - size.x, rect.top() + 4.0), size);
            painter.rect_filled(pill, corner(size.y / 2.0), t.accent);
            painter.galley(pill.min + vec2(5.0, 3.0), galley, Color32::WHITE);
        }
        return response;
    }
    let count = badge.map(|b| NotchCount::new(ui.ctx(), b));
    let (fill, ink) = if active {
        (BoxFill::Gradient(135.0, t.grad.0, t.grad.1), Color32::WHITE)
    } else {
        // hover: rgba(255, 255, 255, 0.08), and the icon turns white
        (BoxFill::Solid(rgba(255, 255, 255, 0.08 * h)), lerp(t.rail_text, Color32::WHITE, h))
    };
    notched_box(painter, rect, 14.0, fill, Stroke::NONE, count.as_ref());
    icon::paint(painter, icon, rect.center(), ink);
    response
}

/// One button in a [`rail_group`].
pub struct GroupButton<'a> {
    pub icon: &'a Icon,
    pub hint: &'a str,
    pub active: bool,
    /// The count in its corner's notch.
    pub badge: Option<&'a str>,
}

/// The group's box, this much wider than its buttons either side.
const GROUP_SIDE: f32 = 5.0;
/// The box's height when folded: tall enough for "admin" on its side.
const GROUP_SHUT_H: f32 = 132.0;
/// The fold-away arrow's row at the top of the open box.
const GROUP_ARROW_H: f32 = 30.0;
/// Room inside the box above the arrow and under the last button.
const GROUP_PAD: f32 = 6.0;
/// The bounce: a spring's damping (under 1 overshoots, once and a little)
/// and its stiffness (how quickly it gets there), and when it has settled.
const SPRING_ZETA: f32 = 0.55;
const SPRING_OMEGA: f32 = 14.0;
const SPRING_FOR: f32 = 0.9;

/// The least an open [`rail_group`] takes: its arrow and one button.
pub fn group_least(ctx: &egui::Context) -> f32 {
    2.0 * GROUP_PAD + GROUP_ARROW_H + 8.0 + rail_btn(ctx)
}

/// How far a spring let go at 0 has come `t` seconds later: from 0 to 1,
/// a little past 1 (the bounce) and back, settled by [`SPRING_FOR`].
pub fn spring(t: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= SPRING_FOR {
        return 1.0;
    }
    let wd = SPRING_OMEGA * (1.0 - SPRING_ZETA * SPRING_ZETA).sqrt();
    let decay = (-SPRING_ZETA * SPRING_OMEGA * t).exp();
    1.0 - decay * ((wd * t).cos() + SPRING_ZETA * SPRING_OMEGA / wd * (wd * t).sin())
}

/// A group of rail buttons that folds away: folded, a tall box with
/// `label` on its side in the title's rolling colours (lit like an open
/// button when one of its pages is open, a total of its counts in its
/// corner's notch); pressed, it opens with a bounce at its foot. Open, an
/// arrow at its top, softly lifting, folds it again with the same bounce.
/// Its buttons scroll inside it when they need more than `room`, fading
/// at the edge where there are more. `open` is the
/// caller's to keep. Gives the button pressed, by its place in `buttons`,
/// and for a right-click where its menu goes.
pub fn rail_group(ui: &mut Ui, label: &str, open: &mut bool, buttons: &[GroupButton], room: f32, count: Option<&str>) -> Option<(usize, Option<egui::Pos2>)> {
    use std::f64::consts::TAU;
    let t = tokens(ui.ctx());
    let id = egui::Id::unique(("rail-group", label));
    let now = ui.input(|i| i.time);
    // which way it last went, and when: none at first, so it starts settled
    let (was, since) = ui.data(|d| d.get_temp::<(bool, f64)>(id)).unwrap_or((*open, f64::NEG_INFINITY));
    let since = if was == *open {
        since
    } else {
        ui.data_mut(|d| d.insert_temp(id, (*open, now)));
        now
    };
    let k = spring((now - since) as f32);
    if k < 1.0 {
        ui.ctx().request_repaint();
    }
    // 0 folded, 1 open, past either end in the bounce
    let s = if *open { k } else { 1.0 - k };
    let btn = rail_btn(ui.ctx());
    let shut_h = if rail_small(ui.ctx()) { GROUP_SHUT_H - 22.0 } else { GROUP_SHUT_H };
    let width = btn + 2.0 * GROUP_SIDE;
    let buttons_h = buttons.len() as f32 * (btn + 8.0) - 8.0;
    // the room left on the rail, and never less than the arrow and a
    // button (in a window too short even for that the rail scrolls)
    let least = group_least(ui.ctx());
    // with too little room even for that, it opens whole and the rail
    // scrolls instead
    let whole = 2.0 * GROUP_PAD + GROUP_ARROW_H + 8.0 + buttons_h;
    let open_h = if room < least { whole } else { whole.min(room) };
    let height = (shut_h + (open_h - shut_h) * s).max(btn);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let face = ui.interact(rect, id.with("face"), if *open { Sense::hover() } else { Sense::click() });
    let painter = ui.painter().clone();
    let lit = !*open && buttons.iter().any(|b| b.active);
    let hover = fade(ui.ctx(), id.with("hover"), !*open && face.hovered(), paint::QUICK);
    // a box of its own on the rail: a lighter ground than the rail's, and
    // an edge in the accent
    let fill = if lit { BoxFill::Gradient(135.0, t.grad.0, t.grad.1) } else { BoxFill::Solid(rgba(255, 255, 255, 0.07 + 0.04 * hover)) };
    let edge = if lit { Color32::TRANSPARENT } else { t.accent.gamma_multiply(0.55) };
    let count = count.filter(|c| !c.is_empty() && !*open).map(|c| NotchCount::new(ui.ctx(), c));
    notched_box(&painter, rect, 18.0, fill, Stroke::new(1.0, edge), count.as_ref());

    // folded: the label on its side, fading as the box opens
    let shown = (1.0 - s * 2.5).clamp(0.0, 1.0);
    if shown > 0.0 {
        let g = text::spaced(ui.ctx(), label, if rail_small(ui.ctx()) { 13.0 } else { 15.0 }, 800.0, Color32::WHITE, text::NORMAL, 1.2);
        let time = now as f32;
        let centre = rect.center() + vec2(0.0, if count.is_some() { 8.0 } else { 0.0 });
        text::paint_by_turned(&painter.with_clip_rect(rect), centre, g, |p| {
            let c = if lit { Color32::WHITE } else { shimmer(p - centre, time, true) };
            c.gamma_multiply(shown)
        });
        if !*open && face.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if !*open {
            super::tooltip(ui, &face, &format!("{label}: press to show its buttons"));
        }
    }
    if !*open && face.clicked() {
        *open = true;
    }

    // open: the arrow and the buttons, clipped to the box as it grows
    let mut pressed = None;
    let seen = (s * 2.0 - 0.5).clamp(0.0, 1.0);
    if s > 0.1 {
        let inner = Rect::from_min_max(rect.min + vec2(GROUP_SIDE, GROUP_PAD), rect.max - vec2(GROUP_SIDE, GROUP_PAD));
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id.with("inside")).max_rect(inner).layout(egui::Layout::top_down(egui::Align::Center)));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        child.multiply_opacity(seen);
        child.spacing_mut().item_spacing.y = 8.0;
        let (arrow, a) = child.allocate_exact_size(vec2(btn, GROUP_ARROW_H), Sense::click());
        // the buttons scrolled down: the arrow takes them back to the top;
        // at the top it is a close, folding the group away
        let scroll_id = child.make_persistent_id(id.with("scroll"));
        let scrolled = egui::scroll_area::State::load(ui.ctx(), scroll_id).is_some_and(|st| st.clamped_offset().y > 1.0);
        let ah = fade(ui.ctx(), id.with("arrow"), a.hovered(), paint::QUICK);
        child.painter().rect_filled(arrow, corner(10.0), rgba(255, 255, 255, 0.08 * ah));
        let ink = lerp(t.rail_text, Color32::WHITE, ah);
        if scrolled {
            // a soft lift and back, over and over: there is more above
            let lift = 2.5 * (0.5 - 0.5 * (now * TAU / 1.8).cos()) as f32;
            icon::paint(child.painter(), &icon::CHEVRON_UP, arrow.center() - vec2(0.0, lift), ink);
        } else {
            icon::paint(child.painter(), &icon::Icon { size: 11.0, ..icon::CLOSE }, arrow.center(), ink);
        }
        let mut to_top = false;
        if *open {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
            if a.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            super::tooltip(ui, &a, &if scrolled { format!("back to the top of the {label} buttons") } else { format!("close: fold the {label} buttons away") });
            if a.clicked() {
                if scrolled {
                    to_top = true;
                } else {
                    *open = false;
                }
            }
        }
        let left = (inner.bottom() - child.cursor().top()).max(0.0);
        // Fade just the buttons. egui's rectangular fade and a second
        // gradient over the panel would both darken its rounded corners.
        child.spacing_mut().scroll.fade.strength = 0.0;
        let mut area = egui::ScrollArea::vertical().id_salt(id.with("scroll"));
        if to_top {
            area = area.vertical_scroll_offset(0.0);
        }
        let start = child.painter().add(egui::Shape::Noop);
        let out = area
            .max_height(left)
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(&mut child, |ui| {
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for (at, b) in buttons.iter().enumerate() {
                        let r = rail_button(ui, b.icon, b.active, b.badge);
                        super::tooltip(ui, &r, b.hint);
                        if !*open {
                            continue;
                        }
                        if r.clicked() {
                            pressed = Some((at, None));
                        } else if r.secondary_clicked() {
                            pressed = Some((at, Some(pos2(r.rect.right() + 8.0, r.rect.top()))));
                        }
                    }
                });
            });
        let end = child.painter().add(egui::Shape::Noop);
        let (above, below) = scroll_overflow(&out);
        if above || below {
            // Leave the last 15 points clear for the moving chevron.
            let mut visible = out.inner_rect;
            visible.max.y = rect.bottom() - 15.0;
            let buttons = start.0 + 1..end.0;
            super::scroll::mask(ui.ctx(), child.layer_id(), buttons, visible, 16.0, f32::from(above), f32::from(below));
        }
        if below {
            scroll_chevron(child.painter(), rect.shrink(1.0), now);
        }
        // Keep the expanded group's accent outline at full strength.
        ui.painter().with_clip_rect(rect.expand(1.0).intersect(ui.clip_rect())).rect_stroke(rect, corner(18.0), Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    }
    pressed
}

fn scroll_overflow<R>(out: &egui::scroll_area::ScrollAreaOutput<R>) -> (bool, bool) {
    let offset = out.state.clamped_offset().y;
    (offset > 1.0, out.content_size.y - offset - out.inner_rect.height() > 1.0)
}

/// Where a scrolled list (`out`, shown in `area`) has more above or below,
/// it fades into `ground` there; below, a chevron, softly sinking, says
/// there is more to scroll to. `foot` rounds the area's bottom corners, so
/// the fade keeps inside a rounded box's line. `now` is the time, in seconds.
pub fn scroll_fades<R>(painter: &egui::Painter, area: Rect, out: &egui::scroll_area::ScrollAreaOutput<R>, ground: Color32, foot: f32, now: f64) {
    let (above, below) = scroll_overflow(out);
    if above {
        let band = Rect::from_min_size(area.min, vec2(area.width(), 18.0));
        paint::gradient_by(painter, band, 0.0, |q| ground.gamma_multiply(1.0 - ((q.y - band.top()) / band.height()).clamp(0.0, 1.0)));
    }
    if below {
        let band = Rect::from_min_max(pos2(area.left(), area.bottom() - 30.0), area.max);
        paint::gradient_corners(painter, band, [0.0, 0.0, foot, foot], |q| {
            // solid over the chevron's ground, fading above it
            let k = ((q.y - band.top()) / 16.0).clamp(0.0, 1.0);
            ground.gamma_multiply(k)
        });
        scroll_chevron(painter, area, now);
    }
}

fn scroll_chevron(painter: &egui::Painter, area: Rect, now: f64) {
    let t = tokens(painter.ctx());
    let sink = 2.0 * (0.5 - 0.5 * (now * std::f64::consts::TAU / 1.6).cos()) as f32;
    icon::paint(painter, &icon::CHEVRON_DOWN, pos2(area.center().x, area.bottom() - 11.0 + sink), t.rail_text);
    painter.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

// ------------------------------------------------------------------- tabs

/// What happened to a tab.
pub struct TabResponse {
    pub response: Response,
    /// Its close cross was clicked.
    pub close: bool,
}

/// `.tab`: a page's rounded box in the top bar. The open page's is filled
/// with the accent gradient. `count` is the `.tab-count` pill; the close
/// cross shows on the open tab and under the pointer.
pub fn tab(ui: &mut Ui, icon: Option<&Icon>, title: &str, count: Option<&str>, active: bool, closable: bool) -> TabResponse {
    tab_sized(ui, icon, title, count, active, closable, None)
}

/// [`tab`] at a height of the caller's: in the top bar the tabs are as
/// tall as the title's box beside them (`.tabs { align-self: stretch }`).
pub fn tab_sized(ui: &mut Ui, icon: Option<&Icon>, title: &str, count: Option<&str>, active: bool, closable: bool, height: Option<f32>) -> TabResponse {
    let t = tokens(ui.ctx());
    // padding 7px 12px inside a 1px border; 6px between the parts
    let title_g = text::line(ui.ctx(), title, BODY, SEMIBOLD, Color32::PLACEHOLDER, text::NORMAL);
    let count_g = count.map(|c| text::line(ui.ctx(), c, 11.0, BOLD, Color32::PLACEHOLDER, text::NORMAL));
    let count_w = count_g.as_ref().map_or(0.0, |g| g.size().x + 16.0);
    let mut inner = title_g.size().x.min(240.0);
    if icon.is_some() {
        inner += 16.0 + 6.0;
    }
    if count_g.is_some() {
        inner += count_w + 6.0;
    }
    if closable {
        // 18px, pulled 4px into the padding
        inner += 6.0 + 18.0 - 4.0;
    }
    let height = height.unwrap_or((BODY * text::NORMAL).ceil() + 16.0);
    let (rect, response) = ui.allocate_exact_size(vec2((inner + 26.0).min(240.0), height), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    // background, border-color and color over 140ms. The pointer over the
    // cross is still over the tab: the cross takes the hover from the tab's
    // own response, and went out under the pointer.
    let h = fade(ui.ctx(), response.id.with("hover"), response.hovered() || (closable && ui.rect_contains_pointer(rect)), 0.14);
    let painter = ui.painter().clone();
    let ink = if active {
        paint::gradient(&painter, rect, 12.0, 135.0, t.grad.0, t.grad.1);
        Color32::WHITE
    } else {
        painter.rect_stroke(rect, corner(12.0), Stroke::new(1.0, lerp(t.line, t.line_strong, h)), StrokeKind::Inside);
        lerp(t.muted, t.text, h)
    };
    let mid = rect.center().y;
    // the cross shows on the open tab and under the pointer: without it the
    // icon, title and count stand in the middle of the tab, not left of the
    // room kept for it
    let shift = if closable && !active { (1.0 - h) * 10.0 } else { 0.0 };
    let mut x = rect.left() + 13.0 + shift;
    if let Some(icon) = icon {
        let small = Icon { size: 16.0, ..*icon };
        icon::paint(&painter, &small, pos2(x + 8.0, mid), ink);
        x += 16.0 + 6.0;
    }
    // the right-hand parts, placed from the right edge inwards
    let mut right = rect.right() - 13.0;
    let mut close = false;
    if closable {
        let cross = Rect::from_center_size(pos2(right + 4.0 - 9.0, mid), Vec2::splat(18.0));
        let r = ui.interact(cross, response.id.with("close"), Sense::click());
        close = r.clicked();
        let shown = if active { 1.0 } else { h };
        let ch = fade(ui.ctx(), response.id.with("close-hover"), r.hovered(), 0.12);
        let (fill, cross_ink) = if active {
            // on the gradient: white on a darker circle
            (rgba(0, 0, 0, 0.28 * ch), lerp(rgba(255, 255, 255, 0.85), Color32::WHITE, ch))
        } else {
            (t.danger_soft.gamma_multiply(ch), lerp(t.muted, t.danger, ch))
        };
        painter.circle_filled(cross.center(), 9.0, fill.gamma_multiply(shown));
        icon::paint(&painter, &icon::CLOSE, cross.center(), cross_ink.gamma_multiply(shown));
        right = cross.left() - 6.0 + shift;
    }
    if let Some(g) = count_g {
        // .tab-count: 11px bold in a pill, padding 1px 7px, 1px border
        let size = vec2(count_w, g.size().y + 4.0);
        let pill = Rect::from_min_size(pos2(right - size.x, mid - size.y / 2.0), size);
        if active {
            painter.rect_filled(pill, corner(size.y / 2.0), rgba(255, 255, 255, 0.22));
        } else {
            painter.rect(pill, corner(size.y / 2.0), t.card, Stroke::new(1.0, t.line), StrokeKind::Inside);
        }
        painter.galley(pill.center() - g.size() / 2.0, g, if active { Color32::WHITE } else { t.muted });
        right = pill.left() - 6.0;
    }
    // the title, cut off where the other parts begin
    let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(right.max(x), rect.bottom()));
    let at = pos2(x, mid - title_g.size().y / 2.0);
    if active && t.mode == Mode::Light {
        text::paint_on_dark(&painter.with_clip_rect(clip), at, title_g, ink);
    } else {
        painter.with_clip_rect(clip).galley(at, title_g, ink);
    }
    TabResponse { response, close }
}

// --------------------------------------------------------- pills and chips

/// `.pill`: a stat in the top bar, "label **value**", on a card-coloured
/// pill with the card shadow.
pub fn stat_pill(ui: &mut Ui, label: &str, value: &str) -> Response {
    let t = tokens(ui.ctx());
    let a = text::line(ui.ctx(), label, SMALL, text::REGULAR, t.muted, text::NORMAL);
    let b = text::line(ui.ctx(), value, SMALL, BOLD, t.text, text::NORMAL);
    let gap = if label.is_empty() || value.is_empty() { 0.0 } else { 4.0 };
    // padding 6px 12px inside a 1px border
    let size = vec2(a.size().x + gap + b.size().x + 26.0, a.size().y.max(b.size().y) + 14.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    let r = rect.height() / 2.0;
    paint::shadow(painter, rect, r, t.shadow[1]);
    paint::shadow(painter, rect, r, t.shadow[0]);
    painter.rect(rect, corner(r), t.card, Stroke::new(1.0, t.line), StrokeKind::Inside);
    let y = rect.center().y;
    let x = rect.left() + 13.0;
    let aw = a.size().x;
    painter.galley(pos2(x, y - a.size().y / 2.0), a, t.muted);
    painter.galley(pos2(x + aw + gap, y - b.size().y / 2.0), b, t.text);
    response
}

/// [`stat_pill`] as a box shaped like the tabs (12px corners) and as tall
/// as they are, for the top bar's right side. `ink`: the value's colour
/// (a state's), else the text colour.
pub fn stat_box(ui: &mut Ui, label: &str, value: &str, height: f32, ink: Option<Color32>) -> Response {
    let t = tokens(ui.ctx());
    let ink = ink.unwrap_or(t.text);
    let a = text::line(ui.ctx(), label, SMALL, text::REGULAR, t.muted, text::NORMAL);
    let b = text::line(ui.ctx(), value, SMALL, BOLD, ink, text::NORMAL);
    let gap = if label.is_empty() || value.is_empty() { 0.0 } else { 5.0 };
    let size = vec2(a.size().x + gap + b.size().x + 30.0, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    paint::shadow(painter, rect, 12.0, t.shadow[1]);
    paint::shadow(painter, rect, 12.0, t.shadow[0]);
    painter.rect(rect, corner(12.0), t.card, Stroke::new(1.0, t.line), StrokeKind::Inside);
    let (y, x, aw) = (rect.center().y, rect.left() + 15.0, a.size().x);
    painter.galley(pos2(x, y - a.size().y / 2.0), a, t.muted);
    painter.galley(pos2(x + aw + gap, y - b.size().y / 2.0), b, ink);
    response
}

/// A count in a notch cut from a box's top-right corner (the web app's
/// `Notched.tsx`, the same measures): the count's pill (a circle for one
/// or two digits) sits in the corner, its right end's centre `NOTCH_IN` in
/// from the top and the right, `NOTCH_BADGE` its ends' radius; the box's
/// edge bends around it `NOTCH_GAP` away, joining the top and right edges
/// with rounds of `NOTCH_JOIN`. Any box can carry one: [`notched_box`].
pub const NOTCH_BADGE: f32 = 10.0;
pub const NOTCH_GAP: f32 = 3.0;
pub const NOTCH_IN: f32 = 10.0;
pub const NOTCH_JOIN: f32 = 6.0;

/// The count on a notched box, laid out: `.notch-count`, 10.5px heavy
/// (8.5px for three characters or more), 5px either side, 20 high.
pub struct NotchCount {
    galley: std::sync::Arc<egui::Galley>,
    /// How much longer than a circle its pill is.
    pub len: f32,
    /// Normalized intensity, from zero at 1 to one at 99+.
    glow: f32,
}

impl NotchCount {
    pub fn new(ctx: &egui::Context, words: &str) -> Self {
        let many = words.chars().count() > 2;
        let galley = text::line(ctx, words, if many { 8.5 } else { 10.5 }, 800.0, Color32::WHITE, 1.0);
        let len = (galley.size().x + 10.0 - 2.0 * NOTCH_BADGE).max(0.0);
        Self { galley, len, glow: notch_glow(words) }
    }

    /// Where its pill is on a box `rect`.
    pub fn pill(&self, rect: Rect) -> Rect {
        let c = notch_centre(rect);
        Rect::from_min_max(pos2(c.x - self.len - NOTCH_BADGE, c.y - NOTCH_BADGE), pos2(c.x + NOTCH_BADGE, c.y + NOTCH_BADGE))
    }
}

/// Log scale so the first few counts make a visible difference too.
fn notch_glow(words: &str) -> f32 {
    let words = words.trim_end_matches('+');
    let (number, scale) = words.strip_suffix(['k', 'K']).map_or((words, 1.0), |n| (n, 1000.0));
    let n = number.parse::<f32>().unwrap_or_default() * scale;
    if n.is_finite() { n.clamp(1.0, 99.0).ln() / 99.0_f32.ln() } else { 0.0 }
}

/// One continuous fade from the cut into the button. Each point along
/// the bend leads down and left, keeping the gap clear at every count.
fn notch_glow_mesh(rect: Rect, bend: &[egui::Pos2], len: f32, glow: f32, accent: Color32) -> egui::Mesh {
    const STEPS: u32 = 10;
    let centre = notch_centre(rect);
    // Give the higher counts more room to grow after the logarithmic scale.
    let depth = 4.5 + 11.0 * glow.powi(2);
    let strength = 0.20 + 0.40 * glow;
    let mut mesh = egui::Mesh::default();
    mesh.reserve_vertices(bend.len() * (STEPS as usize + 1));
    mesh.reserve_triangles(2 * bend.len() * STEPS as usize);
    for (i, &edge) in bend.iter().enumerate() {
        // Taper across each round, and stay inside even on a short bell.
        let room = (edge.x - rect.left()).min(rect.bottom() - edge.y) - 1.0;
        let reach = depth.min(room.max(0.0));
        let taper = (i.min(bend.len() - i - 1) as f32 / 3.0).min(1.0);
        let start = mesh.vertices.len() as u32;
        for k in 0..=STEPS {
            let t = k as f32 / STEPS as f32;
            // Stay just inside the straight chords that approximate the arc.
            let p = edge + vec2(-1.0, 1.0) * (0.1 + t * reach);
            let axis = pos2(p.x.clamp(centre.x - len, centre.x), centre.y);
            let distance = (p.distance(axis) - NOTCH_BADGE - NOTCH_GAP).max(0.0);
            let fade = (1.0 - distance / depth).max(0.0).powi(2);
            // Fade to zero even where the bottom of the box limits the reach.
            let alpha = strength * taper * fade * (1.0 - t.powi(6));
            mesh.colored_vertex(p, accent.gamma_multiply(alpha));
            if start > 0 && k > 0 {
                let a = start + k;
                let b = a - STEPS - 1;
                mesh.add_triangle(b - 1, b, a);
                mesh.add_triangle(b - 1, a, a - 1);
            }
        }
    }
    mesh
}

/// What a box is filled with.
#[derive(Clone, Copy)]
pub enum BoxFill {
    Solid(Color32),
    /// A CSS `linear-gradient(<degrees>deg, from, to)`.
    Gradient(f32, Color32, Color32),
}

/// A box with corners of `radius`, filled and lined, with `count` in a
/// notch in its top-right corner (or plain, without one).
pub fn notched_box(painter: &egui::Painter, rect: Rect, radius: f32, fill: BoxFill, line: Stroke, count: Option<&NotchCount>) {
    let t = tokens(painter.ctx());
    let Some(count) = count else {
        match fill {
            BoxFill::Solid(c) => {
                painter.rect(rect, corner(radius), c, line, StrokeKind::Inside);
            }
            BoxFill::Gradient(deg, a, b) => {
                paint::gradient(painter, rect, radius, deg, a, b);
                painter.rect_stroke(rect, corner(radius), line, StrokeKind::Inside);
            }
        }
        return;
    };
    let (points, bend) = notched_outline(rect, radius, count.len);
    let colour: Box<dyn Fn(egui::Pos2) -> Color32> = match fill {
        BoxFill::Solid(c) => Box::new(move |_| c),
        BoxFill::Gradient(deg, a, b) => {
            let angle = deg.to_radians();
            let dir = vec2(angle.sin(), -angle.cos());
            let len = (rect.width() * dir.x.abs() + rect.height() * dir.y.abs()).max(0.001);
            let centre = rect.center();
            Box::new(move |p| lerp(a, b, (p - centre).dot(dir) / len + 0.5))
        }
    };
    fill_outline(painter, &points, colour);
    let glow = notch_glow_mesh(rect, &points[bend], count.len, count.glow, t.accent);
    painter.add(egui::Shape::mesh(glow));
    if line.width > 0.0 && line.color != Color32::TRANSPARENT {
        painter.add(egui::Shape::closed_line(points, line));
    }
    let pill = count.pill(rect);
    paint::gradient(painter, pill, NOTCH_BADGE, 135.0, t.grad.0, t.grad.1);
    painter.galley(pill.center() - count.galley.size() / 2.0, count.galley.clone(), Color32::WHITE);
}

/// The outline of a box with corners of `radius` and the notch in its
/// top-right corner for a pill `len` longer than a circle, clockwise from
/// the top of its left edge, inset half a point so a 1 pt line on it is
/// crisp. Where the count's pill goes: [`NotchCount::pill`].
/// The range runs along the cut, including the rounds at both ends.
fn notched_outline(rect: Rect, radius: f32, len: f32) -> (Vec<egui::Pos2>, std::ops::Range<usize>) {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};
    let r = rect.shrink(0.5);
    let (l, t, rt, b) = (r.left(), r.top(), r.right(), r.bottom());
    let big = radius.min(r.width() / 2.0).min(r.height() / 2.0).max(0.0);
    let notch = NOTCH_BADGE + NOTCH_GAP;
    let f = NOTCH_JOIN;
    let cr = notch_centre(rect);
    // each join's centre is f inside its edge and notch + f from its end's centre
    let reach = ((notch + f).powi(2) - (cr.y - t - f).powi(2)).sqrt();
    // the pill's left end, kept clear of the box's left edge
    let cl = pos2((cr.x - len.max(0.0)).max(l + f + reach), cr.y);
    let f1 = pos2(cl.x - reach, t + f);
    let f2 = pos2(rt - f, cr.y + reach);
    let angle = |from: egui::Pos2, to: egui::Pos2| (to.y - from.y).atan2(to.x - from.x);
    let mut out: Vec<egui::Pos2> = Vec::with_capacity(128);
    // an arc in screen terms: clockwise is a growing angle (y runs down)
    let mut arc = |centre: egui::Pos2, radius: f32, from: f32, sweep: f32| {
        let steps = ((sweep.abs() * radius / 2.0).ceil() as usize).clamp(4, 48);
        let mut first = out.len();
        for i in 0..=steps {
            let a = from + sweep * i as f32 / steps as f32;
            let p = centre + vec2(a.cos(), a.sin()) * radius;
            // Adjacent arcs can share their endpoint. Keep it in both ranges.
            if out.last().is_none_or(|q| q.distance(p) >= 1e-3) {
                out.push(p);
            } else if i == 0 {
                first -= 1;
            }
        }
        first..out.len()
    };
    let cw = |from: f32, to: f32| (to - from).rem_euclid(TAU);
    // on a narrow box the top-left corner gives way to the left join
    let tl = big.min(f1.x - l).max(0.0);
    arc(pos2(l + tl, t + tl), tl, PI, FRAC_PI_2);
    let a1 = -FRAC_PI_2;
    let start = arc(f1, f, a1, cw(a1, angle(f1, cl))).start;
    // the notch the long way round: down the pill's left end (counter-
    // clockwise), along under it, up its right end
    let n1 = angle(cl, f1);
    arc(cl, notch, n1, -(n1 - FRAC_PI_2).rem_euclid(TAU));
    let n2 = angle(cr, f2);
    arc(cr, notch, FRAC_PI_2, -(FRAC_PI_2 - n2).rem_euclid(TAU));
    let a2 = angle(f2, cr);
    let end = arc(f2, f, a2, cw(a2, 0.0)).end;
    // on a short box the right join runs low: the corner under it gives way
    let low = (b - f2.y).clamp(0.0, big);
    arc(pos2(rt - low, b - low), low, 0.0, FRAC_PI_2);
    arc(pos2(l + big, b - big), big, FRAC_PI_2, FRAC_PI_2);
    (out, start..end)
}

/// Where a notched box's count sits: its pill's right end's centre (see
/// [`notched_outline`]).
pub fn notch_centre(rect: Rect) -> egui::Pos2 {
    pos2(rect.right() - NOTCH_IN, rect.top() + NOTCH_IN)
}

/// A simple polygon (any shape, as long as its edges do not cross) cut into
/// triangles by ear clipping: egui fills only convex paths, and a notched
/// box is not one. Indices into `points`, three to a triangle.
pub fn triangulate(points: &[egui::Pos2]) -> Vec<u32> {
    let cross = |o: egui::Pos2, a: egui::Pos2, b: egui::Pos2| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    let n = points.len();
    if n < 3 {
        return Vec::new();
    }
    let area: f32 = (0..n).map(|i| cross(egui::Pos2::ZERO, points[i], points[(i + 1) % n])).sum();
    let turn = area.signum();
    let mut left: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(3 * n);
    while left.len() > 3 {
        let m = left.len();
        let mut cut = None;
        for i in 0..m {
            let (a, b, c) = (left[(i + m - 1) % m], left[i], left[(i + 1) % m]);
            let (pa, pb, pc) = (points[a], points[b], points[c]);
            let bend = cross(pa, pb, pc) * turn;
            if bend.abs() < 1e-6 {
                // a point on a straight line: no triangle, just drop it
                cut = Some((i, None));
                break;
            }
            if bend < 0.0 {
                continue;
            }
            let inside = |p: egui::Pos2| cross(pa, pb, p) * turn > 0.0 && cross(pb, pc, p) * turn > 0.0 && cross(pc, pa, p) * turn > 0.0;
            if left.iter().all(|&k| k == a || k == b || k == c || !inside(points[k])) {
                cut = Some((i, Some([a, b, c])));
                break;
            }
        }
        let Some((i, tri)) = cut else { break };
        if let Some(tri) = tri {
            out.extend(tri.iter().map(|&k| k as u32));
        }
        left.remove(i);
    }
    if left.len() == 3 {
        out.extend(left.iter().map(|&k| k as u32));
    }
    out
}

/// Fill a closed outline of any shape (see [`triangulate`]), the colour at
/// each point `colour` gives, its edge anti-aliased over a pixel as egui's
/// own shapes are.
pub fn fill_outline(painter: &egui::Painter, points: &[egui::Pos2], colour: impl Fn(egui::Pos2) -> Color32) {
    let n = points.len();
    if n < 3 {
        return;
    }
    let feather = 0.5 / painter.ctx().pixels_per_point();
    let area: f32 = (0..n).map(|i| {
        let (a, b) = (points[i], points[(i + 1) % n]);
        a.x * b.y - b.x * a.y
    }).sum();
    // outward, whichever way round the outline runs
    let side = if area > 0.0 { 1.0 } else { -1.0 };
    let normal = |a: egui::Pos2, b: egui::Pos2| {
        let d = (b - a).normalized();
        vec2(-d.y, d.x) * -side
    };
    let mut mesh = egui::Mesh::default();
    let mut inner = Vec::with_capacity(n);
    for i in 0..n {
        let (prev, p, next) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
        let m = (normal(prev, p) + normal(p, next)).normalized();
        let (a, b) = (p - m * feather, p + m * feather);
        inner.push(a);
        mesh.colored_vertex(a, colour(a));
        mesh.colored_vertex(b, Color32::TRANSPARENT);
    }
    for tri in triangulate(&inner).chunks(3) {
        mesh.add_triangle(2 * tri[0], 2 * tri[1], 2 * tri[2]);
    }
    for i in 0..n as u32 {
        let j = (i + 1) % n as u32;
        mesh.add_triangle(2 * i, 2 * i + 1, 2 * j + 1);
        mesh.add_triangle(2 * i, 2 * j + 1, 2 * j);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// A saved connection in [`connection_box`]'s list.
pub struct Place<'a> {
    pub name: &'a str,
    pub address: &'a str,
    /// The one this view is connected to.
    pub here: bool,
}

/// The saved connections, as a box shaped like the tabs: the one in use
/// and a chevron; pressed, a list of the others under it, scrolling past
/// a few. Gives the one chosen, by its place in `places`.
pub fn connection_box(ui: &mut Ui, places: &[Place], height: f32) -> Option<usize> {
    let t = tokens(ui.ctx());
    let id = egui::Id::unique("connection-box");
    let current = places.iter().find(|p| p.here).map_or("connections", |p| p.name);
    let a = text::line(ui.ctx(), "connection", SMALL, text::REGULAR, t.muted, text::NORMAL);
    let b = text::line(ui.ctx(), current, SMALL, BOLD, t.text, text::NORMAL);
    let name_w = b.size().x.min(150.0);
    let size = vec2(15.0 + a.size().x + 6.0 + name_w + 8.0 + 12.0 + 13.0, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let open: bool = ui.data(|d| d.get_temp(id)).unwrap_or(false);
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let h = fade(ui.ctx(), id.with("hover"), response.hovered() || open, 0.14);
    let painter = ui.painter().clone();
    paint::shadow(&painter, rect, 12.0, t.shadow[1]);
    paint::shadow(&painter, rect, 12.0, t.shadow[0]);
    painter.rect(rect, corner(12.0), lerp(t.card, t.card_soft, h), Stroke::new(1.0, lerp(t.line, t.line_strong, h)), StrokeKind::Inside);
    let y = rect.center().y;
    let mut x = rect.left() + 15.0;
    let aw = a.size().x;
    painter.galley(pos2(x, y - a.size().y / 2.0), a, t.muted);
    x += aw + 6.0;
    painter.with_clip_rect(Rect::from_min_max(pos2(x, rect.top()), pos2(x + name_w, rect.bottom()))).galley(pos2(x, y - b.size().y / 2.0), b, t.text);
    // the chevron, pointing down (up while the list is open)
    let c = pos2(rect.right() - 13.0 - 6.0, y);
    let (dy, ink) = (if open { -2.5 } else { 2.5 }, lerp(t.muted, t.text, h));
    painter.line_segment([c + vec2(-4.0, -dy), c + vec2(0.0, dy)], Stroke::new(1.6, ink));
    painter.line_segment([c + vec2(0.0, dy), c + vec2(4.0, -dy)], Stroke::new(1.6, ink));
    if response.clicked() {
        ui.data_mut(|d| d.insert_temp(id, !open));
    }
    if !open {
        return None;
    }
    // the list: rows of name and address, the one in use marked; at most
    // about seven rows tall, then it scrolls
    let width = 300.0_f32.max(rect.width());
    let at = pos2((rect.right() - width).max(4.0), rect.bottom() + 6.0);
    let mut chosen = None;
    let area = Area::new(id.with("list")).order(Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
        egui::Frame::NONE.fill(t.card).stroke(Stroke::new(1.0, t.line_strong)).corner_radius(corner(14.0)).inner_margin(egui::Margin::same(7)).shadow(egui::Shadow::NONE).show(ui, |ui| {
            ui.set_width(width - 14.0);
            if places.is_empty() {
                let g = text::line(ui.ctx(), "no saved connections yet", SMALL, text::REGULAR, t.muted, text::NORMAL);
                let (r, _) = ui.allocate_exact_size(vec2(width - 14.0, 34.0), Sense::hover());
                ui.painter().galley(pos2(r.left() + 10.0, r.center().y - g.size().y / 2.0), g, t.muted);
                return;
            }
            egui::ScrollArea::vertical().max_height(7.0 * 48.0).id_salt(id.with("scroll")).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (i, p) in places.iter().enumerate() {
                    let (row, r) = ui.allocate_exact_size(vec2(width - 14.0 - 4.0, 46.0), Sense::click());
                    if r.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    let painter = ui.painter();
                    if p.here {
                        painter.rect_filled(row, corner(8.0), t.select_soft());
                    } else if r.hovered() {
                        painter.rect_filled(row, corner(8.0), t.card_hover);
                    }
                    let name = text::line(ui.ctx(), p.name, BODY, SEMIBOLD, t.text, text::NORMAL);
                    let address = text::line(ui.ctx(), p.address, SMALL, text::REGULAR, t.muted, text::NORMAL);
                    let clip = painter.with_clip_rect(row.shrink2(vec2(10.0, 0.0)));
                    let top = row.center().y - (name.size().y + 2.0 + address.size().y) / 2.0;
                    clip.galley(pos2(row.left() + 12.0, top), name, t.text);
                    clip.galley(pos2(row.left() + 12.0, top + 2.0 + 13.0 * text::NORMAL), address, t.muted);
                    if p.here {
                        painter.circle_filled(pos2(row.right() - 16.0, row.center().y), 4.0, super::tokens::STATE_GOOD);
                    }
                    if r.clicked() && !p.here {
                        chosen = Some(i);
                    }
                }
            });
        });
    });
    let shadow_rect = area.response.rect;
    paint::shadow(&ui.ctx().layer_painter(egui::LayerId::new(Order::Middle, id.with("shade"))), shadow_rect, 14.0, t.shadow_pop);
    let pressed_elsewhere = ui.ctx().input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !shadow_rect.contains(p) && !rect.contains(p)));
    if chosen.is_some() || pressed_elsewhere || ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
        ui.data_mut(|d| d.insert_temp(id, false));
    }
    chosen
}

/// Who is here, as a chat app's user card: the picture in a circle with
/// a dot for how they are connected, the name over a line saying how,
/// and a cog at the right. A box shaped like the tabs, `height` tall.
pub struct UserCard<'a> {
    pub name: &'a str,
    /// How they are here, after the badge: "key", "press to sign in".
    pub line: &'a str,
    /// Their role, as a coloured badge ("owner", "admin"...); none for a guest.
    pub role: Option<&'a str>,
    pub picture: Option<&'a egui::TextureHandle>,
    pub dot: Color32,
}

/// What was pressed in a [`UserCard`].
pub struct UserPress {
    /// The card (not its cog), with where a menu under it opens.
    pub card: Option<egui::Pos2>,
    pub cog: bool,
}

/// A role's badge colour: the owner gold, admins rose, moderators teal,
/// users the accent.
pub fn role_color(role: &str, t: &crate::kit::Tokens) -> Color32 {
    match role {
        "owner" => Color32::from_rgb(0xf2, 0xb8, 0x4b),
        "admin" => Color32::from_rgb(0xf0, 0x6f, 0x8f),
        "moderator" => Color32::from_rgb(0x4f, 0xc9, 0xb0),
        "unverified" => t.muted,
        _ => t.accent,
    }
}

/// Who is here, as Discord shows a person: a card ringed in the accent
/// gradient with a wash of it behind the picture, the picture in its own
/// ring with the status dot, the name in the gradient, a role badge, and a
/// cog for the account (in the Hyrust view: where you are signed in,
/// password, recovery code; for a key, the settings page).
pub fn user_card(ui: &mut Ui, card: &UserCard, height: f32) -> UserPress {
    let t = tokens(ui.ctx());
    let name = text::line(ui.ctx(), card.name, 13.5, BOLD, t.text, text::NORMAL);
    let line = text::line(ui.ctx(), card.line, 11.0, text::REGULAR, t.muted, text::NORMAL);
    let badge = card.role.map(|r| (text::line(ui.ctx(), r, 10.0, BOLD, Color32::PLACEHOLDER, text::NORMAL), role_color(r, &t)));
    let badge_w = badge.as_ref().map_or(0.0, |(g, _)| g.size().x + 12.0);
    let under_w = badge_w + if card.line.is_empty() { 0.0 } else { line.size().x + if badge.is_some() { 6.0 } else { 0.0 } };
    let face = (height - 14.0).clamp(24.0, 42.0);
    let words = name.size().x.max(under_w).min(180.0);
    let cog_w = 30.0;
    let size = vec2(9.0 + face + 11.0 + words + 10.0 + cog_w + 6.0, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let cog_rect = Rect::from_center_size(pos2(rect.right() - 6.0 - cog_w / 2.0, rect.center().y), Vec2::splat(cog_w));
    let cog = ui.interact(cog_rect, response.id.with("cog"), Sense::click());
    let over = response.hovered() && !cog.hovered();
    if over || cog.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let h = fade(ui.ctx(), response.id.with("hover"), over || cog.hovered(), 0.16);
    let painter = ui.painter().clone();
    paint::shadow(&painter, rect, 12.0, t.shadow[1]);
    paint::shadow(&painter, rect, 12.0, t.shadow[0]);
    // the ring: the gradient under the card, showing at its edge; brighter under the pointer
    let ring = 1.5;
    paint::gradient(&painter, rect, 12.0, 120.0, t.grad.0.gamma_multiply(0.85 + 0.15 * h), t.grad.1.gamma_multiply(0.85 + 0.15 * h));
    let inner = rect.shrink(ring);
    let fill = lerp(t.card, t.card_soft, h * 0.6);
    painter.rect_filled(inner, corner(12.0 - ring), fill);
    // the banner's wash: the gradient, faint, behind the picture and fading out
    let wash = Rect::from_min_max(inner.min, pos2(inner.left() + face + 56.0, inner.bottom()));
    paint::gradient(&painter, wash, 12.0 - ring, 90.0, t.grad.0.gamma_multiply(0.34 + 0.12 * h), Color32::TRANSPARENT);

    // the picture, in a ring of the gradient, or the first letter on it
    let spot = Rect::from_center_size(pos2(rect.left() + 9.0 + face / 2.0, rect.center().y), Vec2::splat(face));
    paint::gradient(&painter, spot.expand(2.5), face / 2.0 + 2.5, 135.0, t.grad.0, t.grad.1);
    painter.circle_filled(spot.center(), face / 2.0 + 1.0, fill);
    let face_rect = spot.shrink(1.0);
    match card.picture {
        Some(picture) => {
            // the middle square of it, in a circle
            let [w, hgt] = picture.resolution().map(|n| n.max(1) as f32);
            let side = w.min(hgt);
            let uv = Rect::from_min_size(pos2((w - side) / 2.0 / w, (hgt - side) / 2.0 / hgt), vec2(side / w, side / hgt));
            painter.add(egui::epaint::RectShape::filled(face_rect, corner(face_rect.width() / 2.0), Color32::WHITE).with_texture(picture.id(), uv));
        }
        None => {
            paint::gradient(&painter, face_rect, face_rect.width() / 2.0, 135.0, t.grad.0, t.grad.1);
            let letter: String = card.name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            let g = text::line(ui.ctx(), &letter, face * 0.42, 800.0, Color32::WHITE, 1.2);
            painter.galley(face_rect.center() - g.size() / 2.0, g, Color32::WHITE);
        }
    }
    // the dot, ringed in the card's colour so it stands off the picture
    let dot = spot.right_bottom() - Vec2::splat(face * 0.12);
    painter.circle_filled(dot, face * 0.17 + 2.5, fill);
    painter.circle_filled(dot, face * 0.17, card.dot);

    // the name in the accent gradient; under it the badge and the line
    let x = spot.right() + 11.0;
    let clip = painter.with_clip_rect(Rect::from_min_max(pos2(x, rect.top()), pos2(x + words, rect.bottom())));
    let gap = 3.0;
    let under_h = badge.as_ref().map_or(line.size().y, |(g, _)| (g.size().y + 3.0).max(line.size().y));
    let name_h = name.size().y;
    let top = rect.center().y - (name_h + gap + under_h) / 2.0;
    let (from, to, w) = (t.grad.0, t.grad.1, name.size().x.max(1.0));
    let name_at = pos2(x, top);
    text::paint_by(&clip, name_at, name, |p| lerp(from, to, ((p.x - name_at.x) / w).clamp(0.0, 1.0)));
    let mut ux = x;
    let uy = top + name_h + gap;
    if let Some((g, colour)) = badge {
        let pill = Rect::from_min_size(pos2(ux, uy), vec2(g.size().x + 12.0, g.size().y + 3.0));
        clip.rect_filled(pill, corner(pill.height() / 2.0), colour.gamma_multiply(0.22));
        clip.rect_stroke(pill, corner(pill.height() / 2.0), Stroke::new(1.0, colour.gamma_multiply(0.7)), StrokeKind::Inside);
        clip.galley(pill.center() - g.size() / 2.0, g, colour);
        ux = pill.right() + 6.0;
    }
    if !card.line.is_empty() {
        clip.galley(pos2(ux, uy + (under_h - line.size().y) / 2.0), line, t.muted);
    }

    // the cog
    let ch = fade(ui.ctx(), response.id.with("cog-hover"), cog.hovered(), 0.12);
    painter.rect_filled(cog_rect, corner(8.0), t.card_soft.gamma_multiply(ch));
    icon::paint(&painter, &Icon { size: 17.0, ..icon::COG }, cog_rect.center(), lerp(t.muted, t.text, ch));
    UserPress { card: (response.clicked() && !cog.clicked()).then(|| rect.left_bottom() + vec2(0.0, 6.0)), cog: cog.clicked() }
}

/// How a chip is drawn: `.chip`, `.chip.active`, `.chip.warn`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    Plain,
    Active,
    Warn,
}

/// `.chip`: a small pill of text, 12px semibold. With `clickable` it is a
/// `button.chip`: the border turns to the accent under the pointer.
pub fn chip(ui: &mut Ui, label: &str, kind: Chip, clickable: bool) -> Response {
    let t = tokens(ui.ctx());
    // line-height 1.4, padding 3px 10px inside a 1px border
    let galley = text::line(ui.ctx(), label, SMALL, SEMIBOLD, Color32::PLACEHOLDER, 1.4);
    let size = vec2(galley.size().x + 22.0, galley.size().y + 8.0);
    let (rect, response) = ui.allocate_exact_size(size, if clickable { Sense::click() } else { Sense::hover() });
    let hovered = clickable && response.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let h = fade(ui.ctx(), response.id.with("hover"), hovered, paint::QUICK);
    let (fill, line, ink) = match kind {
        Chip::Plain => (t.card_soft, lerp(t.line_strong, t.accent, h), lerp(t.text_soft, t.text, h)),
        Chip::Active => (t.accent, t.accent, Color32::WHITE),
        Chip::Warn => (t.danger_soft, t.danger, t.danger),
    };
    let painter = ui.painter();
    painter.rect(rect, corner(rect.height() / 2.0), fill, Stroke::new(1.0, line), StrokeKind::Inside);
    painter.galley(rect.center() - galley.size() / 2.0, galley, ink);
    response
}

// ------------------------------------------------------------ tag colours

/// The hue (0 to 359) a tag is always shown in: a hash of its text, kept
/// away from the hues that mean a state. `state/tagColor.ts`'s `tagHue`.
pub fn tag_hue(tag: &str) -> u32 {
    const STATUS: [u32; 5] = [0, 35, 145, 212, 262];
    const KEEP_AWAY: u32 = 20;
    // FNV-1a over UTF-16 units, as JavaScript's charCodeAt gives them
    let mut h: u32 = 0x811c_9dc5;
    for unit in tag.encode_utf16() {
        h ^= unit as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    let mut hue = h % 360;
    let distance = |a: u32, b: u32| {
        let d = a.abs_diff(b) % 360;
        if d > 180 { 360 - d } else { d }
    };
    for s in STATUS {
        if distance(hue, s) < KEEP_AWAY {
            hue = (s + KEEP_AWAY + if hue >= s { 0 } else { 180 }) % 360;
        }
    }
    hue
}

/// `hsl(h 70% var(--tag-l))`: dark on light surfaces, light on dark.
pub fn tag_color(mode: Mode, hue: u32) -> Color32 {
    hsl(hue as f32, 0.70, if mode == Mode::Dark { 0.74 } else { 0.34 })
}

/// The title's rolling colours: pastel bands winding through text, `p`
/// from the text's start, at `time` seconds; light on a dark ground
/// (`dark`), deeper on a light one. The rail's sideways "admin" too.
pub fn shimmer(p: Vec2, time: f32, dark: bool) -> Color32 {
    let (x, y) = (p.x * 0.014, p.y * 0.035);
    // the ground the colours lie on is bent by slower sines, so the bands wind
    let bend = 0.9 * (x * 0.7 - time * 0.31 + y).sin() + 0.5 * (x * 1.9 + time * 0.47 - y * 1.6).sin();
    let hue = (time * 22.0 + (x + bend) * 95.0 + 40.0 * (y * 2.0 + time * 0.8 + x).sin()).rem_euclid(360.0);
    if dark { hsl(hue, 0.85, 0.80) } else { hsl(hue, 0.62, 0.42) }
}

/// CSS `hsl()`.
pub fn hsl(h: f32, s: f32, l: f32) -> Color32 {
    let a = s * l.min(1.0 - l);
    let f = |n: f32| {
        let k = (n + h / 30.0) % 12.0;
        let v = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v * 255.0).round() as u8
    };
    Color32::from_rgb(f(0.0), f(8.0), f(4.0))
}

/// `.q-tag`: a tag as a small pill in its own colour: the text, a 14%
/// wash behind it and a 35% line around it.
pub fn tag_chip(ui: &mut Ui, tag: &str) -> Response {
    let t = tokens(ui.ctx());
    let ink = tag_color(t.mode, tag_hue(tag));
    // 11px semibold, padding 1px 8px
    let galley = text::line(ui.ctx(), tag, 11.0, SEMIBOLD, ink, text::NORMAL);
    let size = vec2(galley.size().x + 16.0, galley.size().y + 2.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.rect(rect, corner(rect.height() / 2.0), mix(ink, 0.14, Color32::TRANSPARENT), Stroke::new(1.0, mix(ink, 0.35, Color32::TRANSPARENT)), StrokeKind::Inside);
    painter.galley(rect.center() - galley.size() / 2.0, galley, ink);
    response
}

// ---------------------------------------------------------------- tooltip

/// `.tooltip`: the app's own tooltip for whatever `response` belongs to,
/// shown after a short pause under the pointer's control, fading in over
/// 120ms from 2px lower. Dark in both modes, like the rail.
pub fn tooltip(ui: &Ui, response: &Response, text_: &str) {
    let ctx = ui.ctx();
    let id = response.id.with("tooltip");
    let now = ctx.input(|i| i.time);
    // when the pointer came to rest on it
    let since: Option<f64> = ctx.data(|d| d.get_temp(id));
    if !response.hovered() || response.is_pointer_button_down_on() {
        if since.is_some() {
            ctx.data_mut(|d| d.remove::<f64>(id));
        }
        return;
    }
    let since = since.unwrap_or_else(|| {
        ctx.data_mut(|d| d.insert_temp(id, now));
        now
    });
    const PAUSE: f64 = 0.45;
    let shown = now - since - PAUSE;
    if shown < 0.0 {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(-shown));
        return;
    }
    let t = tokens(ctx);
    // 12px medium, line-height 1.4, at most 320 wide, padding 6px 10px
    let galley = text::wrapped(ctx, text_, SMALL, 500.0, t.rail_text, 1.4, 320.0 - 22.0);
    let size = galley.size() + vec2(22.0, 14.0);
    let screen = ctx.content_rect();
    // under the piece, centred on it, kept on the screen; above when there is no room
    let mut at = pos2(response.rect.center().x - size.x / 2.0, response.rect.bottom() + 8.0);
    if at.y + size.y > screen.bottom() - 4.0 {
        at.y = response.rect.top() - 8.0 - size.y;
    }
    at.x = at.x.clamp(screen.left() + 4.0, (screen.right() - 4.0 - size.x).max(screen.left() + 4.0));
    let k = paint::bezier([0.0, 0.0, 0.58, 1.0], (shown / 0.12) as f32);
    if k < 1.0 {
        ctx.request_repaint();
    }
    Area::new(id).order(Order::Tooltip).fixed_pos(at + vec2(0.0, 2.0 * (1.0 - k))).interactable(false).show(ctx, |ui| {
        ui.set_opacity(k);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let painter = ui.painter();
        paint::shadow(painter, rect, 8.0, t.shadow_pop);
        painter.rect(rect, corner(8.0), t.rail, Stroke::new(1.0, mix(t.rail_text, 0.14, Color32::TRANSPARENT)), StrokeKind::Inside);
        painter.galley(rect.min + vec2(11.0, 7.0), galley, t.rail_text);
    });
}

// ------------------------------------------------------ toasts, progress

/// `.toast-bar`: a 6px track with the accent gradient filling it. `share`
/// is 0 to 1, moving over 300ms; `None` is work of unknown length: a third
/// of the bar sliding across every 1.2s.
pub fn progress(ui: &mut Ui, share: Option<f32>, width: Option<f32>) -> Response {
    let t = tokens(ui.ctx());
    let width = width.unwrap_or_else(|| ui.available_width());
    let (rect, response) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, corner(3.0), t.card_soft);
    let fill = match share {
        Some(s) => {
            let s = paint::transition(ui.ctx(), response.id.with("share"), s.clamp(0.0, 1.0), 0.3, paint::EASE);
            Rect::from_min_size(rect.min, vec2(rect.width() * s, 6.0))
        }
        None => {
            // translateX from -100% to 300% of its own width, ease-in-out
            let phase = (ui.input(|i| i.time) / 1.2).fract() as f32;
            let k = paint::bezier([0.42, 0.0, 0.58, 1.0], phase);
            let w = rect.width() * 0.35;
            ui.ctx().request_repaint();
            Rect::from_min_size(pos2(rect.left() + w * (-1.0 + 4.0 * k), rect.top()), vec2(w, 6.0))
        }
    };
    if fill.width() > 0.5 {
        paint::gradient(&painter, fill, 3.0, 135.0, t.grad.0, t.grad.1);
    }
    response
}

/// `.toast`: a small card for something that happened or is happening:
/// the card colour inside a strong line, 12px corners, the pop shadow,
/// padding 10px 12px. `failed` turns its line of text red.
pub fn toast(ui: &mut Ui, title: &str, line: &str, failed: bool, share: Option<Option<f32>>) -> Response {
    let t = tokens(ui.ctx());
    let far = ui.painter().add(egui::Shape::Noop);
    let frame = egui::Frame::NONE.fill(t.card).stroke(Stroke::new(1.0, t.line_strong)).corner_radius(corner(RADIUS_SM)).inner_margin(egui::Margin::symmetric(13, 11));
    let out = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        super::widgets::say(ui, title, 13.0, BOLD, t.text);
        if !line.is_empty() {
            let ink = if failed { t.danger } else { t.text };
            let g = text::wrapped(ui.ctx(), line, 13.0, text::REGULAR, ink, 1.4, ui.available_width());
            let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
            ui.painter().galley(rect.min, g, ink);
        }
        if let Some(share) = share {
            progress(ui, share, None);
        }
    });
    ui.painter().set(far, paint::shadow_shape(out.response.rect, RADIUS_SM, t.shadow_pop));
    out.response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_glow_grows_with_the_count_and_stops_at_99() {
        let levels = ["1", "10", "45", "99"].map(notch_glow);
        assert_eq!(levels[0], 0.0);
        assert!(levels.windows(2).all(|pair| pair[0] < pair[1]));
        for words in ["99", "99+", "100", "1.2k"] {
            assert_eq!(notch_glow(words), 1.0);
        }
    }

    #[test]
    fn the_glow_wraps_both_joins_and_stays_out_of_the_gap() {
        // Short and regular bells, rail buttons and the folded admin group.
        for (w, h, radius, len) in [
            (60.0, 34.0, 12.0, 0.0), (60.0, 44.0, 12.0, 6.0),
            (46.0, 46.0, 14.0, 8.0), (64.0, 64.0, 14.0, 8.0),
            (56.0, 110.0, 18.0, 6.0), (74.0, 132.0, 18.0, 0.0),
        ] {
            let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(w, h));
            let (points, bend) = notched_outline(rect, radius, len);
            let c = notch_centre(rect);
            let mut previous = 0;
            for words in ["1", "10", "45", "99+"] {
                let mesh = notch_glow_mesh(rect, &points[bend.clone()], len, notch_glow(words), Color32::WHITE);
                let mut img = image::RgbaImage::new(w as u32, h as u32);
                let prim = egui::ClippedPrimitive { clip_rect: rect, primitive: egui::epaint::Primitive::Mesh(mesh) };
                crate::kit::page::raster(&mut img, 0, h as u32, vec![prim]);
                let mut lit = 0;
                let (mut top, mut right) = (false, false);
                for (x, y, pixel) in img.enumerate_pixels() {
                    if pixel[0] == 0 {
                        continue;
                    }
                    let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
                    let axis = pos2(p.x.clamp(c.x - len, c.x), c.y);
                    assert!(p.distance(axis) >= NOTCH_BADGE + NOTCH_GAP, "{words} at {p:?}");
                    top |= p.y < c.y;
                    right |= p.x > c.x;
                    lit += 1;
                }
                assert!(top && right && lit > previous, "{w}x{h} {words}: {lit} pixels after {previous}");
                previous = lit;
            }
        }
    }

    #[test]
    fn the_notched_box_is_filled_whole_and_once() {
        // the triangles cover the outline's area exactly: none missing, none twice
        // the bell's boxes, rail buttons (46, corners 14), and pills for
        // one or two digits (0) and for "1.2k" (8)
        for (w, h, radius, len) in [(60.0, 52.0, 12.0, 0.0), (60.0, 40.0, 12.0, 0.0), (60.0, 34.0, 12.0, 0.0), (90.0, 52.0, 12.0, 0.0), (46.0, 46.0, 14.0, 0.0), (46.0, 46.0, 14.0, 8.0), (90.0, 40.0, 12.0, 14.0)] {
            let rect = Rect::from_min_size(pos2(100.0, 20.0), vec2(w, h));
            let (pts, _) = notched_outline(rect, radius, len);
            let tri = triangulate(&pts);
            let shoelace: f32 = (0..pts.len()).map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                a.x * b.y - b.x * a.y
            }).sum::<f32>().abs() / 2.0;
            let filled: f32 = tri.chunks(3).map(|t| {
                let (a, b, c) = (pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]);
                ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)).abs() / 2.0
            }).sum();
            assert!((shoelace - filled).abs() < 0.5, "{w}x{h}: outline {shoelace}, filled {filled}");
            // the notch takes a bite out of the corner: less than the plain box
            assert!(shoelace < (w - 1.0) * (h - 1.0) - 100.0);
            // the outline keeps clear of the count's pill by the gap
            let c = notch_centre(rect);
            let to_pill = |p: egui::Pos2| p.distance(pos2(p.x.clamp(c.x - len, c.x), c.y));
            assert!(pts.iter().all(|p| to_pill(*p) >= NOTCH_BADGE + NOTCH_GAP - 0.6), "{w}x{h} {len}");
            // and inside the box
            assert!(pts.iter().all(|p| rect.expand(0.01).contains(*p)), "{w}x{h} {len}");
        }
    }

    #[test]
    fn scrolling_keeps_the_rail_group_border_even() {
        use crate::kit::{Accent, Tokens};
        // Three buttons fit exactly. A fourth brings up the down arrow
        // without changing the panel's size.
        for small in [false, true] {
            let button = if small { RAIL_BTN_SMALL } else { RAIL_BTN };
            let width = button + 2.0 * GROUP_SIDE;
            let height = 2.0 * GROUP_PAD + GROUP_ARROW_H + 3.0 * (button + 8.0);
            let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, height));
            let render = |n| {
                let ctx = egui::Context::default();
                Tokens::new(Mode::Dark, Accent::Rose).apply(&ctx);
                set_rail_small(&ctx, small);
                let input = egui::RawInput { screen_rect: Some(rect), time: Some(0.0), ..Default::default() };
                let mut full = ctx.run_ui(input, |ui| {
                    let buttons: Vec<_> = (0..n).map(|_| GroupButton { icon: &icon::GEAR, hint: "", active: false, badge: None }).collect();
                    let mut open = true;
                    rail_group(ui, "admin", &mut open, &buttons, height, None);
                });
                full.textures_delta.clear();
                let mut img = image::RgbaImage::new(width as u32, height as u32);
                crate::kit::page::raster(&mut img, 0, height as u32, ctx.tessellate(full.shapes, 1.0));
                img
            };
            let (plain, scrolling) = (render(3), render(4));
            let (w, h) = plain.dimensions();
            assert_ne!(plain.get_pixel(w / 2, h - 12), scrolling.get_pixel(w / 2, h - 12));
            // Follow the two rounded edges, including their antialiased pixels.
            let core = rect.shrink(18.0);
            for (x, y, pixel) in plain.enumerate_pixels() {
                let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
                if p.y > core.bottom() && !core.x_range().contains(p.x) && core.distance_to_pos(p) >= 16.0 {
                    assert_eq!(pixel, scrolling.get_pixel(x, y), "{width} at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn the_rail_foot_lines_up_with_the_buttons_and_the_group() {
        let ctx = egui::Context::default();
        let mut out = Vec::new();
        for _ in 0..3 {
            out.clear();
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 900.0))), ..Default::default() };
            let mut full = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                    let rail_w = rail_w(ui.ctx());
                    let btn = rail_btn(ui.ctx());
                    let rail = Rect::from_min_size(pos2(0.0, 0.0), vec2(rail_w, 900.0));
                    let inside = Rect::from_min_max(rail.min + vec2((rail_w - btn) / 2.0, 18.0), rail.max - vec2((rail_w - btn) / 2.0, 16.0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(inside).layout(egui::Layout::top_down(egui::Align::Center)), |ui| {
                        egui::ScrollArea::vertical().id_salt("rail-buttons").max_height(600.0).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                let r = rail_button(ui, &icon::GEAR, false, None);
                                out.push(("plain", r.rect));
                                let mut open = true;
                                let bs = [GroupButton { icon: &icon::GEAR, hint: "", active: false, badge: None }, GroupButton { icon: &icon::GEAR, hint: "", active: false, badge: None }];
                                let g = ui.scope(|ui| { rail_group(ui, "admin", &mut open, &bs, 400.0, None); }).response.rect;
                                out.push(("group", g));
                            });
                        });
                        ui.scope_builder(egui::UiBuilder::new().max_rect(inside).layout(egui::Layout::bottom_up(egui::Align::Center)), |ui| {
                            let r = rail_button(ui, &icon::GEAR, false, None);
                            out.push(("foot", r.rect));
                        });
                    });
                });
            });
            full.textures_delta.clear();
        }
        let centre = out[0].1.center().x;
        assert!(out.iter().all(|(_, r)| (r.center().x - centre).abs() < 0.5), "{out:?}");
    }

    #[test]
    fn the_group_bounces_once_a_little_and_settles() {
        assert_eq!(spring(0.0), 0.0);
        assert_eq!(spring(SPRING_FOR), 1.0);
        let path: Vec<f32> = (0..=90).map(|i| spring(i as f32 / 100.0)).collect();
        let most = path.iter().cloned().fold(0.0, f32::max);
        // past its place, by less than a fifth, then back
        assert!(most > 1.03 && most < 1.2, "{most}");
        assert!((path[89] - 1.0).abs() < 0.01, "{}", path[89]);
    }

    #[test]
    fn hsl_is_css_hsl() {
        assert_eq!(hsl(0.0, 1.0, 0.5), Color32::from_rgb(255, 0, 0));
        assert_eq!(hsl(120.0, 1.0, 0.25), Color32::from_rgb(0, 128, 0));
        assert_eq!(hsl(210.0, 0.7, 0.34), Color32::from_rgb(26, 87, 147));
    }

    const WEB_HUES: [(&str, u32); 7] = [("creator:someone", 65), ("blue sky", 235), ("series:x", 234), ("meta:animated", 165), ("tree", 333), ("zzz", 61), ("species:fox", 235)];

    #[test]
    fn tag_hues_are_the_web_apps() {
        // from tagHue in apps/web/src/state/tagColor.ts
        for (tag, hue) in WEB_HUES {
            assert_eq!(tag_hue(tag), hue, "{tag}");
        }
    }
}
