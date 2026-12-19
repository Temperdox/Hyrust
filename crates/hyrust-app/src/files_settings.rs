//! Hyrust's own settings page, for what is only the file library's: files
//! deleted for good being let back in, tags on downloads, tag siblings and
//! parents, stream mode for files, and the pictures behind the pages. What
//! acts on every view is Control's (`settings.rs`). The owner asked for
//! both (2026-12-17).

use std::sync::mpsc;

use eframe::egui::{Align, Context, Id, Layout, Rect, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{ServiceInfo, SourceTagSite, TagRules, TagRulesBody};
use hyrust_client::Client;

use crate::keys::{note, tags_of, words_of, wrapped};
use crate::kit::text::{BOLD, REGULAR};
use crate::kit::tokens::Tokens;
use crate::kit::{self, Button, Field};
use crate::search::commas;
use crate::settings::{boxed, card_head};
use crate::suggest::{Sep, Suggest};

/// A row of sibling or parent rules: the tags at the left and those at
/// the right, each side as typed. It stands for a rule from each tag on
/// the left to each on the right.
type Row = (String, String);

/// Rules as rows: the ones with the same right-hand tag share a row.
fn to_rows(pairs: &[[String; 2]]) -> Vec<Row> {
    let mut rows: Vec<(Vec<String>, String)> = Vec::new();
    for [left, right] in pairs {
        match rows.iter_mut().find(|r| r.1 == *right) {
            Some(row) => row.0.push(left.clone()),
            None => rows.push((vec![left.clone()], right.clone())),
        }
    }
    rows.into_iter().map(|(left, right)| (words_of(&left), words_of(&[right]))).collect()
}

fn to_pairs(rows: &[Row]) -> Vec<[String; 2]> {
    rows.iter().flat_map(|(left, right)| tags_of(left).into_iter().flat_map(move |l| tags_of(right).into_iter().map(move |r| [l.clone(), r]))).collect()
}

enum Msg {
    LetIn(Result<bool, String>),
    Source(Result<bool, String>),
    Missing(Result<Vec<SourceTagSite>, String>),
    Applied(Result<u32, String>),
    Services(Vec<ServiceInfo>),
    Rules(Result<TagRules, String>),
}

pub struct FilesSettings {
    client: Client,
    /// The tags offered under the sibling and parent fields.
    suggest: Suggest,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    /// Whether files deleted for good are let back in, once known.
    let_in: Option<bool>,
    /// What it was before a press the server has not answered yet.
    let_in_was: Option<bool>,
    let_in_busy: bool,
    let_in_error: Option<String>,
    source: Option<bool>,
    missing: Option<Vec<SourceTagSite>>,
    picked: Vec<String>,
    tagged: Option<u32>,
    source_busy: Option<&'static str>,
    source_error: Option<String>,
    services: Vec<ServiceInfo>,
    service: usize,
    rules: Option<TagRules>,
    siblings: Vec<Row>,
    parents: Vec<Row>,
    rules_dirty: bool,
    rules_error: Option<String>,
    rules_saving: bool,
    stream: crate::screen::StreamCard,
    /// The background pictures' interval, as typed.
    every: String,
}

impl FilesSettings {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let page = Self {
            suggest: Suggest::tags(client.clone(), false),
            client,
            tx,
            rx,
            let_in: None,
            let_in_was: None,
            let_in_busy: false,
            let_in_error: None,
            source: None,
            missing: None,
            picked: Vec::new(),
            tagged: None,
            source_busy: None,
            source_error: None,
            services: Vec::new(),
            service: 0,
            rules: None,
            siblings: Vec::new(),
            parents: Vec::new(),
            rules_dirty: false,
            rules_error: None,
            rules_saving: false,
            stream: crate::screen::StreamCard::new(crate::stream::Scope::Files),
            every: crate::backdrop::get().every.to_string(),
        };
        page.nudge(ctx);
        page.run(ctx, |c| Msg::Source(c.source_tags().map(|s| s.enabled).map_err(|e| e.to_string())));
        page.run(ctx, |c| {
            let services: Vec<ServiceInfo> = c.services().unwrap_or_default().into_iter().filter(|s| s.kind == "LocalTags" || s.kind == "TagRepository").collect();
            Msg::Services(services)
        });
        page
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&client));
            ctx.request_repaint();
        });
    }

    /// Whether deleted files are let in was switched, perhaps elsewhere.
    pub fn nudge(&self, ctx: &Context) {
        self.run(ctx, |c| Msg::LetIn(c.stats().map(|s| s.deleted_let_in).map_err(|e| e.to_string())));
    }

    fn load_rules(&self, ctx: &Context) {
        if let Some(name) = self.services.get(self.service).map(|s| s.name.clone()) {
            self.run(ctx, move |c| Msg::Rules(c.tag_rules(Some(&name)).map_err(|e| e.to_string())));
        }
    }

    pub fn status(&self) -> String {
        if self.rules_dirty { "settings \u{b7} unsaved tag rules" } else { "settings" }.to_string()
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::LetIn(on) => {
                    self.let_in_busy = false;
                    match on {
                        Ok(on) => (self.let_in, self.let_in_was, self.let_in_error) = (Some(on), None, None),
                        Err(e) => {
                            // a refused switch did not move
                            self.let_in = self.let_in_was.take().or(self.let_in);
                            self.let_in_error = Some(e);
                        }
                    }
                }
                Msg::Source(on) => {
                    self.source_busy = None;
                    match on {
                        Ok(on) => self.source = Some(on),
                        Err(e) => self.source_error = Some(e),
                    }
                }
                Msg::Missing(found) => {
                    self.source_busy = None;
                    match found {
                        Ok(sites) => (self.missing, self.source_error) = (Some(sites), None),
                        Err(e) => self.source_error = Some(e),
                    }
                }
                Msg::Applied(done) => match done {
                    Ok(files) => {
                        (self.tagged, self.source_error) = (Some(files), None);
                        self.picked.clear();
                        self.source_busy = Some("looking\u{2026}");
                        self.run(ctx, |c| Msg::Missing(c.source_tags_missing().map(|m| m.sites).map_err(|e| e.to_string())));
                    }
                    Err(e) => (self.source_busy, self.source_error) = (None, Some(e)),
                },
                Msg::Services(services) => {
                    self.services = services;
                    self.load_rules(ctx);
                }
                Msg::Rules(rules) => {
                    self.rules_saving = false;
                    match rules {
                        Ok(r) => {
                            (self.siblings, self.parents) = (to_rows(&r.siblings), to_rows(&r.parents));
                            (self.rules, self.rules_dirty, self.rules_error) = (Some(r), false, None);
                        }
                        Err(e) => self.rules_error = Some(e),
                    }
                }
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        self.poll(&ui.ctx().clone());
        let t = kit::tokens(ui.ctx());
        // laid out as Control's settings: a side of 420, or one column
        let inner = Rect::from_min_max(space.min + vec2(24.0, 6.0), space.max - vec2(24.0, 8.0));
        let wide = inner.width() >= 1100.0;
        let main = if wide {
            let side = Rect::from_min_max(inner.min, pos2(inner.left() + 420.0, inner.bottom()));
            ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
                kit::scroll::page(ui, "files-settings-side", |ui| {
                    ui.add_space(12.0);
                    ui.spacing_mut().item_spacing.y = 16.0;
                    self.side(ui, &t);
                    ui.add_space(24.0);
                });
            });
            Rect::from_min_max(pos2(side.right() + 16.0, inner.top()), inner.max)
        } else {
            inner
        };
        ui.scope_builder(UiBuilder::new().max_rect(main), |ui| {
            kit::scroll::page(ui, "files-settings-main", |ui| {
                ui.add_space(12.0);
                ui.spacing_mut().item_spacing.y = 16.0;
                if !wide {
                    self.side(ui, &t);
                }
                self.tag_rules(ui, &t);
                self.stream.ui(ui, &t, &mut self.suggest);
                crate::screen::backdrop_card(ui, &t, &mut self.every);
                ui.add_space(24.0);
            });
        });
    }

    fn side(&mut self, ui: &mut Ui, t: &Tokens) {
        self.deleted_files(ui, t);
        self.source_tags(ui, t);
    }

    /// Whether what was deleted permanently may be imported again.
    fn deleted_files(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let mut switch = None;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            card_head(ui, "deleted files", None, t);
            ui.add_enabled_ui(self.let_in.is_some() && !self.let_in_busy, |ui| {
                let mut on = self.let_in.unwrap_or(false);
                if kit::checkbox(ui, &mut on, "re-import files I deleted permanently").changed() {
                    switch = Some(on);
                }
            });
            note(ui, "While this is on, imports, links and the browser extension bring back files you deleted permanently. Off, they are left out. Subscriptions always leave them out.", t);
            if let Some(e) = &self.let_in_error {
                wrapped(ui, e, 12.0, t.danger);
            }
        });
        if let Some(on) = switch {
            // shown as pressed at once; the answer puts it right if refused
            self.let_in_was = self.let_in.replace(on);
            self.let_in_busy = true;
            self.let_in_error = None;
            self.run(&ctx, move |c| Msg::LetIn(c.let_deleted_in(on).map(|s| s.enabled).map_err(|e| e.to_string())));
        }
    }

    /// `TagRulesCard`: the siblings and parents of one tag service, edited
    /// as rows and saved whole.
    fn tag_rules(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        if self.services.is_empty() {
            return;
        }
        let (mut save, mut discard, mut switch) = (false, false, false);
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                kit::say(ui, "tag siblings and parents", 14.0, BOLD, t.text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let names: Vec<&str> = self.services.iter().map(|s| s.name.as_str()).collect();
                    switch = kit::select(ui, "settings-rules-service", &mut self.service, &names, 220.0);
                });
            });
            note(ui, "A sibling shows and searches as another tag: files tagged the left one appear under the right one. A parent is added whenever its child is present. Stored tags are never rewritten; the rules apply when tags are shown or searched.", t);
            if self.rules.is_none() {
                if self.rules_error.is_none() {
                    kit::say(ui, "loading\u{2026}", 12.5, REGULAR, t.muted);
                }
            } else {
                for (title, add, left, right, rows, salt) in [
                    ("siblings", "add sibling", "these tags (separate with spaces, use _ inside a tag)", "show as this tag", &mut self.siblings, "sibling"),
                    ("parents", "add parent", "child tags (separate with spaces, use _ inside a tag)", "also get these tags", &mut self.parents, "parent"),
                ] {
                    let mut remove = None;
                    boxed(ui, t, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            kit::say(ui, title, 13.0, BOLD, t.text);
                            kit::say(ui, &to_pairs(rows).len().to_string(), 12.0, REGULAR, t.muted);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(Button::new(add).small()).clicked() {
                                    rows.push((String::new(), String::new()));
                                    self.rules_dirty = true;
                                }
                            });
                        });
                        if rows.is_empty() {
                            kit::say(ui, "none", 12.0, REGULAR, t.muted);
                        }
                        // `.pair-row`: the two sides, an arrow between, and the button
                        let w = ((ui.available_width() - 90.0 - 30.0 - 16.0) / 2.0).max(80.0);
                        for (i, row) in rows.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let r = Field::new(&mut row.0).hint(left).width(w).id(Id::unique((salt, "left", i))).show(ui);
                                self.rules_dirty |= self.suggest.under(ui.ctx(), &r, &mut row.0, Sep::Space, false) | r.changed();
                                kit::say(ui, "\u{2192}", 13.0, REGULAR, t.muted);
                                let r = Field::new(&mut row.1).hint(right).width(w).id(Id::unique((salt, "right", i))).show(ui);
                                self.rules_dirty |= self.suggest.under(ui.ctx(), &r, &mut row.1, Sep::Space, false) | r.changed();
                                if ui.add(Button::new("remove").small().danger()).clicked() {
                                    remove = Some(i);
                                }
                            });
                        }
                    });
                    if let Some(i) = remove {
                        rows.remove(i);
                        self.rules_dirty = true;
                    }
                }
            }
            if let Some(e) = &self.rules_error {
                wrapped(ui, e, 12.5, t.danger);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                save = ui.add(Button::new("save rules").primary().enabled(self.rules_dirty && !self.rules_saving)).clicked();
                discard = self.rules_dirty && ui.add(Button::new("discard changes")).clicked();
            });
        });
        if switch {
            (self.rules, self.rules_dirty, self.rules_error) = (None, false, None);
            self.load_rules(&ctx);
        }
        if discard && let Some(r) = &self.rules {
            (self.siblings, self.parents) = (to_rows(&r.siblings), to_rows(&r.parents));
            (self.rules_dirty, self.rules_error) = (false, None);
        }
        if save {
            // a tag shows as one other tag, never several
            if let Some(many) = self.siblings.iter().map(|r| tags_of(&r.1)).find(|right| right.len() > 1) {
                self.rules_error = Some(format!("a sibling shows as one tag, and \u{201c}{}\u{201d} is {} tags. Put one tag on the right, or use a parent rule to add several.", words_of(&many), many.len()));
                return;
            }
            let Some(name) = self.services.get(self.service).map(|s| s.name.clone()) else { return };
            let body = TagRulesBody { siblings: to_pairs(&self.siblings), parents: to_pairs(&self.parents), sources: self.rules.as_ref().map(|r| r.sources.clone()).unwrap_or_default() };
            self.rules_saving = true;
            self.run(&ctx, move |c| Msg::Rules(c.set_tag_rules(Some(&name), &body).map_err(|e| e.to_string())));
        }
    }

    /// `SourceTagsCard`: whether downloads are tagged with their site, and
    /// the same for the files already here: found a site first, tagged
    /// for the sites ticked.
    fn source_tags(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let (mut toggle, mut find, mut apply) = (None, false, false);
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            card_head(ui, "source tags", None, t);
            ui.add_enabled_ui(self.source.is_some() && self.source_busy.is_none(), |ui| {
                let mut on = self.source.unwrap_or(true);
                if kit::checkbox(ui, &mut on, "tag each download with its site").changed() {
                    toggle = Some(on);
                }
            });
            note(ui, "A file read from e621 gets source:e621. Files already here can get the tag too. A file that has any source: tag is left alone, and each of the others counts once: for the booru when it has a booru's address (the other sites are the sources the booru names), otherwise for the site most of its addresses are on.", t);
            let sites = self.missing.clone().unwrap_or_default();
            let count: u64 = sites.iter().filter(|s| self.picked.contains(&s.site)).map(|s| u64::from(s.files)).sum();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                find = ui.add(Button::new(if self.source_busy == Some("looking\u{2026}") { "looking\u{2026}" } else { "find files without their tag" }).small().enabled(self.source_busy.is_none())).clicked();
                if count > 0 {
                    let label = if self.source_busy == Some("tagging\u{2026}") { "tagging\u{2026}".to_string() } else { format!("tag {} files", commas(count)) };
                    apply = ui.add(Button::new(&label).small().primary().enabled(self.source_busy.is_none())).clicked();
                }
            });
            if self.missing.is_some() && sites.is_empty() {
                note(ui, "Every file from a known site has its tag.", t);
            }
            for s in &sites {
                let mut on = self.picked.contains(&s.site);
                if kit::checkbox(ui, &mut on, &format!("source:{} \u{b7} {} files", s.site, commas(u64::from(s.files)))).changed() {
                    if on {
                        self.picked.push(s.site.clone());
                    } else {
                        self.picked.retain(|x| *x != s.site);
                    }
                }
            }
            if let Some(files) = self.tagged.filter(|_| self.source_busy.is_none()) {
                note(ui, &format!("Tagged {} files.", commas(u64::from(files))), t);
            }
            if let Some(e) = &self.source_error {
                wrapped(ui, e, 12.0, t.danger);
            }
        });
        if let Some(on) = toggle {
            self.source_busy = Some("saving\u{2026}");
            self.run(&ctx, move |c| Msg::Source(c.set_source_tags(on).map(|s| s.enabled).map_err(|e| e.to_string())));
        }
        if find {
            self.source_busy = Some("looking\u{2026}");
            self.run(&ctx, |c| Msg::Missing(c.source_tags_missing().map(|m| m.sites).map_err(|e| e.to_string())));
        }
        if apply {
            self.source_busy = Some("tagging\u{2026}");
            let sites = self.picked.clone();
            self.run(&ctx, move |c| Msg::Applied(c.apply_source_tags(&sites).map(|a| a.files).map_err(|e| e.to_string())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_rows_and_back() {
        let pairs = vec![["cat".to_string(), "feline".to_string()], ["house cat".to_string(), "feline".to_string()], ["dog".to_string(), "canine".to_string()]];
        let rows = to_rows(&pairs);
        assert_eq!(rows, vec![("cat house_cat".to_string(), "feline".to_string()), ("dog".to_string(), "canine".to_string())]);
        assert_eq!(to_pairs(&rows), pairs);
        // several on each side stand for a rule from each to each
        assert_eq!(to_pairs(&[("a b".to_string(), "x y".to_string())]).len(), 4);
        assert!(to_pairs(&[("a".to_string(), String::new())]).is_empty());
    }
}
