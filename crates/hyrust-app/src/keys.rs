//! The management view's agents & keys page (`KeysPage.tsx`). Access
//! keys double as agent identities: every MCP server, script or
//! Hydrus-compatible client holds one key, and the key's permissions
//! bound what it may do. A new key is shown once, when it is made. Under
//! the keys are the two lists of rules that name them: content rules
//! (files some keys never see) and tagging rules (files some keys may
//! see but not tag).

use std::sync::mpsc;

use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Align, Color32, Context, Id, Layout, Margin, Rect, Sense, Stroke, StrokeKind, TextFormat, Ui, UiBuilder, pos2, vec2};
use hyrust_api_types::{AccessKeyInfo, ClearAiTagsBody, ClearAiTagsResponse, ContentRule, ContentRules, CreateKeyBody, RuleScope, ServiceInfo, SubscriptionInfo, TaggingRule, TaggingRules};
use hyrust_client::Client;
use hyrust_api_types::{Permission, Sees, SeesLevel};

use crate::kit::paint::corner;
use crate::kit::text::{self, BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::Tokens;
use crate::kit::{self, Button, Field};
use crate::suggest::{Sep, Suggest};
use crate::search::commas;
use crate::stats::{Date, date};

/// What a key may see: a key has no role (it is a bot, never staff);
/// this says whose content rules apply to it.
const SEES: [(SeesLevel, &str, &str); 4] = [
    (SeesLevel::Users, "what users see", "the content rules for users apply: a public viewer, a friend's script"),
    (SeesLevel::Guests, "what guests see", "the rules for guests apply too: the least"),
    (SeesLevel::Staff, "what staff see", "the rules for users do not apply"),
    (SeesLevel::Everything, "everything", "only a rule naming the key applies: a tagger, a curator"),
];

/// The permissions as the pages word them.
pub fn permission_labels() -> Vec<(Permission, &'static str, &'static str)> {
    PERMISSIONS.iter().map(|p| (p.id, p.label, p.detail)).collect()
}

/// Tags typed with commas between them.
pub fn typed_tags(text: &str) -> Vec<String> {
    text.split(',').map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect()
}

/// A permission as the page words it, and the MCP tools it opens.
struct Perm {
    id: Permission,
    label: &'static str,
    detail: &'static str,
    mcp: &'static str,
}

const PERMISSIONS: [Perm; 14] = [
    Perm {
        id: Permission::SearchForAndFetchFiles,
        label: "search and view files",
        detail: "Search, read tags and details, look at thumbnails and files.",
        mcp: "search_files, get_file, get_thumbnail, get_file_image, tag_summary, autocomplete_tags, library_stats, list_services",
    },
    Perm { id: Permission::EditFileTags, label: "edit tags", detail: "Add and remove tags on any tag service.", mcp: "add_tags, remove_tags, tagging_rules" },
    Perm {
        id: Permission::ImportAndDeleteFiles,
        label: "import and delete files",
        detail: "Archive, inbox, trash, restore and permanently delete files; queue downloads and gallery searches; read jobs and subscriptions.",
        mcp: "archive_files, inbox_files, trash_files, restore_files, purge_files, discard_files, download_urls, gallery_search, list_downloaders, list_jobs, job_items, list_subscriptions",
    },
    Perm { id: Permission::ImportAndEditUrls, label: "edit urls", detail: "Attach and remove known urls (Hydrus API compatibility).", mcp: "" },
    Perm { id: Permission::EditFileNotes, label: "edit notes", detail: "Add and remove notes.", mcp: "" },
    Perm { id: Permission::EditFileRatings, label: "edit ratings", detail: "Set ratings.", mcp: "" },
    Perm { id: Permission::EditFileRelationships, label: "edit relationships", detail: "Duplicates and alternates.", mcp: "" },
    Perm { id: Permission::EditFileTimes, label: "edit times", detail: "Change import and modified times.", mcp: "" },
    Perm { id: Permission::ManagePages, label: "manage pages", detail: "Hydrus API page control.", mcp: "" },
    Perm {
        id: Permission::ManageCookiesAndHeaders,
        label: "cookies, headers and network",
        detail: "Network routes, FlareSolverr, per-domain login cookies and headers: the settings page and the companion extension.",
        mcp: "",
    },
    Perm { id: Permission::ManageDatabase, label: "manage database", detail: "Maintenance such as rebuilding the index. Powerful; agents rarely need it.", mcp: "" },
    Perm { id: Permission::ManagePopups, label: "manage popups", detail: "Hydrus API compatibility.", mcp: "" },
    Perm { id: Permission::CommitPending, label: "commit pending", detail: "Hydrus API compatibility.", mcp: "" },
    Perm { id: Permission::SeeLocalFilePaths, label: "see file paths", detail: "Reveal where files live on disk.", mcp: "" },
];

/// A named set of permissions; `None` is every one of them.
const PRESETS: [(&str, &str, Option<&[Permission]>); 4] = [
    ("viewer", "read only: can look but not change anything", Some(&[Permission::SearchForAndFetchFiles])),
    ("tagger", "reads files and fixes tags, cannot delete", Some(&[Permission::SearchForAndFetchFiles, Permission::EditFileTags])),
    ("curator", "reads tags and trashes what slipped past, cannot change tags", Some(&[Permission::SearchForAndFetchFiles, Permission::ImportAndDeleteFiles])),
    ("everything", "all permissions, like the web UI itself", None),
];

const SCOPES: [&str; 4] = ["users and guests (everyone but staff)", "everyone except admins and the owner", "guests (browsing the booru signed out)", "specific keys"];

fn preset(at: usize) -> Vec<Permission> {
    PRESETS[at].2.map_or_else(|| PERMISSIONS.iter().map(|p| p.id).collect(), <[Permission]>::to_vec)
}

/// The words of a field as tags (spaces back for underscores), each once.
pub fn tags_of(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let tag = word.replace('_', " ").trim().to_lowercase();
        if !tag.is_empty() && !out.contains(&tag) {
            out.push(tag);
        }
    }
    out
}

/// Tags as they are typed: one word each, underscores for their spaces.
pub fn words_of(tags: &[String]) -> String {
    tags.iter().map(|t| t.split_whitespace().collect::<Vec<_>>().join("_")).collect::<Vec<_>>().join(" ")
}

/// The entries of a comma separated field, each once.
pub fn list_of(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in text.split(',') {
        let part = part.trim().to_string();
        if !part.is_empty() && !out.contains(&part) {
            out.push(part);
        }
    }
    out
}

/// A content rule being edited, with its tags as typed.
struct ContentDraft {
    rule: ContentRule,
    tags: String,
}

/// A tagging rule being edited, with its sites and tags as typed.
struct TaggingDraft {
    rule: TaggingRule,
    sites: String,
    tags: String,
}

/// Tags counted on the files a rule names, waiting for a yes.
struct Clearing {
    body: ClearAiTagsBody,
    files: u32,
    tags: u32,
    /// The tag service every tag is taken from, by name; none for the
    /// tags an AI key applied.
    service: Option<String>,
}

enum Msg {
    Keys(Result<Vec<AccessKeyInfo>, String>),
    Created(Result<(String, String), String>),
    /// A key fetched whole and put on the clipboard: its name, or why not.
    Copied(Result<String, String>),
    Failed(String),
    Content(Result<ContentRules, String>, bool),
    Tagging(Result<TaggingRules, String>, bool),
    Services(Vec<ServiceInfo>),
    Subs(Vec<SubscriptionInfo>),
    Counted(Result<(ClearAiTagsBody, ClearAiTagsResponse, Option<String>, String), String>),
    Cleared(Result<ClearAiTagsResponse, String>),
}

pub struct KeysPage {
    client: Client,
    /// The tags offered under the rules' tag fields.
    suggest: Suggest,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    keys: Option<Vec<AccessKeyInfo>>,
    name: String,
    /// What the new key may see: which of `SEES`, and tags of its own to
    /// hide, as typed.
    sees: usize,
    hide: String,
    /// The key whose hidden tags are being edited, and the text.
    hiding: Option<(String, String)>,
    perms: Vec<Permission>,
    /// The key just made and who it is for: shown until it is put away.
    created: Option<(String, String)>,
    error: Option<String>,
    busy: bool,
    confirm_revoke: Option<String>,
    /// The key whose regenerating is being confirmed.
    confirm_regen: Option<String>,
    /// The key whose permissions are being changed, and them as ticked.
    editing: Option<(String, Vec<Permission>)>,
    /// What the last copy said.
    copied: Option<String>,
    content: Vec<ContentDraft>,
    content_saved: Vec<ContentRule>,
    content_dirty: bool,
    content_error: Option<String>,
    tagging: Vec<TaggingDraft>,
    tagging_saved: Vec<TaggingRule>,
    tagging_dirty: bool,
    tagging_error: Option<String>,
    services: Vec<ServiceInfo>,
    subs: Vec<SubscriptionInfo>,
    /// Which tags "remove tags already on these files" removes: 0 for
    /// those an AI key applied, else a tag service, counted from 1.
    from: usize,
    clearing: Option<Clearing>,
    cleared: Option<String>,
}

impl KeysPage {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let page = Self {
            suggest: Suggest::tags(client.clone(), false),
            client,
            tx,
            rx,
            keys: None,
            name: String::new(),
            sees: 0,
            hide: String::new(),
            hiding: None,
            perms: preset(1),
            created: None,
            error: None,
            busy: false,
            confirm_revoke: None,
            confirm_regen: None,
            editing: None,
            copied: None,
            content: Vec::new(),
            content_saved: Vec::new(),
            content_dirty: false,
            content_error: None,
            tagging: Vec::new(),
            tagging_saved: Vec::new(),
            tagging_dirty: false,
            tagging_error: None,
            services: Vec::new(),
            subs: Vec::new(),
            from: 0,
            clearing: None,
            cleared: None,
        };
        page.run(ctx, |c| Msg::Keys(c.access_keys().map_err(|e| e.to_string())));
        page.run(ctx, |c| Msg::Content(c.content_rules().map_err(|e| e.to_string()), false));
        page.run(ctx, |c| Msg::Tagging(c.tagging_rules().map_err(|e| e.to_string()), false));
        page.run(ctx, |c| Msg::Services(c.services().unwrap_or_default()));
        page.run(ctx, |c| Msg::Subs(c.subscriptions().unwrap_or_default()));
        page
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&client));
            ctx.request_repaint();
        });
    }

    pub fn status(&self) -> String {
        format!("access keys: {}", self.keys.as_ref().map_or(0, Vec::len))
    }


    fn set_content(&mut self, rules: Vec<ContentRule>) {
        self.content = rules.iter().map(|r| ContentDraft { tags: words_of(&r.tags), rule: r.clone() }).collect();
        (self.content_saved, self.content_dirty) = (rules, false);
    }

    fn set_tagging(&mut self, rules: Vec<TaggingRule>) {
        self.tagging = rules.iter().map(|r| TaggingDraft { sites: r.sites.join(", "), tags: words_of(&r.tags), rule: r.clone() }).collect();
        (self.tagging_saved, self.tagging_dirty) = (rules, false);
    }

    fn poll(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Keys(Ok(keys)) => self.keys = Some(keys),
                Msg::Keys(Err(e)) => (self.keys, self.error) = (Some(self.keys.take().unwrap_or_default()), Some(e)),
                Msg::Created(made) => {
                    self.busy = false;
                    match made {
                        Ok(made) => {
                            self.created = Some(made);
                            self.name.clear();
                            self.hide.clear();
                            self.error = None;
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Copied(Ok(name)) => (self.error, self.copied) = (None, Some(format!("the key \u{201c}{name}\u{201d} is on the clipboard"))),
                Msg::Copied(Err(e)) => (self.copied, self.error) = (None, Some(e)),
                Msg::Failed(e) => (self.busy, self.error) = (false, Some(e)),
                // rules read while a draft is open leave the draft alone
                Msg::Content(Ok(r), saved) if saved || !self.content_dirty => {
                    self.set_content(r.rules);
                    self.content_error = None;
                }
                Msg::Content(Err(e), _) => self.content_error = Some(e),
                Msg::Content(..) => {}
                Msg::Tagging(Ok(r), saved) if saved || !self.tagging_dirty => {
                    self.set_tagging(r.rules);
                    self.tagging_error = None;
                }
                Msg::Tagging(Err(e), _) => self.tagging_error = Some(e),
                Msg::Tagging(..) => {}
                Msg::Services(s) => self.services = s,
                Msg::Subs(s) => self.subs = s,
                Msg::Counted(Ok((body, r, service, rule))) => {
                    self.busy = false;
                    self.tagging_error = None;
                    self.cleared = None;
                    if r.tags == 0 {
                        self.cleared = Some(match &service {
                            Some(name) => format!("no tags in \u{201c}{name}\u{201d} on the files \u{201c}{rule}\u{201d} names"),
                            None => format!("no tags recorded as applied by an AI key on the files \u{201c}{rule}\u{201d} names. If your tagger wrote to a tag service of its own, choose that service beside the button."),
                        });
                    } else {
                        self.clearing = Some(Clearing { body, files: r.files, tags: r.tags, service });
                    }
                }
                Msg::Counted(Err(e)) => (self.busy, self.tagging_error) = (false, Some(e)),
                Msg::Cleared(done) => {
                    self.busy = false;
                    self.clearing = None;
                    match done {
                        Ok(r) => self.cleared = Some(format!("removed {} tags from {} files", commas(u64::from(r.tags)), commas(u64::from(r.files)))),
                        Err(e) => self.tagging_error = Some(e),
                    }
                }
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        self.poll();
        let t = kit::tokens(ui.ctx());
        // `.keys-page`: padding 6px 24px 8px; the form at the side, 420 wide
        let inner = Rect::from_min_max(space.min + vec2(24.0, 6.0), space.max - vec2(24.0, 8.0));
        let wide = inner.width() >= 1000.0;
        let main = if wide {
            let side = Rect::from_min_max(inner.min, pos2(inner.left() + 420.0, inner.bottom()));
            ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
                kit::scroll::page(ui, "keys-side", |ui| {
                    ui.add_space(12.0);
                    self.form(ui, &t);
                    ui.add_space(48.0);
                });
            });
            Rect::from_min_max(pos2(side.right() + 16.0, inner.top()), inner.max)
        } else {
            inner
        };
        ui.scope_builder(UiBuilder::new().max_rect(main), |ui| {
            kit::scroll::page(ui, "keys-main", |ui| {
                ui.add_space(12.0);
                ui.spacing_mut().item_spacing.y = 16.0;
                if !wide {
                    self.form(ui, &t);
                }
                self.made(ui, &t);
                self.list(ui, &t);
                self.content_rules(ui, &t);
                self.tagging_rules(ui, &t);
                ui.add_space(48.0);
            });
        });
        self.confirm_clear(ui.ctx());
    }

    // ---------------------------------------------------------- the new key

    fn form(&mut self, ui: &mut Ui, t: &Tokens) {
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            kit::say(ui, "new agent key", 14.0, BOLD, t.text);
            note(
                ui,
                "Give each AI agent, script or Hydrus client its own key. The daemon checks the key's permissions on every request, and the MCP server only offers the tools the key allows, so a tagging agent cannot delete and a curating agent cannot retag.",
                t,
            );
            let width = ui.available_width();
            kit::labelled_field(ui, "name", Field::new(&mut self.name).hint("e.g. tag fixer, trash patrol").width(width));
            // what it may see: a key has no role, it is never staff
            let levels: Vec<String> = SEES.iter().map(|(_, label, detail)| format!("{label}: {detail}")).collect();
            let levels: Vec<&str> = levels.iter().map(String::as_str).collect();
            kit::labelled(ui, "what it may see", |ui| kit::select(ui, "keys-new-sees", &mut self.sees, &levels, width));
            kit::labelled_field(ui, "never show it files tagged (optional, commas between)", Field::new(&mut self.hide).hint("e.g. private, rating:explicit").width(width));
            kit::say(ui, "what it may do", 12.5, SEMIBOLD, t.text_soft);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (i, (name, blurb, _)) in PRESETS.iter().enumerate() {
                    let mut want = preset(i);
                    want.sort();
                    let mut have = self.perms.clone();
                    have.sort();
                    let response = chip(ui, name, if want == have { Chip::Active } else { Chip::Plain }, true, t);
                    kit::tooltip(ui, &response, blurb);
                    if response.clicked() {
                        self.perms = preset(i);
                    }
                }
            });
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for p in &PERMISSIONS {
                    let on = self.perms.contains(&p.id);
                    let frame = egui::Frame::NONE
                        .fill(if on { t.select_soft() } else { t.card_soft })
                        .stroke(Stroke::new(1.0, if on { t.select() } else { t.line }))
                        .corner_radius(corner(10.0))
                        .inner_margin(Margin::symmetric(12, 8));
                    let out = frame.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let mut shown = on;
                            kit::checkbox(ui, &mut shown, "");
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                kit::say(ui, p.label, 12.5, BOLD, t.text);
                                wrapped(ui, p.detail, 12.0, t.text_soft);
                                if !p.mcp.is_empty() {
                                    mono_block(ui, &format!("MCP tools: {}", p.mcp), 11.0, t.muted, false);
                                }
                            });
                        });
                    });
                    // the whole row is the checkbox's label
                    let response = ui.interact(out.response.rect, Id::unique(("keys-perm", p.label)), Sense::click());
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if response.clicked() {
                        match self.perms.iter().position(|x| *x == p.id) {
                            Some(at) => drop(self.perms.remove(at)),
                            None => self.perms.push(p.id),
                        }
                    }
                }
            });
            if ui.add(Button::new("create key").primary().enabled(!self.perms.is_empty() && !self.busy)).clicked() {
                let name = if self.name.trim().is_empty() { "agent".to_string() } else { self.name.trim().to_string() };
                // the server reads permissions by the names serde gives them
                let permissions = self.perms.iter().filter_map(|p| serde_json::to_value(p).ok()?.as_str().map(str::to_string)).collect();
                let sees = Sees { level: SEES[self.sees.min(SEES.len() - 1)].0, hide: typed_tags(&self.hide) };
                let body = CreateKeyBody { name: name.clone(), permissions, role: Some(sees.level.role()), sees: Some(sees) };
                self.busy = true;
                // the list is read again once the key is there to be listed
                let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ui.ctx().clone());
                std::thread::spawn(move || {
                    let made = client.create_key(&body).map(|r| (name, r.access_key)).map_err(|e| e.to_string());
                    let listed = made.is_ok().then(|| client.access_keys().map_err(|e| e.to_string()));
                    let _ = tx.send(Msg::Created(made));
                    if let Some(keys) = listed {
                        let _ = tx.send(Msg::Keys(keys));
                    }
                    ctx.request_repaint();
                });
            }
            if let Some(e) = &self.error {
                wrapped(ui, e, 12.5, t.danger);
            }
        });
    }

    /// `.key-created`: the key just made, shown this once, and how an
    /// agent is given it.
    fn made(&mut self, ui: &mut Ui, t: &Tokens) {
        let Some((name, key)) = self.created.clone() else { return };
        let server = self.client.server().trim_end_matches('/').to_string();
        let mut done = false;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            kit::say(ui, &format!("key for \u{201c}{name}\u{201d}"), 14.0, BOLD, t.text);
            note(ui, "Copy it now. An admin or the owner can copy it again later from its row, and regenerate it if it was given to someone it should not have been.", t);
            egui::Frame::NONE.fill(t.primary_bg).corner_radius(corner(10.0)).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                mono_block(ui, &key, 13.0, t.primary_fg, true);
            });
            if ui.add(Button::new("copy the key").small()).clicked() {
                ui.ctx().copy_text(key.clone());
            }
            kit::say(ui, "MCP setup", 12.5, BOLD, t.text_soft);
            note(ui, "Put the hyrust-mcp binary on the agent's machine and add it to the agent's MCP config. For Claude Desktop that is claude_desktop_config.json; for Claude Code run the command below.", t);
            // as `JSON.stringify(.., null, 2)` writes it, the command first
            let quoted = |s: &str| serde_json::to_string(s).unwrap_or_default();
            let config = format!(
                "{{
  \"mcpServers\": {{
    \"hyrust\": {{
      \"command\": \"hyrust-mcp\",
      \"args\": [
        \"--server\",
        {},
        \"--key\",
        {}
      ]
    }}
  }}
}}",
                quoted(&server),
                quoted(&key)
            );
            let command = format!("claude mcp add hyrust -- hyrust-mcp --server {server} --key {key}");
            for (what, snippet) in [("copy the config", config), ("copy the command", command)] {
                egui::Frame::NONE.fill(t.card_soft).stroke(Stroke::new(1.0, t.line)).corner_radius(corner(10.0)).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    mono_block(ui, &snippet, 11.5, t.text, true);
                });
                if ui.add(Button::new(what).small()).clicked() {
                    ui.ctx().copy_text(snippet);
                }
            }
            note(ui, "Test it with hyrust-mcp --check --server \u{2026} --key \u{2026}, which prints the tools this key gets.", t);
            done = ui.add(Button::new("done, I copied it").small()).clicked();
        });
        if done {
            self.created = None;
        }
    }

    // ------------------------------------------------------------- the keys

    fn list(&mut self, ui: &mut Ui, t: &Tokens) {
        let all = self.keys.clone().unwrap_or_default();
        // keys that act as an account are on the accounts page, in its row;
        // the companion's has a card of its own; the rest are agents'
        let companion = all.iter().find(|k| k.companion).cloned();
        let keys: Vec<AccessKeyInfo> = all.into_iter().filter(|k| k.account.is_none() && !k.companion).collect();
        let mut sees: Option<(String, Sees)> = None;
        let mut revoke: Option<String> = None;
        let mut bot: Option<String> = None;
        let mut copy: Option<(String, String)> = None;
        let mut regen: Option<(String, String)> = None;
        let mut set_perms: Option<(String, Vec<Permission>)> = None;
        let mut make_companion = false;
        // the Hyrust Companion extension's key, made by the server
        if self.keys.is_some() {
            kit::card(ui, 16.0, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                kit::say(ui, "Hyrust Companion", 14.0, BOLD, t.text);
                note(ui, "The browser extension's key, made by the server with just what the extension needs: sending pages, links and images to be imported, putting a site's login cookies here, and reading which files the library has so posts already here are marked. Copy it into the extension's settings; there is nothing to choose.", t);
                match &companion {
                    Some(k) => {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let g = text::mono(ui.ctx(), &format!("{}\u{2026}", k.key_prefix), 12.0, REGULAR, t.text_soft, 0.0, 0.0);
                            let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                            ui.painter().galley(rect.min, g, t.text_soft);
                            kit::say(ui, &format!("made {}", date(k.created_ms, Date::Long)), 12.0, REGULAR, t.muted);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if self.confirm_revoke.as_deref() == Some(&k.key_prefix) {
                                    if ui.add(Button::new("keep").small().link()).clicked() {
                                        self.confirm_revoke = None;
                                    }
                                    if ui.add(Button::new("revoke for good").small().danger()).clicked() {
                                        revoke = Some(k.key_prefix.clone());
                                    }
                                } else if self.confirm_regen.as_deref() == Some(&k.key_prefix) {
                                    if ui.add(Button::new("keep").small().link()).clicked() {
                                        self.confirm_regen = None;
                                    }
                                    if ui.add(Button::new("regenerate: the old key stops working").small().danger()).clicked() {
                                        regen = Some((k.key_prefix.clone(), k.name.clone()));
                                    }
                                } else {
                                    if ui.add(Button::new("revoke").small()).clicked() {
                                        self.confirm_revoke = Some(k.key_prefix.clone());
                                    }
                                    if ui.add(Button::new("regenerate").small()).clicked() {
                                        self.confirm_regen = Some(k.key_prefix.clone());
                                    }
                                    if ui.add(Button::new("copy key").small().primary()).clicked() {
                                        copy = Some((k.key_prefix.clone(), k.name.clone()));
                                    }
                                }
                            });
                        });
                    }
                    None => {
                        note(ui, "There is no companion key now (it was revoked).", t);
                        make_companion = ui.add(Button::new("make the companion key").small().primary()).clicked();
                    }
                }
            });
        }
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            head(ui, "agent keys", keys.len(), t);
            if let Some(said) = &self.copied {
                kit::say(ui, said, 12.5, REGULAR, t.text_soft);
            }
            if self.keys.is_some() && keys.is_empty() {
                kit::say(ui, "no agent keys yet. Keys that act as an account (yours, invite keys) are in that account's row on the accounts page.", 12.5, REGULAR, t.muted);
            }
            for k in &keys {
                egui::Frame::NONE.fill(t.card_soft).stroke(Stroke::new(1.0, t.line)).corner_radius(corner(10.0)).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        kit::say(ui, &k.name, 13.0, BOLD, t.text);
                        if let Some(who) = &k.account {
                            kit::say(ui, &format!("acts as {who}"), 12.0, SEMIBOLD, t.accent);
                        }
                        let g = text::mono(ui.ctx(), &format!("{}\u{2026}", k.key_prefix), 12.0, REGULAR, t.text_soft, 0.0, 0.0);
                        let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                        ui.painter().galley(rect.min, g, t.text_soft);
                        kit::say(ui, &format!("created {}", date(k.created_ms, Date::Long)), 12.0, REGULAR, t.muted);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if self.confirm_revoke.as_deref() == Some(&k.key_prefix) {
                                if ui.add(Button::new("keep").small().link()).clicked() {
                                    self.confirm_revoke = None;
                                }
                                if ui.add(Button::new("revoke for good").small().danger()).clicked() {
                                    revoke = Some(k.key_prefix.clone());
                                }
                            } else if self.confirm_regen.as_deref() == Some(&k.key_prefix) {
                                if ui.add(Button::new("keep").small().link()).clicked() {
                                    self.confirm_regen = None;
                                }
                                let response = ui.add(Button::new("regenerate: the old key stops working").small().danger());
                                if response.clicked() {
                                    regen = Some((k.key_prefix.clone(), k.name.clone()));
                                }
                            } else {
                                // the four things done to a key, right to left
                                if ui.add(Button::new("revoke").small()).clicked() {
                                    self.confirm_revoke = Some(k.key_prefix.clone());
                                }
                                if ui.add(Button::new("regenerate").small()).clicked() {
                                    self.confirm_regen = Some(k.key_prefix.clone());
                                }
                                let editing = self.editing.as_ref().is_some_and(|(p, _)| *p == k.key_prefix);
                                if !editing && ui.add(Button::new("edit permissions").small()).clicked() {
                                    self.editing = Some((k.key_prefix.clone(), k.permissions.clone()));
                                }
                                if ui.add(Button::new("copy key").small()).clicked() {
                                    copy = Some((k.key_prefix.clone(), k.name.clone()));
                                }
                            }
                            // from before keys were bots, and staff still
                            if let Some(role) = k.staff {
                                if ui.add(Button::new("make it a bot").small()).clicked() {
                                    bot = Some(k.key_prefix.clone());
                                }
                                let response = chip(ui, &format!("acts as {}", role.name()), Chip::Warn, false, t);
                                kit::tooltip(ui, &response, "This key is from before keys were bots. It still manages the library as it did then. A bot only does what it is allowed below, and is never staff.");
                            }
                            // a key of its own: what it may see. (One that acts
                            // as an account sees what the account does.)
                            if k.account.is_none() {
                                let names: Vec<String> = SEES.iter().map(|r| format!("sees {}", r.1)).collect();
                                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                                let mut at = SEES.iter().position(|r| r.0 == k.sees.level).unwrap_or(0);
                                if kit::select(ui, &format!("keys-sees-{}", k.key_prefix), &mut at, &names, 190.0) {
                                    sees = Some((k.key_prefix.clone(), Sees { level: SEES[at].0, hide: k.sees.hide.clone() }));
                                }
                            }
                        });
                    });
                    // its own hidden tags
                    if k.account.is_none() {
                        let editing = self.hiding.as_ref().is_some_and(|(p, _)| *p == k.key_prefix);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if editing {
                                let (_, text) = self.hiding.as_mut().expect("checked above");
                                kit::say(ui, "never shown files tagged", 12.0, REGULAR, t.text_soft);
                                Field::new(text).hint("tags, commas between; empty for none").width((ui.available_width() - 130.0).max(120.0)).show(ui);
                                if ui.add(Button::new("save").small().primary()).clicked() {
                                    let (_, text) = self.hiding.take().expect("checked above");
                                    sees = Some((k.key_prefix.clone(), Sees { level: k.sees.level, hide: typed_tags(&text) }));
                                } else if ui.add(Button::new("cancel").small().link()).clicked() {
                                    self.hiding = None;
                                }
                            } else {
                                let said = if k.sees.hide.is_empty() { "no hidden tags of its own".to_string() } else { format!("never shown files tagged: {}", k.sees.hide.join(", ")) };
                                kit::say(ui, &said, 12.0, REGULAR, if k.sees.hide.is_empty() { t.muted } else { t.text_soft });
                                if ui.add(Button::new("change").small().link()).clicked() {
                                    self.hiding = Some((k.key_prefix.clone(), k.sees.hide.join(", ")));
                                }
                            }
                        });
                    }
                    // its permissions being changed: every one, ticked as it is
                    if let Some((_, perms)) = self.editing.as_mut().filter(|(p, _)| *p == k.key_prefix) {
                        let mut close = false;
                        ui.scope(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            kit::say(ui, "what it may do", 12.5, BOLD, t.text_soft);
                            for p in &PERMISSIONS {
                                let mut on = perms.contains(&p.id);
                                if kit::checkbox(ui, &mut on, p.label).changed() {
                                    if on {
                                        perms.push(p.id);
                                    } else {
                                        perms.retain(|x| *x != p.id);
                                    }
                                }
                                ui.horizontal(|ui| {
                                    ui.add_space(26.0);
                                    note(ui, p.detail, t);
                                });
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if ui.add(Button::new("save permissions").small().primary()).clicked() {
                                set_perms = Some((k.key_prefix.clone(), perms.clone()));
                                close = true;
                            }
                            if ui.add(Button::new("cancel").small().link()).clicked() {
                                close = true;
                            }
                        });
                        if close {
                            self.editing = None;
                        }
                        return;
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        if k.permissions.is_empty() {
                            chip(ui, "no permissions", Chip::Muted, false, t);
                        } else if k.permissions.len() >= PERMISSIONS.len() {
                            chip(ui, "everything", Chip::Warn, false, t);
                        } else {
                            for p in PERMISSIONS.iter().filter(|p| k.permissions.contains(&p.id)) {
                                chip(ui, p.label, Chip::Plain, false, t);
                            }
                        }
                    });
                });
            }
        });
        if let Some((prefix, sees)) = sees {
            self.run(ui.ctx(), move |c| match c.set_key_sees(&prefix, &sees) {
                Ok(keys) => Msg::Keys(Ok(keys)),
                Err(e) => Msg::Failed(e.to_string()),
            });
        }
        if let Some((prefix, name)) = copy {
            let ctx = ui.ctx().clone();
            self.run(ui.ctx(), move |c| match c.reveal_key(&prefix) {
                Ok(key) => {
                    ctx.copy_text(key);
                    Msg::Copied(Ok(name))
                }
                Err(e) => Msg::Copied(Err(e.to_string())),
            });
        }
        if make_companion {
            self.busy = true;
            let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                let _ = tx.send(Msg::Created(client.make_companion_key().map(|key| ("Hyrust Companion".to_string(), key)).map_err(|e| e.to_string())));
                let _ = tx.send(Msg::Keys(client.access_keys().map_err(|e| e.to_string())));
                ctx.request_repaint();
            });
        }
        if let Some((prefix, name)) = regen {
            self.confirm_regen = None;
            self.busy = true;
            let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                // shown once, as a new key is, then the list again
                let _ = tx.send(Msg::Created(client.regenerate_key(&prefix).map(|key| (name, key)).map_err(|e| e.to_string())));
                let _ = tx.send(Msg::Keys(client.access_keys().map_err(|e| e.to_string())));
                ctx.request_repaint();
            });
        }
        if let Some((prefix, perms)) = set_perms {
            self.run(ui.ctx(), move |c| match c.set_key_permissions(&prefix, &perms) {
                Ok(keys) => Msg::Keys(Ok(keys)),
                Err(e) => Msg::Failed(e.to_string()),
            });
        }
        if let Some(prefix) = bot {
            self.run(ui.ctx(), move |c| match c.make_key_bot(&prefix) {
                Ok(keys) => Msg::Keys(Ok(keys)),
                Err(e) => Msg::Failed(e.to_string()),
            });
        }
        if let Some(prefix) = revoke {
            self.confirm_revoke = None;
            self.run(ui.ctx(), move |c| match c.revoke_key(&prefix) {
                Ok(_) => Msg::Keys(c.access_keys().map_err(|e| e.to_string())),
                Err(e) => Msg::Failed(e.to_string()),
            });
        }
    }

    // ------------------------------------------------------------ the rules

    /// Content rules: tags whose files some keys never see.
    fn content_rules(&mut self, ui: &mut Ui, t: &Tokens) {
        let keys = self.keys.clone().unwrap_or_default();
        let (mut remove, mut add, mut discard, mut save) = (None, false, false, false);
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            head(ui, "content rules", self.content.len(), t);
            note(
                ui,
                "Hide files with certain tags from some keys. The files simply do not exist for those keys: searches skip them, thumbnails and details answer not found, and the same applies through the Hydrus-compatible API and MCP tools. Tags count as displayed, so siblings and parents are covered. Admins see everything unless a rule names their key.",
                t,
            );
            if self.content.is_empty() {
                kit::say(ui, "no rules; every key sees everything its permissions allow", 12.5, REGULAR, t.muted);
            }
            let mut dirty = false;
            for (i, d) in self.content.iter_mut().enumerate() {
                rule_box(ui, t, |ui| {
                    let (changed, removed) = rule_head(ui, &mut d.rule.name, "rule name, e.g. nothing for the lads", ("content-name", i));
                    dirty |= changed;
                    if removed {
                        remove = Some(i);
                    }
                    let width = ui.available_width();
                    let r = kit::labelled_field(ui, "hide files tagged (tags separated by spaces; a tag's own spaces as underscores)", Field::new(&mut d.tags).hint("e.g. female rating:explicit red_fox").width(width).id(Id::unique(("content-tags", i))));
                    if self.suggest.under(ui.ctx(), &r, &mut d.tags, Sep::Space, false) | r.changed() {
                        d.rule.tags = tags_of(&d.tags);
                        dirty = true;
                    }
                    dirty |= scope_editor(ui, &format!("content-scope-{i}"), &mut d.rule.scope, &keys, t);
                });
            }
            self.content_dirty |= dirty;
            if let Some(e) = &self.content_error {
                wrapped(ui, e, 12.5, t.danger);
            }
            (add, discard, save) = rule_foot(ui, self.content_dirty, self.busy);
        });
        if let Some(i) = remove {
            self.content.remove(i);
            self.content_dirty = true;
        }
        if add {
            self.content.push(ContentDraft { rule: ContentRule { id: 0, name: String::new(), tags: Vec::new(), scope: RuleScope::Users }, tags: String::new() });
            self.content_dirty = true;
        }
        if discard {
            self.set_content(self.content_saved.clone());
            self.content_error = None;
        }
        if save {
            let body = ContentRules { rules: self.content.iter().map(|d| d.rule.clone()).collect() };
            self.run(ui.ctx(), move |c| Msg::Content(c.set_content_rules(&body).map_err(|e| e.to_string()), true));
        }
    }

    /// Tagging rules: files some keys may see but not tag, by the site
    /// they came from, the subscription that brought them, or a tag.
    fn tagging_rules(&mut self, ui: &mut Ui, t: &Tokens) {
        let keys = self.keys.clone().unwrap_or_default();
        let tag_services: Vec<&ServiceInfo> = self.services.iter().filter(|s| s.kind.to_lowercase().contains("tag")).collect();
        let mut sources: Vec<String> = vec!["tags an AI key applied".to_string()];
        sources.extend(tag_services.iter().map(|s| format!("every tag in \u{201c}{}\u{201d}", s.name)));
        let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
        self.from = self.from.min(sources.len() - 1);
        let (mut remove, mut add, mut discard, mut save, mut count) = (None, false, false, false, None);
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            head(ui, "tagging rules", self.tagging.len(), t);
            note(
                ui,
                "Keep some keys from tagging certain files, for a key you hand to an AI tagger: files that came from a site (they arrived with that site's tags), or files carrying a tag you choose. The key still sees the files; its tag edits to them are refused, through the native API, the Hydrus-compatible API and MCP tools alike, and the agent is told which rule stopped it. A site covers its subdomains: e621.net also means static1.e621.net.",
                t,
            );
            if self.tagging.is_empty() {
                kit::say(ui, "no rules; a key that may edit tags may tag every file it sees", 12.5, REGULAR, t.muted);
            }
            let mut dirty = false;
            for (i, d) in self.tagging.iter_mut().enumerate() {
                rule_box(ui, t, |ui| {
                    let (changed, removed) = rule_head(ui, &mut d.rule.name, "rule name, e.g. leave e621 files alone", ("tagging-name", i));
                    dirty |= changed;
                    if removed {
                        remove = Some(i);
                    }
                    let width = ui.available_width();
                    if kit::labelled_field(ui, "do not tag files from these sites (comma separated)", Field::new(&mut d.sites).hint("e.g. e621.net, danbooru.donmai.us").width(width).id(Id::unique(("tagging-sites", i)))).changed() {
                        d.rule.sites = list_of(&d.sites);
                        dirty = true;
                    }
                    kit::labelled(ui, "or files these subscriptions brought in", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                            if self.subs.is_empty() {
                                kit::say(ui, "no subscriptions yet", 12.0, REGULAR, t.muted);
                            }
                            for sub in &self.subs {
                                let at = d.rule.subscriptions.iter().position(|x| *x == sub.id);
                                let response = chip(ui, &sub.name, if at.is_some() { Chip::Active } else { Chip::Plain }, true, t);
                                kit::tooltip(ui, &response, &sub.gug);
                                if response.clicked() {
                                    match at {
                                        Some(at) => drop(d.rule.subscriptions.remove(at)),
                                        None => d.rule.subscriptions.push(sub.id),
                                    }
                                    dirty = true;
                                }
                            }
                        });
                    });
                    let r = kit::labelled_field(ui, "or files tagged (tags separated by spaces; a tag's own spaces as underscores)", Field::new(&mut d.tags).hint("e.g. tagged_by_hand").width(width).id(Id::unique(("tagging-tags", i))));
                    if self.suggest.under(ui.ctx(), &r, &mut d.tags, Sep::Space, false) | r.changed() {
                        d.rule.tags = tags_of(&d.tags);
                        dirty = true;
                    }
                    dirty |= scope_editor(ui, &format!("tagging-scope-{i}"), &mut d.rule.scope, &keys, t);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let names_files = !(d.rule.sites.is_empty() && d.rule.tags.is_empty() && d.rule.subscriptions.is_empty());
                        let response = ui.add(Button::new("remove tags already on these files\u{2026}").small().enabled(names_files && !self.busy));
                        kit::tooltip(ui, &response, "count the tags to remove from the files this rule names, then ask before removing them");
                        if response.clicked() {
                            count = Some(i);
                        }
                        kit::select(ui, &format!("tagging-from-{i}"), &mut self.from, &sources, 250.0);
                    });
                });
            }
            self.tagging_dirty |= dirty;
            if let Some(e) = &self.tagging_error {
                wrapped(ui, e, 12.5, t.danger);
            }
            if let Some(said) = &self.cleared {
                note(ui, said, t);
            }
            (add, discard, save) = rule_foot(ui, self.tagging_dirty, self.busy);
        });
        if let Some(i) = count {
            let rule = self.tagging[i].rule.clone();
            let service = self.from.checked_sub(1).and_then(|at| tag_services.get(at)).map(|s| (s.id.to_string(), s.name.clone()));
            let body = ClearAiTagsBody { sites: rule.sites, tags: rule.tags, subscriptions: rule.subscriptions, dry_run: true, service: service.as_ref().map(|s| s.0.clone()) };
            let (name, service) = (if rule.name.is_empty() { "this rule".to_string() } else { rule.name }, service.map(|s| s.1));
            self.busy = true;
            self.run(ui.ctx(), move |c| Msg::Counted(c.clear_ai_tags(&body).map(|r| (body, r, service, name)).map_err(|e| e.to_string())));
        }
        if let Some(i) = remove {
            self.tagging.remove(i);
            self.tagging_dirty = true;
        }
        if add {
            self.tagging.push(TaggingDraft {
                rule: TaggingRule { id: 0, name: String::new(), sites: Vec::new(), tags: Vec::new(), subscriptions: Vec::new(), scope: RuleScope::Keys { prefixes: Vec::new() } },
                sites: String::new(),
                tags: String::new(),
            });
            self.tagging_dirty = true;
        }
        if discard {
            self.set_tagging(self.tagging_saved.clone());
            self.tagging_error = None;
        }
        if save {
            let body = TaggingRules { rules: self.tagging.iter().map(|d| d.rule.clone()).collect() };
            self.run(ui.ctx(), move |c| Msg::Tagging(c.set_tagging_rules(&body).map_err(|e| e.to_string()), true));
        }
    }

    /// The tags are counted; removing them is asked first.
    fn confirm_clear(&mut self, ctx: &Context) {
        let Some(c) = &self.clearing else { return };
        let head = format!("Remove {} tags from {} files?", commas(u64::from(c.tags)), commas(u64::from(c.files)));
        let words = match &c.service {
            Some(name) => format!("Every tag in the tag service \u{201c}{name}\u{201d} is removed from the files this rule names, whoever applied it. Tags in other services, and every other file, stay as they are. There is no undo short of a database backup."),
            None => "Only tags an AI key applied are removed, and only from the files this rule names. Tags that came with the files, and tags people added, stay. There is no undo: the tagger would have to tag the files again.".to_string(),
        };
        let busy = self.busy;
        let ((yes, no), dismissed) = kit::dialog(ctx, Id::unique("keys-clear-tags"), 480.0, &head, |ui| {
            kit::paragraph(ui, &words);
            ui.horizontal(|ui| (ui.add(Button::new("Remove the tags").danger().enabled(!busy)).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
        });
        let yes = yes || kit::dialog_enter(ctx, Id::unique("keys-clear-tags"));
        if yes {
            let body = ClearAiTagsBody { dry_run: false, ..c.body.clone() };
            self.busy = true;
            self.run(ctx, move |c| Msg::Cleared(c.clear_ai_tags(&body).map_err(|e| e.to_string())));
        } else if no || dismissed {
            self.clearing = None;
        }
    }
}

// ------------------------------------------------------------------ pieces

/// `.section-head`: a card's title with a count at its right.
pub fn head(ui: &mut Ui, title: &str, count: usize, t: &Tokens) {
    ui.horizontal(|ui| {
        kit::say(ui, title, 14.0, BOLD, t.text);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| kit::say(ui, &count.to_string(), 13.0, REGULAR, t.muted));
    });
}

pub fn wrapped(ui: &mut Ui, words: &str, size: f32, color: Color32) {
    let g = text::wrapped(ui.ctx(), words, size, REGULAR, color, 1.45, ui.available_width());
    let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(rect.min, g, color);
}

/// `.muted.small-note`
pub fn note(ui: &mut Ui, words: &str, t: &Tokens) {
    wrapped(ui, words, 12.0, t.muted);
}

/// Monospaced words that wrap; a key or a command breaks anywhere.
pub fn mono_block(ui: &mut Ui, words: &str, size: f32, color: Color32, anywhere: bool) {
    let format = TextFormat { font_id: text::mono_font(size, false), line_height: Some((size * 1.5).round()), color, ..Default::default() };
    let mut job = LayoutJob::single_section(words.to_string(), format);
    job.wrap.max_width = ui.available_width();
    job.wrap.break_anywhere = anywhere;
    let g = ui.ctx().fonts_mut(|f| f.layout_job(job));
    let (rect, _) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(rect.min, g, color);
}

#[derive(Clone, Copy, PartialEq)]
pub enum Chip {
    Plain,
    Active,
    Warn,
    Muted,
}

/// `.chip`: a small pill; one that can be pressed shows a hand.
pub fn chip(ui: &mut Ui, label: &str, how: Chip, press: bool, t: &Tokens) -> egui::Response {
    let (fill, line, ink) = match how {
        Chip::Plain => (t.card_soft, t.line_strong, t.text_soft),
        Chip::Active => (t.accent, t.accent, Color32::WHITE),
        Chip::Warn => (t.danger_soft, t.danger, t.danger),
        Chip::Muted => (t.card_soft, t.line_strong, t.muted),
    };
    let g = text::line(ui.ctx(), label, 12.0, SEMIBOLD, ink, 1.3);
    let (rect, response) = ui.allocate_exact_size(vec2(g.size().x + 22.0, 24.0), if press { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    p.rect(rect, 12.0, fill, Stroke::new(1.0, line), StrokeKind::Inside);
    p.galley(pos2(rect.left() + 11.0, rect.center().y - g.size().y / 2.0), g, ink);
    if press && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// `.rule`: one rule's box.
fn rule_box(ui: &mut Ui, t: &Tokens, contents: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE.fill(t.card_soft).stroke(Stroke::new(1.0, t.line)).corner_radius(corner(10.0)).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        contents(ui);
    });
}

/// `.rule-head`: the rule's name and its remove button. Gives whether
/// the name changed and whether remove was pressed.
fn rule_head(ui: &mut Ui, name: &mut String, hint: &str, id: (&str, usize)) -> (bool, bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let width = (ui.available_width() - 90.0).max(120.0);
        let changed = Field::new(name).hint(hint).width(width).id(Id::unique(id)).show(ui).changed();
        (changed, ui.add(Button::new("remove").small().danger()).clicked())
    })
    .inner
}

/// "applies to": who a rule is for, and the keys when it names them.
/// Gives whether it changed.
fn scope_editor(ui: &mut Ui, salt: &str, scope: &mut RuleScope, keys: &[AccessKeyInfo], t: &Tokens) -> bool {
    let mut at = match scope {
        RuleScope::Users => 0,
        RuleScope::NonAdmins => 1,
        RuleScope::Guests => 2,
        RuleScope::Keys { .. } => 3,
    };
    let width = ui.available_width();
    let mut changed = kit::labelled(ui, "applies to", |ui| kit::select(ui, salt, &mut at, &SCOPES, width));
    if changed {
        *scope = match at {
            0 => RuleScope::Users,
            1 => RuleScope::NonAdmins,
            2 => RuleScope::Guests,
            _ => RuleScope::Keys { prefixes: if let RuleScope::Keys { prefixes } = scope { std::mem::take(prefixes) } else { Vec::new() } },
        };
    }
    if let RuleScope::Keys { prefixes } = scope {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if keys.is_empty() {
                kit::say(ui, "no keys to pick from", 12.0, REGULAR, t.muted);
            }
            for k in keys {
                let on = prefixes.iter().position(|p| *p == k.key_prefix);
                if chip(ui, &format!("{} {}", k.name, k.key_prefix), if on.is_some() { Chip::Active } else { Chip::Plain }, true, t).clicked() {
                    match on {
                        Some(i) => drop(prefixes.remove(i)),
                        None => prefixes.push(k.key_prefix.clone()),
                    }
                    changed = true;
                }
            }
        });
    }
    changed
}

/// The foot of a rules card: add at the left; discard and save at the
/// right. Gives which of the three was pressed.
fn rule_foot(ui: &mut Ui, dirty: bool, busy: bool) -> (bool, bool, bool) {
    ui.horizontal(|ui| {
        let add = ui.add(Button::new("add rule").small()).clicked();
        let (save, discard) = ui
            .with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let save = ui.add(Button::new("save rules").primary().enabled(dirty && !busy)).clicked();
                (save, dirty && ui.add(Button::new("discard changes").small()).clicked())
            })
            .inner;
        (add, discard, save)
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_and_site_fields_read_as_the_web_apps() {
        assert_eq!(tags_of("  Red_Fox rating:explicit red_fox "), vec!["red fox".to_string(), "rating:explicit".to_string()]);
        assert_eq!(words_of(&["red fox".to_string(), "female".to_string()]), "red_fox female");
        assert_eq!(list_of("e621.net, , danbooru.donmai.us,e621.net"), vec!["e621.net".to_string(), "danbooru.donmai.us".to_string()]);
    }

    #[test]
    fn every_permission_is_on_the_page_once() {
        for p in Permission::ALL {
            assert_eq!(PERMISSIONS.iter().filter(|x| x.id == p).count(), 1, "{p:?}");
        }
        assert_eq!(preset(3).len(), Permission::ALL.len());
        assert_eq!(preset(1), vec![Permission::SearchForAndFetchFiles, Permission::EditFileTags]);
    }
}
