//! The context menu (`.context-menu` in `apps/web/src/styles.css`), a
//! piece of its own so that anything can have one: a page's files, a
//! tab, a rail button, a tag, a post.
//!
//! A menu has an id. [`open_menu`] opens it at a place (or
//! [`open_on`] where a response was right-clicked); [`context_menu`],
//! called every frame with the menu's lines, draws it while it is open
//! and gives the line chosen. What the menu is about (which tab, which
//! file) is kept beside it with [`open_about`] and read with [`about`].

use eframe::egui::{self, Area, CursorIcon, Id, Order, Pos2, Rect, Response, Sense, Stroke, StrokeKind, pos2, vec2};

use super::icon::{self, Icon};
use super::paint::{self, corner};
use super::text::{self, BODY, BOLD};
use super::tokens::tokens;

/// One line of a context menu.
pub struct MenuItem<'a> {
    pub icon: Option<&'a Icon>,
    pub label: &'a str,
    pub danger: bool,
    pub enabled: bool,
}

impl<'a> MenuItem<'a> {
    pub fn new(label: &'a str) -> Self {
        Self { icon: None, label, danger: false, enabled: true }
    }

    pub fn icon(mut self, icon: &'a Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// A group of lines under an optional small heading (`.menu-section`,
/// `.menu-title`). Groups are ruled apart.
pub struct MenuSection<'a> {
    pub title: Option<&'a str>,
    pub items: Vec<MenuItem<'a>>,
}

/// Open a context menu at `at` (usually where the pointer was pressed).
/// It stays until something is chosen or a press lands elsewhere.
pub fn open_menu(ctx: &egui::Context, id: Id, at: Pos2) {
    ctx.data_mut(|d| d.insert_temp(id, at));
}

/// `.context-menu`: show the menu `id` if it is open. Gives the chosen
/// line as (section, item) and closes.
pub fn context_menu(ctx: &egui::Context, id: Id, sections: &[MenuSection<'_>]) -> Option<(usize, usize)> {
    let at: Pos2 = ctx.data(|d| d.get_temp(id))?;
    let t = tokens(ctx);
    // lines: 13.5px medium, padding 6px 10px, 9px between icon and text
    let row_h = (BODY * 1.2).round() + 12.0;
    let mut width: f32 = 160.0;
    let mut height = 12.0;
    for (s, section) in sections.iter().enumerate() {
        if let Some(title) = section.title {
            width = width.max(text::line(ctx, &title.to_uppercase(), 10.5, BOLD, t.muted, text::NORMAL).size().x + 20.0 + 12.0);
            height += 10.5 * text::NORMAL + 9.0;
        }
        for item in &section.items {
            let w = text::line(ctx, item.label, BODY, 500.0, t.text, 1.2).size().x + 20.0 + if item.icon.is_some() { 24.0 } else { 0.0 };
            width = width.max(w + 12.0);
            height += row_h + 2.0;
        }
        // .menu-section: padding 2px 0 4px and a rule, but for the last
        height += if s + 1 < sections.len() { 2.0 + 4.0 + 1.0 + 2.0 } else { 2.0 };
    }
    let screen = ctx.content_rect();
    let at = pos2(at.x.min(screen.right() - width - 4.0).max(screen.left() + 4.0), at.y.min(screen.bottom() - height - 4.0).max(screen.top() + 4.0));
    let mut chosen = None;
    let area = Area::new(id).order(Order::Foreground).fixed_pos(at).show(ctx, |ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::click());
        let painter = ui.painter().clone();
        paint::shadow(&painter, rect, 14.0, t.shadow_pop);
        painter.rect(rect, corner(14.0), t.card, Stroke::new(1.0, t.line_strong), StrokeKind::Inside);
        let (left, right) = (rect.left() + 7.0, rect.right() - 7.0);
        let mut y = rect.top() + 7.0;
        for (s, section) in sections.iter().enumerate() {
            y += 2.0;
            if let Some(title) = section.title {
                // .menu-title: 10.5px bold capitals, letter-spacing 0.08em
                let g = text::spaced(ctx, &title.to_uppercase(), 10.5, BOLD, t.muted, text::NORMAL, 0.08 * 10.5);
                painter.with_clip_rect(Rect::from_min_max(pos2(left, y), pos2(right, y + 40.0))).galley(pos2(left + 10.0, y + 6.0), g, t.muted);
                y += 10.5 * text::NORMAL + 9.0;
            }
            for (i, item) in section.items.iter().enumerate() {
                let row = Rect::from_min_max(pos2(left, y), pos2(right, y + row_h));
                let r = ui.interact(row, id.with((s, i)), if item.enabled { Sense::click() } else { Sense::hover() });
                let hovered = item.enabled && r.hovered();
                if hovered {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    painter.rect_filled(row, corner(8.0), if item.danger { t.danger_soft } else { t.card_hover });
                }
                let mut ink = if item.danger { t.danger } else { t.text };
                if !item.enabled {
                    ink = super::widgets::faded(ink, 0.4, t.card);
                }
                let mut x = row.left() + 10.0;
                if let Some(icon) = item.icon {
                    // .menu-icon: 15px, at 75% opacity
                    let small = Icon { size: 15.0, ..*icon };
                    icon::paint(&painter, &small, pos2(x + 7.5, row.center().y), ink.gamma_multiply(0.75));
                    x += 15.0 + 9.0;
                }
                let g = text::line(ctx, item.label, BODY, 500.0, ink, 1.2);
                painter.with_clip_rect(row).galley(pos2(x, row.center().y - g.size().y / 2.0 + 1.0), g, ink);
                if r.clicked() {
                    chosen = Some((s, i));
                }
                y += row_h + 2.0;
            }
            if s + 1 < sections.len() {
                y += 4.0;
                painter.line_segment([pos2(left, y + 0.5), pos2(right, y + 0.5)], Stroke::new(1.0, t.line));
                y += 1.0 + 2.0;
            }
        }
    });
    let pressed_elsewhere = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p)));
    // the press that opened it is not a press elsewhere
    let fresh: bool = ctx.data(|d| d.get_temp(id.with("seen"))).unwrap_or(false);
    ctx.data_mut(|d| d.insert_temp(id.with("seen"), true));
    if chosen.is_some() || ctx.input(|i| i.key_pressed(egui::Key::Escape)) || (pressed_elsewhere && fresh) {
        ctx.data_mut(|d| {
            d.remove::<Pos2>(id);
            d.remove::<bool>(id.with("seen"));
        });
    }
    chosen
}

/// Open the menu `id` where `response` was right-clicked. Says whether
/// it was.
pub fn open_on(response: &Response, id: Id) -> bool {
    let Some(at) = response.secondary_clicked().then(|| response.interact_pointer_pos()).flatten() else { return false };
    open_menu(&response.ctx, id, at);
    true
}

/// [`open_menu`], keeping what the menu is about (which tab, which post)
/// until it closes: [`about`] gives it back.
pub fn open_about<T: Clone + Send + Sync + 'static>(ctx: &egui::Context, id: Id, at: Pos2, what: T) {
    open_menu(ctx, id, at);
    ctx.data_mut(|d| d.insert_temp(id.with("about"), what));
}

/// What the open menu `id` is about, as [`open_about`] was told.
pub fn about<T: Clone + Send + Sync + 'static>(ctx: &egui::Context, id: Id) -> Option<T> {
    ctx.data(|d| d.get_temp::<Pos2>(id).and_then(|_| d.get_temp(id.with("about"))))
}

/// Whether the menu `id` is open.
pub fn menu_open(ctx: &egui::Context, id: Id) -> bool {
    ctx.data(|d| d.get_temp::<Pos2>(id).is_some())
}
