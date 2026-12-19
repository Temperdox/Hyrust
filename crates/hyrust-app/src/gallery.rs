//! Every piece of the kit on one screen, laid out the same as
//! `tools/egui/gallery.html`, which shows the web app's own controls. The
//! two are compared picture against picture to check the kit.

use eframe::egui::{self, Ui, vec2};

use crate::kit::booru::{self, Fill, Sync, TagKind};
use crate::kit::chrome::Chip;
use crate::kit::menu::{MenuItem, MenuSection};
use crate::kit::icon;
use crate::kit::page::{Cell, State};
use crate::kit::shader::{self, Draw};
use crate::kit::{self, Accent, Button, Field, Kind, Mode, Tokens, text, tokens};

pub struct Gallery {
    server: String,
    key: String,
    empty: String,
    notes: String,
    mode: usize,
    sort: usize,
    tick: bool,
    untick: bool,
    amount: f32,
    rating: f32,
    /// Put the keyboard in the first field, to see the focused look.
    pub focus: bool,
    /// Put the form at the top left, where the web page's picture has it.
    pub top_left: bool,
    /// A plain picture, three wide by two high, standing for a thumbnail.
    picture: Option<egui::TextureHandle>,
    /// Show the booru's pieces in place of the management ones.
    pub booru: bool,
    query: String,
    layout: usize,
    switch: [bool; 2],
    /// The example dialog is open.
    pub confirm: bool,
}

impl Default for Gallery {
    fn default() -> Self {
        Self {
            server: "http://nas:8787".into(),
            key: "secret".into(),
            empty: String::new(),
            notes: "A text area\nwith two lines".into(),
            mode: 1,
            sort: 0,
            tick: true,
            untick: false,
            amount: 40.0,
            rating: 3.5,
            focus: false,
            top_left: false,
            picture: None,
            booru: false,
            query: String::new(),
            layout: 0,
            switch: [true, false],
            confirm: false,
        }
    }
}

impl Gallery {
    pub fn ui(&mut self, ui: &mut Ui) {
        if self.booru {
            return self.booru(ui);
        }
        let t = tokens(ui.ctx());
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas).inner_margin(24)).show(ui, |ui| {
            let top_left = self.top_left;
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
              // the form: width min(440px, 90vw); in the middle, or at the
              // top left for comparing with the web page's picture
              let (max, share) = (440.0f32, if top_left { 1.0 } else { 0.9 });
              let form = |ui: &mut Ui| {
                kit::card(ui, 28.0, |ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 14.0);
                    kit::say(ui, "Hyrust", 27.0, text::BOLD, t.text);
                    ui.horizontal_wrapped(|ui| {
                        ui.add(Button::new("Plain"));
                        ui.add(Button::new("Primary").primary());
                        ui.add(Button::new("Pressed").kind(Kind::On));
                        ui.add(Button::new("Danger").danger());
                        ui.add(Button::new("Link").link());
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.add(Button::new("Small").small());
                        ui.add(Button::new("Disabled").enabled(false));
                        ui.add(Button::new("Disabled").primary().enabled(false));
                    });
                    kit::segmented(ui, "mode", &mut self.mode, &["account", "invite key", "guest"]);
                    let server = kit::labelled_field(ui, "Server", Field::new(&mut self.server));
                    if std::mem::take(&mut self.focus) {
                        server.request_focus();
                    }
                    kit::labelled_field(ui, "Invite key", Field::new(&mut self.key).password());
                    kit::labelled_field(ui, "Empty", Field::new(&mut self.empty).hint("leave empty if the daemon runs with --no-auth"));
                    ui.horizontal_wrapped(|ui| {
                        kit::select(ui, "sort", &mut self.sort, &["import time", "file size", "random"], 160.0);
                        kit::checkbox(ui, &mut self.tick, "ticked");
                        kit::checkbox(ui, &mut self.untick, "not ticked");
                    });
                    kit::slider(ui, &mut self.amount, 0.0..=100.0, None);
                    kit::stars(ui, &mut self.rating);
                    let w = ui.available_width();
                    kit::drop_area(ui, vec2(w, 48.0), "Drop images here, or click to choose", "Release to add them");
                    kit::text_area(ui, &mut self.notes, "", None, 2);
                    ui.add(Button::new("Connect").fill());
                    // shaders: the accent gradient worked out per pixel, and
                    // foil drifting over a tint
                    if shader::available(ui.ctx()) && !top_left {
                        kit::caption(ui, "Shaders");
                        ui.horizontal(|ui| {
                            let (a, _) = ui.allocate_exact_size(vec2(120.0, 72.0), egui::Sense::hover());
                            shader::paint(ui.painter(), a, Draw::gradient(135.0, t.grad.0, t.grad.1).radius(kit::tokens::RADIUS_SM));
                            let (b, _) = ui.allocate_exact_size(vec2(120.0, 72.0), egui::Sense::hover());
                            shader::paint(ui.painter(), b, Draw::foil(t.card_soft, 0.35, 2.0, 0.25).radius(kit::tokens::RADIUS_SM));
                        });
                    }
                });
              };
              if top_left {
                  // side by side at fixed places, as the web page has them
                  let origin = ui.max_rect().min;
                  let place = |x: f32, w: f32| egui::Rect::from_min_size(origin + vec2(x, 0.0), vec2(w, 700.0));
                  ui.scope_builder(egui::UiBuilder::new().max_rect(place(0.0, max)), form);
                  ui.scope_builder(egui::UiBuilder::new().max_rect(place(max + 24.0, 560.0)), |ui| self.chrome(ui));
                  ui.scope_builder(egui::UiBuilder::new().max_rect(place(max + 24.0 + 560.0 + 24.0, 480.0)), |ui| self.page(ui));
              } else {
                  kit::column(ui, max, share, form);
                  ui.add_space(24.0);
                  kit::column(ui, 560.0, share, |ui| self.chrome(ui));
                  ui.add_space(24.0);
                  kit::column(ui, 480.0, share, |ui| self.page(ui));
                  ui.add_space(24.0);
              }
            });
        });
    }
}

impl Gallery {
    /// The booru's pieces, laid out as its page is: the bar across the
    /// top, the sidebar, and posts.
    fn booru(&mut self, ui: &mut Ui) {
        let l = booru::look(ui.ctx());
        let picture = self.picture.get_or_insert_with(|| {
            let image = egui::ColorImage::filled([150, 100], egui::Color32::from_rgb(0x4a, 0xa7, 0x8c));
            ui.ctx().load_texture("gallery-picture", image, egui::TextureOptions::LINEAR)
        });
        let picture = Some((picture.id(), vec2(150.0, 100.0)));
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            let all = ui.max_rect();
            booru::ground(ui, all);
            // the sidebar is 270 wide and goes away in a narrow window
            let side_w = if all.width() >= 720.0 { 270.0 } else { 0.0 };
            let top = egui::Rect::from_min_size(all.min, vec2(all.width(), booru::TOP_H));
            let side = egui::Rect::from_min_max(top.left_bottom(), egui::pos2(all.left() + side_w, all.bottom()));
            let main = egui::Rect::from_min_max(egui::pos2(side.right(), top.bottom()), all.max);
            if side_w > 0.0 {
                booru::side_ground(ui, side);
                ui.scope_builder(egui::UiBuilder::new().max_rect(side.shrink(14.0)), |ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                    booru::side_head(ui, "Search", None, false);
                    booru::search(ui, "gallery-search", &mut self.query, "tags, -tags, creator:name");
                    ui.add_space(8.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        booru::tool(ui, "layout", false);
                        booru::tool(ui, "surprise", true);
                    });
                    ui.add_space(16.0);
                    booru::side_head(ui, "Tags", Some("5"), true);
                    booru::tag_line(ui, "someone", Some("12"), TagKind::Creator);
                    booru::tag_line(ui, "a hero", Some("3"), TagKind::Character);
                    booru::tag_line(ui, "a story", Some("40"), TagKind::Series);
                    booru::tag_line(ui, "blue sky", Some("1204"), TagKind::General);
                    booru::tag_line(ui, "animated", Some("7"), TagKind::Meta);
                });
            }
            ui.scope_builder(egui::UiBuilder::new().max_rect(main.shrink(14.0)), |ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 14.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    booru::cell(ui, 150.0, picture, None);
                    booru::cell(ui, 150.0, picture, Some("GIF"));
                    booru::cell(ui, 150.0, picture, Some("0:12"));
                    booru::cell(ui, 150.0, None, None);
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    booru::button(ui, "favourite", Fill::Theme, false, true);
                    booru::button(ui, "kept", Fill::On, false, true);
                    booru::button(ui, "delete", Fill::Danger, false, true);
                    booru::button(ui, "disabled", Fill::Theme, false, false);
                    booru::button(ui, "cancel", Fill::Quiet, true, true);
                    booru::button(ui, "save", Fill::Theme, true, true);
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(12.0, 8.0);
                    booru::segmented(ui, "gallery-layout", &mut self.layout, &["grid", "full", "list"]);
                    let [a, b] = &mut self.switch;
                    booru::switch(ui, a);
                    booru::switch(ui, b);
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(12.0, 8.0);
                    booru::status_text(ui, "1204 posts", l.g1);
                    booru::status_text(ui, "\u{2502}", l.line);
                    booru::status_text(ui, "grid", l.g2);
                    booru::status_text(ui, "\u{2502}", l.line);
                    booru::sync(ui, "live", Sync::Live);
                    booru::sync(ui, "offline", Sync::Lost);
                });
            });
            // the bar lies over the page
            booru::top_ground(ui, top);
            ui.scope_builder(egui::UiBuilder::new().max_rect(top.shrink2(vec2(16.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                booru::brand(ui, "booru");
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    booru::nav_link(ui, "posts", Some("1204"), true);
                    booru::nav_link(ui, "favourites", Some("12"), false);
                    booru::nav_link(ui, "collections", None, false);
                });
                // as the page does at 720 and under: the bar's buttons go
                if all.width() > 720.0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        booru::top_button(ui, "register", true);
                        booru::top_button(ui, "sign in", false);
                    });
                }
            });
        });
    }

    /// What a page is made of: a section with a tag list, thumbnail
    /// cells, the status bar's pills, and a dialog.
    fn page(&mut self, ui: &mut Ui) {
        let picture = self.picture.get_or_insert_with(|| {
            let image = egui::ColorImage::filled([150, 100], egui::Color32::from_rgb(0x4a, 0xa7, 0x8c));
            ui.ctx().load_texture("gallery-picture", image, egui::TextureOptions::LINEAR)
        });
        let picture = Some((picture.id(), vec2(150.0, 100.0)));
        let top_left = self.top_left;
        ui.spacing_mut().item_spacing = vec2(0.0, 16.0);
        kit::section(ui, "tags", |_| {}, |ui| {
            kit::listbox(ui, "gallery-tags", 400.0, |ui| {
                kit::tag_row(ui, "creator:someone", Some("12"), false, true, false);
                kit::tag_row(ui, "character:a hero", Some("3"), true, true, false);
                kit::tag_row(ui, "series:a story", Some("40"), false, true, false);
                kit::tag_row(ui, "blue sky", Some("1,204"), false, true, false);
                kit::tag_row(ui, "meta:animated", None, false, false, false);
                kit::tag_row(ui, "page:3", None, false, false, true);
            });
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            kit::thumb_cell(ui, egui::Vec2::splat(120.0), Cell { picture, ..Default::default() });
            kit::thumb_cell(ui, egui::Vec2::splat(120.0), Cell { picture, inbox: true, selected: true, banner: Some("someone"), duration: Some("0:12"), crop: false, note: None });
            if !top_left {
                kit::thumb_cell(ui, egui::Vec2::splat(120.0), Cell::default());
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            kit::state_pill(ui, "live", State::Good);
            kit::state_pill(ui, "offline", State::Dead);
            kit::state_pill(ui, "connecting", State::Waiting);
            kit::state_pill(ui, "saving", State::Busy);
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            kit::status_text(ui, "1,204 files, 2 selected");
            if !top_left && ui.add(Button::new("Dialog").small()).clicked() {
                self.confirm = true;
            }
        });
        if self.confirm {
            let (close, dismissed) = kit::dialog(ui.ctx(), egui::Id::unique("gallery-dialog"), 460.0, "Delete 2 files?", |ui| {
                kit::paragraph(ui, "They go to the trash and can be brought back from there.");
                ui.horizontal(|ui| ui.add(Button::new("Delete").danger()).clicked() | ui.add(Button::new("Cancel")).clicked()).inner
            });
            if close || dismissed {
                self.confirm = false;
            }
        }
    }

    /// The app frame's pieces: rail, tabs, pills, chips, tags, a toast.
    fn chrome(&mut self, ui: &mut Ui) {
        let t = tokens(ui.ctx());
        kit::card(ui, 28.0, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = vec2(20.0, 0.0);
                // .rail: 76 wide, padding 18px 0 16px, 8px between buttons
                egui::Frame::NONE.fill(t.rail).corner_radius(12).inner_margin(egui::Margin { left: 11, right: 11, top: 18, bottom: 16 }).show(ui, |ui| {
                    ui.set_width(kit::RAIL_BTN);
                    ui.vertical_centered(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        kit::logo(ui);
                        ui.add_space(10.0);
                        let files = kit::rail_button(ui, &icon::GRID, true, Some("3"));
                        kit::tooltip(ui, &files, "files: everything, inbox and archive");
                        let inbox = kit::rail_button(ui, &icon::INBOX_TRAY, false, Some("12"));
                        kit::tooltip(ui, &inbox, "inbox (right-click: archive all)");
                        if inbox.secondary_clicked()
                            && let Some(p) = inbox.interact_pointer_pos()
                        {
                            kit::open_menu(ui.ctx(), egui::Id::unique("gallery-menu"), p);
                        }
                        kit::rail_button(ui, &icon::IMPORT, false, Some("99+"));
                        kit::rail_button(ui, &icon::COG, false, None);
                    });
                });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 14.0);
                    ui.horizontal_wrapped(|ui| {
                        // the bell: one count, and many
                        crate::notices::bell(ui, 7, false, 40.0);
                        crate::notices::bell(ui, 135, false, 40.0);
                        kit::tab(ui, Some(&icon::GRID), "files", Some("1,204"), true, true);
                        kit::tab(ui, Some(&icon::INBOX_TRAY), "inbox", Some("12"), false, true);
                        kit::tab(ui, Some(&icon::IMPORT), "downloads", None, false, false);
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        kit::stat_pill(ui, "files", "1,204");
                        kit::stat_pill(ui, "inbox", "12");
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        kit::chip(ui, "plain", Chip::Plain, false);
                        kit::chip(ui, "active", Chip::Active, false);
                        kit::chip(ui, "warn", Chip::Warn, false);
                        kit::chip(ui, "button", Chip::Plain, true);
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for tag in ["creator:someone", "blue sky", "meta:animated", "tree", "zzz"] {
                            kit::tag_chip(ui, tag);
                        }
                    });
                    ui.allocate_ui(vec2(ui.available_width().min(360.0), 0.0), |ui| {
                        kit::toast(ui, "Downloading", "14 of 40 files", false, Some(Some(0.35)));
                    });
                    kit::progress(ui, None, Some(ui.available_width().min(360.0)));
                });
            });
        });
        let menu = [
            MenuSection { title: Some("inbox"), items: vec![MenuItem::new("Archive all").icon(&icon::ARCHIVE_BOX), MenuItem::new("Refresh").icon(&icon::REFRESH)] },
            MenuSection { title: None, items: vec![MenuItem::new("Delete all").icon(&icon::TRASH_CAN).danger()] },
        ];
        kit::context_menu(ui.ctx(), egui::Id::unique("gallery-menu"), &menu);
    }
}

/// Switch the theme from the gallery's command line.
pub fn theme(light: bool, accent: Accent) -> Tokens {
    Tokens::new(if light { Mode::Light } else { Mode::Dark }, accent)
}
