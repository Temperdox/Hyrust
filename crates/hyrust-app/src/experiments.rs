//! The Experiments page (the beaker in the rail): features being tried
//! out before they find a place of their own. They may change or go.
//!
//! The page lists them, each with a switch (on or off for everyone on the
//! server; only those who may change the server's page access may flip
//! it) and a button that opens it as a page of its own, greyed while it
//! is off. Now: presence (who is here, away, busy or gone, and when they
//! were last seen) and direct messages between accounts. They need an
//! account on the server, signed in on the booru view: the page uses that
//! connection whichever view it opens in.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Context, Layout, Rect, Sense, Ui, UiBuilder, vec2};
use hyrust_api_types::{AccessInfo, ConversationInfo, MessageInfo, PresenceChoice, PresenceInfo, PresencePatch, PresenceStatus};
use hyrust_client::booru::Booru;

use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD};
use crate::kit::{self, Button, Field, Tokens, tokens};

/// Experiments that change something elsewhere rather than open a page.
const PAGELESS: [&str; 1] = ["ambient"];

/// Experiments this app knows of but that are not built yet: listed with
/// a padlock, their switch refusing (the red error animation and a toast).
/// Id, name, what it is.
pub const LOCKED: [(&str, &str, &str); 1] = [(
    "fanbox",
    "FANBOX downloads",
    "Subscriptions to the pixiv FANBOX creators you support, downloaded with your browser's login (sent by the companion extension). On hold: FANBOX changed how it hands out posts in December 2026.",
)];
/// How long the toast for a locked switch stays up.
const LOCKED_TOAST: Duration = Duration::from_secs(5);

/// How often what others are doing is asked for again.
const EVERY: Duration = Duration::from_secs(10);
const CHOICES: [(PresenceChoice, &str); 4] = [(PresenceChoice::Auto, "auto"), (PresenceChoice::Away, "away"), (PresenceChoice::Busy, "busy"), (PresenceChoice::Invisible, "invisible")];

enum Msg {
    Access(Result<AccessInfo, String>),
    People(Result<Vec<PresenceInfo>, String>),
    Conversations(Vec<ConversationInfo>),
    Thread(u32, Vec<MessageInfo>),
    Sent(Result<(), String>),
    Set(Result<PresenceInfo, String>),
}

pub struct ExperimentsPage {
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    /// The server asked, and when: asked again on another, or in a while.
    asked: Option<(String, Instant)>,
    /// Which experiments are on, and whether this person may switch them.
    access: Option<Result<AccessInfo, String>>,
    /// The experiment opened as a page of its own, by id.
    feature: Option<String>,
    people: Option<Result<Vec<PresenceInfo>, String>>,
    conversations: Vec<ConversationInfo>,
    /// The thread open, with whom, and its messages.
    open: Option<(u32, String)>,
    thread: Vec<MessageInfo>,
    draft: String,
    note: String,
    /// The note as last set, to tell whether the field was changed.
    note_set: String,
    error: Option<String>,
    /// The lightwave running over an experiment's row since it was
    /// switched on: when it started and where its switch is (from the
    /// row's top left).
    waves: std::collections::HashMap<String, (Instant, Rect, kit::effects::Effect)>,
    /// A locked experiment's switch was pressed: its name, and when.
    refused: Option<(String, Instant)>,
}

impl Default for ExperimentsPage {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { tx, rx, asked: None, access: None, feature: None, people: None, conversations: Vec::new(), open: None, thread: Vec::new(), draft: String::new(), note: String::new(), note_set: String::new(), error: None, waves: std::collections::HashMap::new(), refused: None }
    }
}

/// "3 min ago", "yesterday"-ish: how long since `ms`.
fn ago(ms: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let minutes = now.saturating_sub(ms) / 60_000;
    match minutes {
        0 => "just now".to_string(),
        1..60 => format!("{minutes} min ago"),
        60..1440 => format!("{} h ago", minutes / 60),
        _ => format!("{} days ago", minutes / 1440),
    }
}

/// The colour a status is written in.
fn status_colour(status: PresenceStatus, t: &Tokens) -> Color32 {
    match status {
        PresenceStatus::Online => kit::tokens::STATE_GOOD,
        PresenceStatus::Away => kit::State::Paused.color(t),
        PresenceStatus::Busy => t.danger,
        PresenceStatus::Offline => t.muted,
    }
}

impl ExperimentsPage {
    /// The page's title, for its tab: the experiment open, or the list.
    pub fn title(&self) -> String {
        match self.feature.as_deref() {
            Some(id) => self.feature_name(id).to_lowercase(),
            None => "experiments".to_string(),
        }
    }

    fn feature_name(&self, id: &str) -> String {
        match &self.access {
            Some(Ok(a)) => a.rules.features.iter().find(|f| f.id == id).map_or(id.to_string(), |f| f.name.clone()),
            _ => id.to_string(),
        }
    }

    fn ask(&mut self, booru: &Booru, ctx: &Context) {
        self.asked = Some((booru.server().to_string(), Instant::now()));
        let (b, tx, wake, open) = (booru.clone(), self.tx.clone(), ctx.clone(), self.open.as_ref().map(|o| o.0));
        let (people, messages) = (self.feature.as_deref() == Some("presence"), self.feature.as_deref() == Some("messages"));
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Access(b.access().map_err(|e| e.to_string())));
            if people || messages {
                // the people are written to from the messages page too
                let _ = tx.send(Msg::People(b.presence().map_err(|e| e.to_string())));
            }
            if messages {
                let _ = tx.send(Msg::Conversations(b.conversations().unwrap_or_default()));
                if let Some(user) = open {
                    let _ = tx.send(Msg::Thread(user, b.thread(user).unwrap_or_default()));
                }
            }
            wake.request_repaint();
        });
    }

    fn take(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Access(a) => {
                    // an experiment switched off closes its page
                    if let Ok(info) = &a
                        && let Some(id) = &self.feature
                        && !info.rules.features.iter().any(|f| &f.id == id && f.on)
                    {
                        self.feature = None;
                    }
                    self.access = Some(a);
                }
                Msg::People(people) => {
                    // one's own note fills the field the first time it is known
                    if let Ok(list) = &people
                        && let Some(me) = list.iter().find(|p| p.choice.is_some())
                        && self.note == self.note_set
                    {
                        (self.note, self.note_set) = (me.note.clone(), me.note.clone());
                    }
                    self.people = Some(people);
                }
                Msg::Conversations(c) => self.conversations = c,
                Msg::Thread(user, messages) if self.open.as_ref().is_some_and(|o| o.0 == user) => self.thread = messages,
                Msg::Thread(..) => {}
                Msg::Sent(Err(e)) | Msg::Set(Err(e)) => self.error = Some(e),
                Msg::Set(Ok(me)) => {
                    self.note_set = me.note.clone();
                    if let Some(Ok(list)) = &mut self.people
                        && let Some(p) = list.iter_mut().find(|p| p.user_id == me.user_id)
                    {
                        *p = me;
                    }
                }
                Msg::Sent(Ok(())) => {}
            }
        }
    }

    /// The page in `space`. `booru`: the booru view's connection, if it has one.
    pub fn ui(&mut self, ui: &mut Ui, space: Rect, booru: Option<&Booru>) {
        let ctx = ui.ctx().clone();
        let t = tokens(&ctx);
        self.take();
        if let Some(b) = booru
            && self.asked.as_ref().is_none_or(|(server, at)| *server != b.server() || at.elapsed() >= EVERY)
        {
            self.ask(b, &ctx);
        }
        ctx.request_repaint_after(EVERY);
        let inner = Rect::from_min_max(space.min + vec2(24.0, 6.0), space.max - vec2(24.0, 8.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            kit::scroll::page(ui, "experiments-page", |ui| {
                ui.set_max_width(ui.available_width() - 14.0);
                ui.add_space(12.0);
                ui.spacing_mut().item_spacing.y = 16.0;
                let Some(booru) = booru else {
                    self.head(ui, &t);
                    kit::card(ui, 18.0, |ui| {
                        ui.set_width(ui.available_width());
                        note(ui, &t, "The experiments live on a server. Connect the Booru view with an account, then come back here.");
                    });
                    return;
                };
                match self.feature.clone() {
                    None => {
                        self.head(ui, &t);
                        self.list(ui, &t, booru);
                    }
                    Some(id) => {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            if ui.add(Button::new("experiments").small().icon(&kit::icon::BACK)).clicked() {
                                (self.feature, self.open) = (None, None);
                            }
                            kit::say(ui, &self.feature_name(&id), 18.0, BOLD, t.text);
                        });
                        if let Some(e) = &self.error {
                            kit::say(ui, e, 12.5, REGULAR, t.danger);
                        }
                        match id.as_str() {
                            "presence" => self.presence(ui, &t, booru),
                            "messages" => {
                                let wide = ui.available_width() >= 900.0;
                                if wide {
                                    let w = (ui.available_width() - 16.0) / 2.0;
                                    ui.horizontal_top(|ui| {
                                        ui.spacing_mut().item_spacing.x = 16.0;
                                        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| self.messages(ui, &t, booru));
                                        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| self.presence(ui, &t, booru));
                                    });
                                } else {
                                    self.messages(ui, &t, booru);
                                }
                            }
                            _ => note(ui, &t, "This app does not know this experiment yet."),
                        }
                    }
                }
                ui.add_space(48.0);
            });
        });
        self.refused_toast(&ctx, space);
    }

    /// The toast for a locked switch, at the foot of the page on the
    /// right, as the app's other toasts sit; pressed, it goes.
    fn refused_toast(&mut self, ctx: &Context, space: Rect) {
        let Some((name, at)) = self.refused.clone() else { return };
        if at.elapsed() >= LOCKED_TOAST {
            self.refused = None;
            return;
        }
        let w = 320.0f32.min(space.width() - 32.0);
        let out = egui::Area::new(egui::Id::unique("experiment-locked-toast"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(space.right() - w - 16.0, space.bottom() - 96.0))
            .show(ctx, |ui| {
                ui.set_width(w);
                kit::toast(ui, &format!("{name} is not built yet"), "This experiment is locked: it can't be switched on until it is finished.", false, None)
            });
        if out.inner.interact(Sense::click()).clicked() {
            self.refused = None;
        }
        ctx.request_repaint_after(LOCKED_TOAST.saturating_sub(at.elapsed()));
    }

    fn head(&self, ui: &mut Ui, t: &Tokens) {
        kit::card(ui, 18.0, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            kit::say(ui, "Experiments", 18.0, BOLD, t.text);
            note(ui, t, "Features being tried out before they find a place of their own. They may change or go away, and what they keep may not be kept. Each is on or off for everyone on this server.");
        });
    }

    /// The experiments, each with its switch and its page's button.
    fn list(&mut self, ui: &mut Ui, t: &Tokens, booru: &Booru) {
        let ctx = ui.ctx().clone();
        let info = match &self.access {
            None => return note(ui, t, "asking the server\u{2026}"),
            Some(Err(e)) => {
                return kit::card(ui, 18.0, |ui| {
                    ui.set_width(ui.available_width());
                    note(ui, t, &format!("The server did not say which experiments it has ({e}). A server older than this app has none yet: update it."));
                });
            }
            Some(Ok(info)) => info.clone(),
        };
        let mut switched: Option<(usize, bool)> = None;
        kit::card(ui, 18.0, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            for (at, f) in info.rules.features.iter().enumerate() {
                if at > 0 {
                    ui.add_space(6.0);
                    let y = ui.cursor().top();
                    ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0, t.line));
                    ui.add_space(8.0);
                }
                let row = ui.horizontal(|ui| {
                    let row_min = ui.max_rect().min;
                    ui.set_min_height(44.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 190.0).max(160.0));
                        ui.spacing_mut().item_spacing.y = 3.0;
                        kit::say(ui, &f.name, 14.0, BOLD, t.text);
                        note(ui, t, &f.about);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        // an experiment with no page of its own (the ambient
                        // colour: switched on in the booru's settings) has no button
                        if !PAGELESS.contains(&f.id.as_str()) {
                            let open = ui.add(Button::new("open").primary().small().enabled(f.on));
                            if !f.on {
                                kit::tooltip(ui, &open, "turned off on this server");
                            }
                            if open.clicked() {
                                (self.feature, self.error) = (Some(f.id.clone()), None);
                                self.asked = None;
                            }
                        }
                        let mut on = f.on;
                        if info.may_edit {
                            let r = kit::booru::switch(ui, &mut on);
                            kit::tooltip(ui, &r, if on { "on for everyone: press to turn it off" } else { "off for everyone: press to turn it on" });
                            if r.changed() {
                                switched = Some((at, on));
                                // switched on: its own animation from the switch across its row
                                if on {
                                    self.waves.insert(f.id.clone(), (Instant::now(), r.rect.translate(-row_min.to_vec2()), kit::effects::Effect::of(&f.id)));
                                } else {
                                    self.waves.remove(&f.id);
                                }
                            }
                        } else {
                            kit::say(ui, if on { "on" } else { "off" }, 12.5, SEMIBOLD, if on { kit::tokens::STATE_GOOD } else { t.muted });
                        }
                    });
                    row_min
                });
                self.play(ui, &f.id, row.response.rect, row.inner);
            }
            // the ones not built yet, after the server's: a padlock, and a
            // switch that refuses
            for (id, name, about) in LOCKED {
                if info.rules.features.iter().any(|f| f.id == id) {
                    continue;
                }
                ui.add_space(6.0);
                let y = ui.cursor().top();
                ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0, t.line));
                ui.add_space(8.0);
                let row = ui.horizontal(|ui| {
                    let row_min = ui.max_rect().min;
                    ui.set_min_height(44.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 190.0).max(160.0));
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            kit::say(ui, name, 14.0, BOLD, t.muted);
                            let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                            kit::icon::paint(ui.painter(), &kit::icon::LOCK, r.center(), t.muted);
                        });
                        note(ui, t, about);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut on = false;
                        let r = kit::booru::switch(ui, &mut on);
                        kit::tooltip(ui, &r, "locked: not built yet");
                        if r.clicked() {
                            self.waves.insert(id.to_string(), (Instant::now(), r.rect.translate(-row_min.to_vec2()), kit::effects::Effect::Denied));
                            self.refused = Some((name.to_string(), Instant::now()));
                        }
                    });
                    row_min
                });
                self.play(ui, id, row.response.rect, row.inner);
            }
        });
        if let Some((at, on)) = switched {
            let mut rules = info.rules.clone();
            rules.features[at].on = on;
            if let Some(Ok(a)) = &mut self.access {
                a.rules.features[at].on = on;
            }
            let (b, tx, wake) = (booru.clone(), self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Msg::Access(b.set_access(&rules).map_err(|e| e.to_string())));
                wake.request_repaint();
            });
        }
    }

    /// An experiment's row animation, while it plays: over the row (`rect`,
    /// its top left at `min`) as a card of its own across the list's width.
    fn play(&mut self, ui: &mut Ui, id: &str, rect: Rect, min: egui::Pos2) {
        let Some((since, key, effect)) = self.waves.get(id).copied() else { return };
        let elapsed = since.elapsed().as_secs_f32();
        if elapsed >= effect.run() {
            self.waves.remove(id);
            return;
        }
        let area = Rect::from_x_y_ranges(ui.max_rect().x_range(), (rect.top() - 8.0)..=(rect.bottom() + 8.0)).expand2(vec2(8.0, 0.0));
        effect.paint(ui.painter(), area, 14.0, key.translate(min.to_vec2()), elapsed, ui.visuals().dark_mode);
        ui.ctx().request_repaint();
    }

    fn presence(&mut self, ui: &mut Ui, t: &Tokens, booru: &Booru) {
        let ctx = ui.ctx().clone();
        kit::card(ui, 18.0, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "Who is here", 14.0, BOLD, t.text);
            let list = match &self.people {
                None => return note(ui, t, "asking\u{2026}"),
                Some(Err(e)) => return note(ui, t, &format!("The server did not say: {e}. Presence needs an account that has been let in, on a server new enough to keep it.")),
                Some(Ok(list)) => list.clone(),
            };
            // one's own choice and note
            if let Some(me) = list.iter().find(|p| p.choice.is_some()) {
                let mut at = CHOICES.iter().position(|(c, _)| Some(*c) == me.choice).unwrap_or(0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    kit::say(ui, "you", 12.5, SEMIBOLD, t.muted);
                    if kit::segmented(ui, "presence-choice", &mut at, &CHOICES.map(|(_, l)| l)) {
                        self.set(booru, PresencePatch { choice: Some(CHOICES[at].0), note: None }, &ctx);
                    }
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    Field::new(&mut self.note).hint("a few words: back at six").width((ui.available_width() - 70.0).max(120.0)).show(ui);
                    if ui.add(Button::new("set").small()).clicked() && self.note != self.note_set {
                        self.set(booru, PresencePatch { choice: None, note: Some(self.note.clone()) }, &ctx);
                    }
                });
                if me.choice == Some(PresenceChoice::Invisible) {
                    note(ui, t, "Invisible: others see you offline, with no \"last seen\".");
                }
            }
            for p in &list {
                let row = ui.horizontal(|ui| {
                    ui.set_min_height(34.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        let you = if p.choice.is_some() { " (you)" } else { "" };
                        kit::say(ui, &format!("{}{you}", p.name), 13.0, SEMIBOLD, t.text);
                        let status = match p.status {
                            PresenceStatus::Online => "online".to_string(),
                            PresenceStatus::Away => "away".to_string(),
                            PresenceStatus::Busy => "busy".to_string(),
                            PresenceStatus::Offline => match p.last_seen_ms {
                                Some(ms) => format!("offline, last seen {}", ago(ms)),
                                None => "offline".to_string(),
                            },
                        };
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            kit::say(ui, &status, 11.5, SEMIBOLD, status_colour(p.status, t));
                            if !p.note.is_empty() {
                                kit::say(ui, &format!(" \u{b7} {}", p.note), 11.5, REGULAR, t.muted);
                            }
                        });
                    });
                });
                if p.choice.is_none() {
                    let r = ui.interact(row.response.rect, ui.scope_id().with(("person", p.user_id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    kit::tooltip(ui, &r, "write to them");
                    if r.clicked() {
                        self.open_thread(booru, p.user_id, &p.name, &ctx);
                    }
                }
            }
        });
    }

    fn set(&mut self, booru: &Booru, patch: PresencePatch, ctx: &Context) {
        let (b, tx, wake) = (booru.clone(), self.tx.clone(), ctx.clone());
        self.error = None;
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Set(b.set_presence(&patch).map_err(|e| e.to_string())));
            wake.request_repaint();
        });
    }

    fn open_thread(&mut self, booru: &Booru, user: u32, name: &str, ctx: &Context) {
        (self.open, self.thread, self.error) = (Some((user, name.to_string())), Vec::new(), None);
        let (b, tx, wake) = (booru.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Thread(user, b.thread(user).unwrap_or_default()));
            let _ = tx.send(Msg::Conversations(b.conversations().unwrap_or_default()));
            wake.request_repaint();
        });
    }

    fn messages(&mut self, ui: &mut Ui, t: &Tokens, booru: &Booru) {
        let ctx = ui.ctx().clone();
        kit::card(ui, 18.0, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;
            let Some((with, name)) = self.open.clone() else {
                kit::say(ui, "Messages", 14.0, BOLD, t.text);
                if self.conversations.is_empty() {
                    note(ui, t, "No conversations yet. Press someone under \"Who is here\" to write to them.");
                }
                for c in self.conversations.clone() {
                    let row = ui.horizontal(|ui| {
                        ui.set_min_height(34.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            kit::say(ui, &c.name, 13.0, if c.unread > 0 { BOLD } else { SEMIBOLD }, t.text);
                            let last = c.last.as_ref().map(|m| format!("{} \u{b7} {}", m.body.lines().next().unwrap_or_default(), ago(m.sent_ms))).unwrap_or_default();
                            kit::say(ui, &last, 11.5, REGULAR, t.muted);
                        });
                        if c.unread > 0 {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| kit::stat_pill(ui, "", &c.unread.to_string()));
                        }
                    });
                    let r = ui.interact(row.response.rect, ui.scope_id().with(("conversation", c.with)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if r.clicked() {
                        self.open_thread(booru, c.with, &c.name, &ctx);
                    }
                }
                return;
            };
            ui.horizontal(|ui| {
                if ui.add(Button::new("back").small()).clicked() {
                    self.open = None;
                }
                kit::say(ui, &name, 14.0, BOLD, t.text);
            });
            if self.thread.is_empty() {
                note(ui, t, "Nothing written yet.");
            }
            let width = ui.available_width();
            for m in &self.thread {
                let mine = m.from != with;
                let g = text::wrapped(ui.ctx(), &m.body, 13.0, REGULAR, if mine { Color32::WHITE } else { t.text }, 1.4, width * 0.7);
                let size = g.size() + vec2(20.0, 14.0);
                ui.with_layout(Layout::top_down(if mine { Align::Max } else { Align::Min }), |ui| {
                    let (rect, r) = ui.allocate_exact_size(size, Sense::hover());
                    if mine {
                        kit::paint::gradient(ui.painter(), rect, 12.0, 135.0, t.grad.0, t.grad.1);
                    } else {
                        ui.painter().rect_filled(rect, 12.0, t.card_soft);
                    }
                    ui.painter().galley(rect.min + vec2(10.0, 7.0), g, t.text);
                    let when = format!("{}{}", ago(m.sent_ms), if mine && m.read_ms.is_some() { " \u{b7} read" } else { "" });
                    kit::tooltip(ui, &r, &when);
                });
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let field = Field::new(&mut self.draft).hint("write a message").width((ui.available_width() - 80.0).max(120.0)).show(ui);
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.add(Button::new("send").primary().small()).clicked() || enter) && !self.draft.trim().is_empty() {
                    let (b, tx, wake, body) = (booru.clone(), self.tx.clone(), ctx.clone(), std::mem::take(&mut self.draft));
                    self.error = None;
                    std::thread::spawn(move || {
                        let sent = b.send_message(with, &body).map(drop).map_err(|e| e.to_string());
                        let _ = tx.send(Msg::Sent(sent));
                        let _ = tx.send(Msg::Thread(with, b.thread(with).unwrap_or_default()));
                        let _ = tx.send(Msg::Conversations(b.conversations().unwrap_or_default()));
                        wake.request_repaint();
                    });
                    field.request_focus();
                }
            });
        });
    }
}

fn note(ui: &mut Ui, t: &Tokens, words: &str) {
    let g = text::wrapped(ui.ctx(), words, 12.5, REGULAR, t.muted, 1.45, ui.available_width());
    let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(rect.min, g, t.muted);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_long_ago_reads() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        assert_eq!(ago(now), "just now");
        assert_eq!(ago(now - 5 * 60_000), "5 min ago");
        assert_eq!(ago(now - 3 * 3_600_000), "3 h ago");
        assert_eq!(ago(now - 3 * 86_400_000), "3 days ago");
    }
}
