//! The settings page's cards for what is about this screen and not the
//! library: stream mode (`StreamModeCard`) and the background pictures
//! (`BackdropCard`). Both are kept with the app's settings.

use eframe::egui::{Align, Id, Layout, Ui, vec2};

use crate::backdrop::{self, UNITS};
use crate::keys::{note, wrapped};
use crate::kit::text::{BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::Tokens;
use crate::kit::{self, Button, Field};
use crate::stream::{self, Profile, Scope, clean};

fn lines(text: &str) -> Vec<String> {
    clean(&text.lines().collect::<Vec<_>>())
}

/// The stream mode card: the switches, the profiles, and the one
/// profile being edited. Nothing of a profile changes until it is saved.
pub struct StreamCard {
    /// Whose stream mode this is.
    scope: Scope,
    /// The id of the profile in the editor.
    editing: String,
    /// The profile as it was when the editor's fields were filled from it.
    loaded: Option<Profile>,
    name: String,
    blur: String,
    hide: String,
    deleting: bool,
    /// The booru's search builder, under the card there.
    builder: Option<crate::builder::Builder>,
}

impl StreamCard {
    /// The search builder (the booru's), as a card of its own: its line
    /// goes into this profile's blur or hide list, to be saved with it
    /// (`pzAdd`). Gives what to say when it did.
    pub fn builder_ui(&mut self, ui: &mut Ui, t: &Tokens, suggest: &mut crate::suggest::Suggest, finder: Option<stream::Finder>) -> Option<String> {
        let add = self.builder.get_or_insert_with(crate::builder::Builder::new).ui(ui, t, suggest, finder)?;
        let (list, kind, line) = match add {
            crate::builder::Add::Blur(line) => (&mut self.blur, "blur", line),
            crate::builder::Add::Hide(line) => (&mut self.hide, "hide", line),
        };
        let mut lines: Vec<String> = list.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
        // "*" already catches everything, so a list that was only "*" is narrowed to the new line
        let was = lines.len() == 1 && lines[0] == "*";
        if was {
            lines.clear();
        }
        if !lines.contains(&line) {
            lines.push(line);
        }
        *list = lines.join("
");
        Some(format!("{} the {kind} list: save to use it", if was { "replaced * in" } else { "added to" }))
    }

    pub fn new(scope: Scope) -> Self {
        let mode = scope.mode();
        let editing = mode.active.first().cloned().or_else(|| mode.profiles.first().map(|p| p.id.clone())).unwrap_or_default();
        Self { scope, editing, loaded: None, name: String::new(), blur: String::new(), hide: String::new(), deleting: false, builder: None }
    }

    pub fn ui(&mut self, ui: &mut Ui, t: &Tokens, suggest: &mut crate::suggest::Suggest) {
        let before = self.scope.mode();
        let mut mode = before.clone();
        if !mode.profiles.iter().any(|p| p.id == self.editing) {
            self.editing = mode.profiles.first().map(|p| p.id.clone()).unwrap_or_default();
        }
        let things = self.scope.things();
        // what it does to them, and what a list can say of them besides tags
        let (blurs, hides, more) = match self.scope {
            Scope::Nexus => ("pictures, titles and details show blurred: library, game page, downloads, notices", "the game is left out entirely: no card, no page, no download", "A plain word also finds a game by its title or developer, as the search box does (grove catches a game named so, -grove spares it); a tag with a namespace (engine:, collection: and the rest) goes by the game's own tags only. "),
            Scope::Vellum => ("titles, summaries, authors' pictures and the text itself show blurred", "the story is left out entirely, and so are authors with no other story", "A plain word also finds a story by its title or author. rating:explicit, rating:mature, rating:teen and rating:general go by a story's rating. "),
            Scope::Files | Scope::Booru => ("the picture shows blurred: grid, viewer, duplicates", "the file is left out entirely: no cell, no picture", ""),
        };
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "stream mode", 14.0, BOLD, t.text);
            note(ui, &format!("So the app can be shown without showing what is in it. Tags use e621's search syntax, with underscores for the spaces inside a tag. Each tag on a line counts on its own (a b catches {things} with either); wrap tags in parentheses to need all of them: ( a b ). Inside brackets, ~ means or and - means not, and groups nest: ( rating:explicit ( ~species:dragon ~species:wolf ) ). At the top of a line -tag spares {things} with that tag. A line of nothing but -tags turns the list round: everything is caught except {things} with those tags, whatever its other lines say ( -a -b spares either, -( a b ) only those with both). Wildcards work (* everything, species:* a namespace, *dragon* any tag with the word). {more}Kept with this app's settings only. The files, Nexus, Vellum and the booru each keep their own."), t);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                kit::say(ui, "blur strength", 12.5, SEMIBOLD, t.muted);
                let mut strength = mode.strength as f32;
                if kit::slider(ui, &mut strength, 4.0..=60.0, None).changed() {
                    mode.strength = strength.round() as u32;
                }
                kit::say(ui, &mode.strength.to_string(), 12.5, REGULAR, t.muted);
            });
            // `.stream-profiles`
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                kit::say(ui, "profiles", 13.0, BOLD, t.text);
                kit::say(ui, "Tick the ones to use: stream mode blurs and hides what any ticked profile lists. Press a name to edit it. Each profile has its own blur and hide switch, under its name.", 12.0, REGULAR, t.muted);
            });
            let mut add = false;
            // "new profile" at the far right, away from the profiles' own buttons
            ui.allocate_ui_with_layout(vec2(ui.available_width(), kit::tokens::CONTROL_H), Layout::right_to_left(Align::Min), |ui| {
              ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
              add = ui.allocate_ui_with_layout(vec2(0.0, kit::tokens::CONTROL_H), Layout::right_to_left(Align::Center), |ui| ui.add(Button::new("new profile").small()).clicked()).inner;
              ui.add_space(10.0);
              // the profiles fill the rest from the left, onto more rows when they are many
              ui.allocate_ui_with_layout(vec2(ui.available_width(), kit::tokens::CONTROL_H), Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| {
                for p in &mode.profiles {
                    let mut used = mode.active.contains(&p.id);
                    // in the middle of the name's button beside it, not at the row's top
                    let ticked = ui
                        .allocate_ui_with_layout(vec2(18.0, kit::tokens::CONTROL_H), Layout::top_down(Align::Center).with_main_align(Align::Center), |ui| kit::checkbox(ui, &mut used, ""))
                        .inner;
                    kit::tooltip(ui, &ticked, "use this profile");
                    if ticked.changed() {
                        if used {
                            mode.active.push(p.id.clone());
                        } else {
                            mode.active.retain(|id| *id != p.id);
                        }
                    }
                    let name = Button::new(&p.name).small();
                    let pressed = ui.add(if p.id == self.editing { name.primary() } else { name });
                    kit::tooltip(ui, &pressed, "edit this profile");
                    if pressed.clicked() {
                        self.editing = p.id.clone();
                    }
                    ui.add_space(8.0);
                }
              });
            });
            if add {
                self.editing = mode.add_profile();
            }
            if mode.active.is_empty() {
                wrapped(ui, "No profile is ticked: stream mode blurs and hides nothing until one is.", 12.5, t.danger);
            } else if mode.paused && mode.profiles.iter().any(|p| mode.active.contains(&p.id) && (p.blur_on || p.hide_on)) {
                wrapped(ui, "Stream mode is switched off as a whole (the stream mode pill at the bottom of the window): nothing is blurred or hidden until it is switched back on there.", 12.5, t.muted);
            }
            // `StreamProfileEditor`
            let Some(at) = mode.profiles.iter().position(|p| p.id == self.editing) else { return };
            let saved = mode.profiles[at].clone();
            if self.loaded.as_ref() != Some(&saved) {
                (self.name, self.blur, self.hide) = (saved.name.clone(), clean(&saved.blur).join("\n"), clean(&saved.hide).join("\n"));
                self.loaded = Some(saved.clone());
            }
            let only = mode.profiles.len() == 1;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                kit::say(ui, "profile name", 12.5, SEMIBOLD, t.muted);
                Field::new(&mut self.name).width(240.0).id(Id::unique("stream-profile-name")).show(ui);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let delete = ui.add(Button::new("delete profile").small().danger().enabled(!only));
                    if only {
                        kit::tooltip(ui, &delete, "the last profile stays: there is always one to edit");
                    }
                    self.deleting |= delete.clicked();
                });
            });
            // `.stream-switches`: this profile's own blur and hide switch
            let (mut blur_on, mut hide_on) = (saved.blur_on, saved.hide_on);
            for (on, label, does, what) in [(&mut blur_on, "blur", blurs, "blur"), (&mut hide_on, "hide", hides, "hide")] {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let ticked = kit::checkbox(ui, on, label);
                    kit::tooltip(ui, &ticked, &format!("{what} with this profile. Unticked, its {what} list is kept and does nothing; the other profiles are left as they are"));
                    kit::say(ui, does, 12.5, REGULAR, t.muted);
                });
            }
            let half = ((ui.available_width() - 12.0) / 2.0).max(120.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                for (title, on, text, hint) in [("blur these", blur_on, &mut self.blur, "*"), ("hide these", hide_on, &mut self.hide, if self.scope == Scope::Nexus { "collection:private" } else { "rating:explicit" })] {
                    ui.allocate_ui_with_layout(vec2(half, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            kit::say(ui, title, 12.5, BOLD, t.text);
                            if !on {
                                kit::say(ui, "off for this profile", 12.0, REGULAR, t.muted);
                            }
                        });
                        let r = kit::text_area(ui, text, hint, Some(half), 5);
                        suggest.under(ui.ctx(), &r, text, crate::suggest::Sep::Lines, true);
                    });
                }
            });
            // they change at once, as the profile's tick does: what is typed and not saved stays
            if (blur_on, hide_on) != (saved.blur_on, saved.hide_on) {
                // switching one on switches stream mode on, if the pill had it all off
                if (blur_on && !saved.blur_on) || (hide_on && !saved.hide_on) {
                    mode.paused = false;
                }
                (mode.profiles[at].blur_on, mode.profiles[at].hide_on) = (blur_on, hide_on);
                self.loaded = Some(mode.profiles[at].clone());
            }
            let name = self.name.trim().chars().take(40).collect::<String>();
            let (blur, hide) = (lines(&self.blur), lines(&self.hide));
            let dirty = name != saved.name || blur != clean(&saved.blur) || hide != clean(&saved.hide);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if ui.add(Button::new("save profile").primary().enabled(dirty && !name.is_empty())).clicked() {
                        mode.profiles[at] = Profile { id: saved.id.clone(), name, blur, hide, blur_on, hide_on };
                    }
                    if ui.add(Button::new("revert").enabled(dirty)).clicked() {
                        self.loaded = None;
                    }
                });
            });
        });
        if self.deleting {
            let name = mode.profiles.iter().find(|p| p.id == self.editing).map(|p| p.name.clone()).unwrap_or_default();
            let ((yes, no), dismissed) = kit::dialog(ui.ctx(), Id::unique("stream-profile-delete"), 440.0, &format!("Delete the profile \u{201c}{name}\u{201d}?"), |ui| {
                kit::paragraph(ui, "Its blur and hide lists are deleted with it. This cannot be undone.");
                ui.horizontal(|ui| (ui.add(Button::new("delete profile").primary()).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
            });
            let yes = yes || kit::dialog_enter(ui.ctx(), Id::unique("stream-profile-delete"));
            if yes && mode.profiles.len() > 1 {
                mode.profiles.retain(|p| p.id != self.editing);
                mode.active.retain(|id| *id != self.editing);
            }
            if yes || no || dismissed {
                self.deleting = false;
            }
        }
        if mode != before {
            self.scope.set(mode);
        }
    }
}

/// The background pictures card. `every` is the number as typed; `booru`:
/// shown on the booru's settings, where the pictures are its posts.
pub fn backdrop_card(ui: &mut Ui, t: &Tokens, every: &mut String) {
    let before = backdrop::get();
    let mut s = before.clone();
    kit::card(ui, 16.0, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        kit::say(ui, "background pictures", 14.0, BOLD, t.text);
        note(ui, "Shows random pictures from your archive behind the app (from all your files while nothing is archived yet), each fading into the next. Off unless you turn it on, and kept with this app's settings only. Stream mode is obeyed: a picture it blurs or hides is never used, and one that is showing when stream mode comes on is replaced at once.", t);
        kit::checkbox(ui, &mut s.enabled, "show archive pictures as the background");
        // `.backdrop-every`
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            kit::say(ui, "a new picture every", 12.5, REGULAR, t.text);
            let field = Field::new(every).width(90.0).id(Id::unique("backdrop-every")).show(ui);
            if field.changed()
                && let Ok(n) = every.trim().parse::<f64>()
                && n.is_finite()
                && n > 0.0
            {
                s.every = n;
            }
            if !field.has_focus() && every.trim().parse::<f64>().ok() != Some(s.every) {
                *every = s.every.to_string();
            }
            let mut unit = UNITS.iter().position(|u| u.0 == s.unit).unwrap_or(1);
            if kit::segmented(ui, "backdrop-unit", &mut unit, &UNITS.map(|u| u.1)) {
                s.unit = UNITS[unit].0;
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            kit::say(ui, "picture strength", 12.5, SEMIBOLD, t.muted);
            let mut strength = s.strength as f32;
            if kit::slider(ui, &mut strength, 0.0..=100.0, None).changed() {
                s.strength = strength.round() as u32;
            }
            kit::say(ui, &format!("{}%", s.strength), 12.5, REGULAR, t.muted);
        });
        note(ui, "Lower fades the pictures into the theme's background (darker in a dark theme, paler in a light one); higher shows more of them.", t);
        if s.unit == backdrop::Unit::Seconds && s.every < backdrop::SHORTEST.as_secs_f64() {
            note(ui, "Five seconds is the shortest: each change downloads a whole picture.", t);
        }
    });
    if s != before {
        backdrop::set(s);
    }
}
