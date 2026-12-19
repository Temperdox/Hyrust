//! Tags offered under a field as they are typed (`.suggestions
//! .floating`): one piece for every field that takes tags. A page keeps
//! one [`Suggest`] and calls [`Suggest::under`] after each of its tag
//! fields; whichever has the focus is the one served.
//!
//! The word being typed is the last one of the field (after the last
//! space, or the last comma, as the field separates its tags). Up and
//! down move through the list, Tab or Enter takes the lit one, a press
//! takes the one pressed. With nothing lit, Enter is the field's own.

use std::sync::{Arc, mpsc};

use eframe::egui::{self, Context, Id, Rect, Response, UiBuilder, pos2, vec2};
use hyrust_client::Client;
use hyrust_client::booru::Booru;

use crate::kit::text::{self, BODY};
use crate::kit::tokens::{CONTROL_H, RADIUS_SM};
use crate::kit::{self, paint, tokens};
use crate::search::commas;

/// How a field separates its tags.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sep {
    /// By spaces, a tag's own spaces written as underscores.
    Space,
    /// By commas, tags as they are.
    Comma,
    /// A box of lines in e621's search syntax (stream mode's lists): tags
    /// apart by spaces and line ends, underscores for their own spaces,
    /// `-` and `~` before one, brackets around some.
    Lines,
}

/// The word of `text` being typed: where it starts, whether it is
/// negated (a leading `-`, where the field takes those), and the tag
/// begun, as tags are stored (lower case, spaces for underscores).
fn word(text: &str, sep: Sep, negatives: bool) -> (usize, bool, String) {
    let cut = match sep {
        Sep::Space => text.rfind(' ').map_or(0, |i| i + 1),
        Sep::Comma => text.rfind(',').map_or(0, |i| i + 1),
        Sep::Lines => text.char_indices().rev().find(|(_, c)| c.is_whitespace() || *c == '(').map_or(0, |(i, c)| i + c.len_utf8()),
    };
    // `~tag` (either of these): the mark stays, the tag after it is the word
    let cut = if sep == Sep::Lines && text[cut..].starts_with('~') { cut + 1 } else { cut };
    let rest = &text[cut..];
    // after a comma, the space that follows it is not the tag's
    let lead = rest.len() - rest.trim_start().len();
    let (cut, rest) = (cut + lead, &rest[lead..]);
    let negative = negatives && rest.starts_with('-');
    let begun = rest.strip_prefix('-').filter(|_| negative).unwrap_or(rest);
    let begun = if sep == Sep::Comma { begun.to_string() } else { begun.replace('_', " ") };
    (cut, negative, begun.to_lowercase())
}

/// `text` with its last word replaced by `tag`, ready for the next one.
fn taken(text: &str, cut: usize, negative: bool, tag: &str, sep: Sep) -> String {
    let (tag, after) = match sep {
        Sep::Space | Sep::Lines => (tag.replace(' ', "_"), " "),
        Sep::Comma => (tag.to_string(), ", "),
    };
    format!("{}{}{tag}{after}", &text[..cut], if negative { "-" } else { "" })
}

/// Tags offered, each with how many files carry it where that is known.
type Hits = Vec<(String, Option<u64>)>;
type Fetch = Arc<dyn Fn(&str) -> Hits + Send + Sync>;
/// An answer: the field it is for, the word it answers, the tags.
type Answer = (Id, String, Hits);

pub struct Suggest {
    fetch: Fetch,
    tx: mpsc::Sender<Answer>,
    rx: mpsc::Receiver<Answer>,
    /// The field served, and the word of it the tags offered answer.
    field: Option<Id>,
    asked: String,
    hits: Hits,
    /// The lit row: none until an arrow key lights one.
    lit: Option<usize>,
    /// Where the list was drawn, while it shows.
    offered: Option<Rect>,
}

impl Suggest {
    /// Tags of a library: as they are stored (for fields that tag or
    /// make rules), or with `display` as a search shows them (siblings
    /// under their ideal).
    pub fn tags(client: Client, display: bool) -> Self {
        Self::with(Arc::new(move |prefix: &str| {
            let hits = if display { client.autocomplete_display(prefix, None, 12) } else { client.autocomplete(prefix, None, 12) };
            hits.unwrap_or_default().into_iter().map(|h| (h.tag, Some(h.count))).collect()
        }))
    }

    /// Tags on Nexus's games.
    pub fn games(client: Client) -> Self {
        Self::with(Arc::new(move |prefix: &str| client.game_tags(prefix, 12).unwrap_or_default().into_iter().map(|h| (h.tag, Some(h.count))).collect()))
    }

    /// Tags on Vellum's stories.
    pub fn stories(client: Client) -> Self {
        Self::with(Arc::new(move |prefix: &str| client.story_tags(prefix, 12).unwrap_or_default().into_iter().map(|h| (h.tag, Some(h.count))).collect()))
    }

    /// Tags of a booru, as its search takes them.
    pub fn booru(booru: Booru) -> Self {
        Self::with(Arc::new(move |prefix: &str| booru.tags(prefix).unwrap_or_default().into_iter().map(|(tag, count)| (tag.replace('_', " "), Some(count))).collect()))
    }

    fn with(fetch: Fetch) -> Self {
        let (tx, rx) = mpsc::channel();
        Self { fetch, tx, rx, field: None, asked: String::new(), hits: Vec::new(), lit: None, offered: None }
    }

    /// Serve the field `r` (just drawn) holding `text`. True when a tag
    /// was taken, which changed the text: the field's own Enter is then
    /// not to be acted on.
    pub fn under(&mut self, ctx: &Context, r: &Response, text: &mut String, sep: Sep, negatives: bool) -> bool {
        while let Ok((field, prefix, hits)) = self.rx.try_recv() {
            if self.field == Some(field) && prefix == self.asked {
                // a tag stream mode hides is not spelt out
                self.hits = hits.into_iter().filter(|h| !crate::stream::hidden_tag(&h.0)).collect();
            }
        }
        let mine = self.field == Some(r.id);
        let focused = r.has_focus();
        // a press on the list takes the focus from the field before it is
        // seen here, and Enter gives it up: the field is still the one
        let on_list = mine && self.offered.is_some_and(|rect| ctx.pointer_latest_pos().is_some_and(|p| rect.contains(p)));
        let entered = mine && r.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter));
        if !(focused || on_list || entered) {
            if mine {
                (self.field, self.offered) = (None, None);
                self.hits.clear();
            }
            return false;
        }
        if !mine {
            (self.field, self.offered, self.lit) = (Some(r.id), None, None);
            self.asked.clear();
            self.hits.clear();
        }
        // in a box of lines Enter has already written its line end: with a
        // row lit it takes that row instead
        let mut take: Option<String> = None;
        if sep == Sep::Lines && focused && text.ends_with('\n') && ctx.input(|i| i.key_pressed(egui::Key::Enter)) && let Some(hit) = self.lit.and_then(|i| self.hits.get(i)) {
            take = Some(hit.0.clone());
            text.pop();
        }
        let (cut, negative, begun) = word(text, sep, negatives);
        if take.is_some() {
            // the word is the one the lit row answers
        } else if begun != self.asked {
            self.asked = begun.clone();
            self.lit = None;
            if begun.is_empty() || begun.starts_with("system:") {
                self.hits.clear();
            } else {
                // what is shown stays until the answer comes
                let (fetch, tx, wake, field, prefix) = (Arc::clone(&self.fetch), self.tx.clone(), ctx.clone(), r.id, begun.clone());
                std::thread::spawn(move || {
                    let hits = fetch(&prefix);
                    let _ = tx.send((field, prefix, hits));
                    wake.request_repaint();
                });
            }
        }
        if focused && !self.hits.is_empty() && take.is_none() {
            // up, down and Tab belong to the list here: without this egui
            // moves the focus to the next widget with them
            ctx.memory_mut(|m| m.set_focus_lock_filter(r.id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false }));
            let (down, up, tab, escape) = ctx.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::Tab), i.key_pressed(egui::Key::Escape)));
            let last = self.hits.len() - 1;
            if down {
                self.lit = Some(self.lit.map_or(0, |i| (i + 1).min(last)));
            }
            if up {
                self.lit = self.lit.and_then(|i| i.checked_sub(1));
            }
            if tab {
                take = self.hits.get(self.lit.unwrap_or(0)).map(|h| h.0.clone());
            }
            if escape {
                self.hits.clear();
            }
        }
        if entered && let Some(hit) = self.lit.and_then(|i| self.hits.get(i)) {
            take = Some(hit.0.clone());
        }
        if self.hits.is_empty() || begun.is_empty() {
            self.offered = None;
        } else {
            // rows: 13.5px medium, padding 5px 10px; the list: padding 6px, at most 340px
            let t = tokens(ctx);
            let row_h = (BODY * text::NORMAL).round() + 10.0;
            // `r` is the text inside the field's pill: the list is as wide as
            // the pill (13px of padding each side) and 4px under it
            // exactly as wide as the field (the owner, 2026-12-08)
            let width = r.rect.width() + 26.0;
            let height = (self.hits.len() as f32 * row_h).min(340.0 - 14.0) + 14.0;
            // (a box of lines: under the whole box)
            let at = pos2(r.rect.left() - 13.0, if sep == Sep::Lines { r.rect.bottom() + 9.0 + 4.0 } else { r.rect.center().y + CONTROL_H / 2.0 + 4.0 });
            let pressed = ctx.input(|i| i.pointer.primary_pressed());
            let moved = ctx.input(|i| i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::ArrowUp));
            let area = egui::Area::new(Id::unique("hyrust-tags-offered")).order(egui::Order::Tooltip).fixed_pos(at).show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::click());
                let painter = ui.painter().clone();
                paint::shadow(&painter, rect, RADIUS_SM, t.shadow_pop);
                painter.rect(rect, paint::corner(RADIUS_SM), t.card, egui::Stroke::new(1.0, t.line_strong), egui::StrokeKind::Inside);
                ui.scope_builder(UiBuilder::new().max_rect(rect.shrink(7.0)), |ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        for (i, (hit, count)) in self.hits.iter().enumerate() {
                            let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), egui::Sense::click());
                            if response.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if response.hovered() || Some(i) == self.lit {
                                ui.painter().rect_filled(row, paint::corner(8.0), t.select_soft());
                            }
                            if Some(i) == self.lit && moved {
                                ui.scroll_to_rect(row, None);
                            }
                            let ink = kit::namespace_color(&t, hit);
                            let mut right = row.right() - 10.0;
                            if let Some(count) = count {
                                let g = text::line(ui.ctx(), &format!("({})", commas(*count)), BODY, 500.0, t.muted, text::NORMAL);
                                right -= g.size().x;
                                ui.painter().galley(pos2(right, row.center().y - g.size().y / 2.0), g, t.muted);
                                right -= 12.0;
                            }
                            let g = text::line(ui.ctx(), &format!("{}{hit}", if negative { "-" } else { "" }), BODY, 500.0, ink, text::NORMAL);
                            let at = pos2(row.left() + 10.0, row.center().y - g.size().y / 2.0);
                            let wide = g.size().x;
                            ui.painter().with_clip_rect(Rect::from_min_max(row.min, pos2(right, row.bottom()))).galley(at, g, ink);
                            if negative {
                                // .neg: struck through
                                ui.painter().hline(at.x..=(at.x + wide).min(right), row.center().y + 1.0, egui::Stroke::new(1.0, ink));
                            }
                            // taken on the press, as the web's does (onMouseDown)
                            if pressed && response.hovered() {
                                take = Some(hit.clone());
                            }
                        }
                    });
                });
                rect
            });
            self.offered = Some(area.inner);
        }
        let Some(tag) = take else { return false };
        *text = taken(text, cut, negative, &tag, sep);
        // the caret goes after what was written, and the field keeps the focus
        if let Some(mut state) = egui::TextEdit::load_state(ctx, r.id) {
            let end = egui::text::CCursor::new(text.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ctx, r.id);
        }
        r.request_focus();
        (self.offered, self.lit) = (None, None);
        self.hits.clear();
        self.asked.clear();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_word_is_the_one_being_typed() {
        assert_eq!(word("red_fox -blu", Sep::Space, true), (8, true, "blu".to_string()));
        assert_eq!(word("red_fox -blu", Sep::Space, false), (8, false, "-blu".to_string()));
        assert_eq!(word("Creator:Some_O", Sep::Space, false), (0, false, "creator:some o".to_string()));
        assert_eq!(word("source:phone, creator:m", Sep::Comma, false), (14, false, "creator:m".to_string()));
        assert_eq!(word("rating:explicit\n( ~species:dra", Sep::Lines, true), (19, false, "species:dra".to_string()));
        assert_eq!(word("a b\n-red_f", Sep::Lines, true), (4, true, "red f".to_string()));
        assert_eq!(taken("a b\n-red_f", 4, true, "red fox", Sep::Lines), "a b\n-red_fox ");
        assert_eq!(word("done ", Sep::Space, true), (5, false, String::new()));
    }

    #[test]
    fn a_taken_tag_replaces_the_word_and_leaves_room_for_the_next() {
        assert_eq!(taken("red_fox -blu", 8, true, "blue eyes", Sep::Space), "red_fox -blue_eyes ");
        assert_eq!(taken("source:phone, creator:m", 14, false, "creator:me too", Sep::Comma), "source:phone, creator:me too, ");
        assert_eq!(taken("fo", 0, false, "fox", Sep::Space), "fox ");
    }
}
