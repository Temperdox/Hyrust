//! The management view's search page (`SearchPage.tsx`): the search panel
//! and the page's tags at the side, the thumbnails beside them.
//!
//! Searches, the tag list and thumbnails are fetched on other threads and
//! answered through a channel the page reads each frame.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;

use eframe::egui::{self, Context, Id, Rect, Ui, UiBuilder, Vec2, pos2, vec2};
use hyrust_api_types::{FileSummary, InboxScope, PageQuery, Place, SearchRequest, ServiceInfo, SortField, TagCount, TagsSummaryBody};
use hyrust_client::Client;

use crate::dialogs::{Details, ManageTags};
use crate::kit::page::Cell;
use crate::kit::text::{self, BODY, BOLD, REGULAR};
use crate::kit::tokens::{RADIUS, RADIUS_SM};
use crate::kit::{self, Button, Field, MenuItem, MenuSection, paint, tokens};
use crate::viewer::{Viewer, clear_opened};

/// Files asked for at a time.
const PAGE: usize = 256;
/// `MIN_CELL` and `GAP` of `ThumbnailGrid.tsx`.
pub const MIN_CELL: f32 = 200.0;
pub const GAP: f32 = 8.0;

/// `SORTS` and `ORDER_LABELS` of `SearchPanel.tsx`: the field, its name,
/// and what descending and ascending are called for it.
const SORTS: [(SortField, &str, [&str; 2]); 8] = [
    (SortField::ImportTime, "import time", ["newest first", "oldest first"]),
    (SortField::Size, "file size", ["largest first", "smallest first"]),
    (SortField::Width, "width", ["widest first", "narrowest first"]),
    (SortField::Height, "height", ["tallest first", "shortest first"]),
    (SortField::Duration, "duration", ["longest first", "shortest first"]),
    (SortField::NumFrames, "frames", ["most frames first", "fewest frames first"]),
    (SortField::Id, "id", ["newest first", "oldest first"]),
    (SortField::Random, "random", ["random", "random"]),
];

/// `SYSTEM_SUGGESTIONS` of `SearchPanel.tsx`: offered once "system:" is
/// typed.
const SYSTEM: [&str; 12] = [
    "system:inbox",
    "system:archive",
    "system:everything",
    "system:filetype=image",
    "system:filetype=video",
    "system:filetype=animation",
    "system:has audio",
    "system:no audio",
    "system:width>=1920",
    "system:size>10mb",
    "system:duration>30s",
    "system:imported<7d",
];

/// Which page of a server was open, kept with the app's settings to open
/// the app as it was. The pages themselves (their searches) are kept by
/// the server, so the web app and this one show the same tabs.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PageState {
    /// The server it was a page of: another server's is not restored.
    pub server: String,
    /// The open page, by the id the server knows it by.
    pub tab: String,
    /// The file open in the viewer, by its id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viewing: Option<u32>,
}

/// The name the API has for a sort.
fn sort_name(sort: SortField) -> &'static str {
    match sort {
        SortField::ImportTime => "import_time",
        SortField::Size => "size",
        SortField::Width => "width",
        SortField::Height => "height",
        SortField::Duration => "duration",
        SortField::NumFrames => "num_frames",
        SortField::Id => "id",
        SortField::Random => "random",
    }
}

/// A page's scope. Pages saved before scopes held the inbox as a
/// `system:inbox` term, or only in their name (`liftScope` of the web
/// app).
fn scope_of(query: &PageQuery, name: &str) -> InboxScope {
    if let Some(scope) = query.scope {
        return scope;
    }
    let has = |t: &str| query.terms.iter().any(|x| x == t);
    if has("system:inbox") || name == "inbox" {
        InboxScope::Inbox
    } else if has("system:archive") || name == "archive" {
        InboxScope::Archive
    } else {
        InboxScope::All
    }
}

/// What the server calls the files deleted for good, where a file
/// domain's name goes.
const DELETED: &str = "deleted";

/// Which of the rail's five a query is, if it is one of them.
pub fn shown_of(query: &PageQuery, name: &str) -> Option<Shown> {
    match query.file_domain.as_deref() {
        Some("trash") => Some(Shown::Trash),
        Some(DELETED) => Some(Shown::Deleted),
        None | Some("my files") => Some(match scope_of(query, name) {
            InboxScope::All => Shown::Files,
            InboxScope::Inbox => Shown::Inbox,
            InboxScope::Archive => Shown::Archive,
        }),
        Some(_) => None,
    }
}

impl Shown {
    /// The query of a new page showing this.
    pub fn query(self) -> PageQuery {
        PageQuery {
            scope: Some(match self {
                Shown::Inbox => InboxScope::Inbox,
                Shown::Archive => InboxScope::Archive,
                Shown::Files | Shown::Trash | Shown::Deleted => InboxScope::All,
            }),
            file_domain: Some(
                match self {
                    Shown::Trash => "trash",
                    Shown::Deleted => DELETED,
                    _ => "my files",
                }
                .to_string(),
            ),
            sort: "import_time".to_string(),
            descending: true,
            ..PageQuery::default()
        }
    }
}

/// What the rail's five file buttons show: everything, the inbox, the
/// archive, the trash, or the records of files deleted for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Files,
    Inbox,
    Archive,
    Trash,
    Deleted,
}

impl Shown {
    pub fn name(self) -> &'static str {
        match self {
            Shown::Files => "files",
            Shown::Inbox => "inbox",
            Shown::Archive => "archive",
            Shown::Trash => "trash",
            Shown::Deleted => "deleted",
        }
    }
}

/// What the menu and the keys do to the chosen files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Archive,
    Inbox,
    Trash,
    /// Bring back from the trash.
    Restore,
    /// Delete for good, keeping a record that it was.
    Purge,
    /// Delete for good as if it had never been imported.
    Discard,
}

enum Msg {
    Hits { prefix: String, hits: Vec<(String, Option<u64>)> },
    Acted { act: Act, ids: Vec<u32>, result: Result<(), String> },
    /// Something that went wrong away from the page, for the status bar.
    Notice(String),
    Services(Vec<ServiceInfo>),
    /// Every id the search matches, for "select all".
    AllIds { serial: u64, ids: Vec<u32> },
    /// Files were moved in the library's order, or could not be.
    Moved(Result<(), String>),
    /// Tags were copied: they are kept here as well as on the clipboard.
    Copied(Vec<String>),
    Files { serial: u64, offset: usize, result: Result<(u64, Vec<FileSummary>), String> },
    Tags { serial: u64, tags: Vec<TagCount> },
    /// The tags of the files picked, for the list at the side.
    PickedTags { ids: Vec<u32>, tags: Vec<TagCount> },
    Thumb { id: u32, image: Option<(egui::ColorImage, egui::ColorImage)> },
    /// The preview box's picture.
    Preview { id: u32, image: Option<egui::ColorImage> },
}

/// The search box is folded to its one line (`hyrust.search.collapsed`
/// in the web app): every search page's, kept with the settings.
pub static FOLDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The fold button's arrow while the box is folded.
const CHEVRON_DOWN: kit::icon::Icon = kit::icon::Icon { view: 24.0, size: 14.0, stroke: Some(2.4), parts: &[kit::icon::Part::Path("M5 9l7 7 7-7")] };

/// The widest a preview picture is kept: the box is small.
const PREVIEW_MOST: u32 = 900;

/// `PreviewPanel`: the file shown in the box under the tag list.
struct Preview {
    id: u32,
    /// Its picture, larger than the thumbnail, once it has come.
    big: Option<egui::TextureHandle>,
    /// A video's player: it plays in the box, never heard.
    #[cfg(feature = "video")]
    player: Option<Box<crate::video::Player>>,
}

enum Thumb {
    /// The thumbnail, and the same as stream mode shows it.
    Ready(egui::TextureHandle, egui::TextureHandle),
    Missing,
}

pub struct SearchPage {
    client: Client,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    terms: Vec<String>,
    chosen_term: Option<usize>,
    entry: String,
    sort: usize,
    descending: bool,
    seed: Option<u64>,
    files: Vec<FileSummary>,
    total: u64,
    loading: bool,
    error: Option<String>,
    /// Goes up with every new search, so answers to an older one are
    /// dropped.
    serial: u64,
    tags: Vec<TagCount>,
    /// The tags of the files picked (`TagListPanel` follows the
    /// selection), and the picked files they are for.
    picked_tags: Option<(Vec<u32>, Vec<TagCount>)>,
    picked_asked: Vec<u32>,
    /// The tag list's order (0 default, 1 count, 2 a-z) and filter.
    tag_sort: usize,
    tag_filter: String,
    /// The list as shown, worked out again only when something changed.
    tag_rows: (u64, usize, String, Vec<TagCount>),
    tag_gen: u64,
    /// The tag right-clicked in the list.
    tag_menu: Option<String>,
    /// A tag to open in a new page, for the shell to take.
    open_tag: Option<String>,
    /// A change was heard that may touch what the page shows: when, and
    /// when it last read itself again (`useLibraryEvents`' 400 ms burst,
    /// 1.5 s steady).
    stale: Option<std::time::Instant>,
    refreshed: Option<std::time::Instant>,
    thumbs: HashMap<u32, Thumb>,
    /// How many of the search's files have come, counting those stream
    /// mode hides; how many it hid of them; and the search's own total.
    fetched: usize,
    hidden_out: u64,
    raw_total: u64,
    /// Stream mode's changes as last seen (`stream::epochs`).
    stream_seen: (u64, u64),
    /// The grid's scroll area: its own for each page, so scrolling one
    /// page's files never moves another's.
    grid_id: egui::Id,
    /// Thumbnails asked for and not yet answered.
    pending: HashSet<u32>,
    selected: HashSet<u32>,
    /// The tags offered under the entry, each with its count, and the
    /// typed text they answer.
    hits: Vec<(String, Option<u64>)>,
    asked: String,
    highlight: usize,
    /// Where the offered tags were drawn, while they show.
    offered: Option<Rect>,
    viewer: Option<Viewer>,
    /// A deletion being asked about: to the trash, for good, or as if
    /// never imported.
    confirm: Option<Act>,
    /// The library's services, for the domain choosers.
    services: Vec<ServiceInfo>,
    /// The file domain and the tag domain searched, by name: none is "my
    /// files" and all known tags.
    file_domain: Option<String>,
    tag_domain: Option<String>,
    /// Everything, or only the inbox or the archive.
    scope: InboxScope,
    /// Thumbnails can be dragged into order.
    arranging: bool,
    /// The file a drag began on, while arranging.
    dragging: Option<u32>,
    /// Where a Shift press reaches from.
    anchor: Option<u32>,
    /// The file under the pointer in the grid: Ctrl+C copies it when none
    /// is chosen.
    over: Option<u32>,
    /// What the preview box shows.
    preview: Option<Preview>,
    /// A file to open in the viewer once the search has answered: the one
    /// that was open when the app last closed.
    reopen: Option<u32>,
    /// The tags last copied here, which "paste tags" offers without
    /// anything being pressed (the owner asked, 2026-12-08: they go to
    /// the computer's clipboard and are kept in the app too).
    copied: Vec<String>,
    /// The open dialogs over the page.
    details: Option<Details>,
    /// The details are to open for the chosen file.
    details_asked: bool,
    manage: Option<ManageTags>,
    /// Something done to files that did not work.
    notice: Option<String>,
    /// Files were changed: the counts kept elsewhere are out of date.
    changed: bool,
}

impl SearchPage {
    /// A page showing `query` (a page the server keeps, called `name`).
    /// `reopen` is a file to open in the viewer once the search has
    /// answered: the one that was open when the app last closed.
    pub fn of(client: Client, query: &PageQuery, name: &str, reopen: Option<u32>, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        clear_opened();
        let mut page = Self {
            client,
            tx,
            rx,
            terms: Vec::new(),
            chosen_term: None,
            entry: String::new(),
            sort: 0,
            descending: true,
            seed: None,
            files: Vec::new(),
            total: 0,
            loading: false,
            error: None,
            serial: 0,
            tags: Vec::new(),
            thumbs: HashMap::new(),
            fetched: 0,
            hidden_out: 0,
            raw_total: 0,
            stream_seen: crate::stream::Scope::Files.epochs(),
            grid_id: {
                static PAGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                egui::Id::unique(("search-grid", PAGES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)))
            },
            pending: HashSet::new(),
            selected: HashSet::new(),
            hits: Vec::new(),
            asked: String::new(),
            highlight: 0,
            offered: None,
            viewer: None,
            confirm: None,
            services: Vec::new(),
            file_domain: None,
            tag_domain: None,
            scope: InboxScope::All,
            arranging: false,
            dragging: None,
            anchor: None,
            over: None,
            reopen: None,
            copied: Vec::new(),
            preview: None,
            picked_tags: None,
            picked_asked: Vec::new(),
            tag_sort: 0,
            tag_filter: String::new(),
            tag_rows: (u64::MAX, 0, String::new(), Vec::new()),
            tag_gen: 0,
            tag_menu: None,
            open_tag: None,
            stale: None,
            refreshed: None,
            details: None,
            details_asked: false,
            manage: None,
            notice: None,
            changed: false,
        };
        page.scope = scope_of(query, name);
        // "my files" is what no domain means
        page.file_domain = query.file_domain.clone().filter(|d| d != "my files");
        page.tag_domain = query.tag_domain.clone();
        // the scope is the page's own now, not a term
        page.terms = query.terms.iter().filter(|t| query.scope.is_some() || (*t != "system:inbox" && *t != "system:archive")).cloned().collect();
        page.sort = SortField::parse(&query.sort).and_then(|sort| SORTS.iter().position(|s| s.0 == sort)).unwrap_or(0);
        page.descending = query.descending;
        page.seed = query.seed;
        page.search(ctx);
        // after the search, which closes any viewer
        page.reopen = reopen;
        let (client, tx, wake) = (page.client.clone(), page.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Services(client.services().unwrap_or_default()));
            wake.request_repaint();
        });
        page
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    /// The status bar's words.
    pub fn status(&self) -> String {
        if let Some(notice) = &self.notice {
            return notice.clone();
        }
        let mut files = format!("{} file{}", commas(self.total), if self.total == 1 { "" } else { "s" });
        if self.arranging && self.can_arrange() {
            files += " \u{b7} arranging: drag thumbnails into order";
        }
        if self.selected.is_empty() { files } else { format!("{files}, {} selected", commas(self.selected.len() as u64)) }
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    /// A tag to open in a page of its own (a double click in the tag list,
    /// or its menu), since this was last asked.
    pub fn take_open_tag(&mut self) -> Option<String> {
        self.open_tag.take()
    }

    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    // ------------------------------------------------------------ fetching

    /// Search afresh with the terms and sort as they are.
    fn search(&mut self, ctx: &Context) {
        self.serial += 1;
        self.selected.clear();
        self.viewer = None;
        self.fetch(0, ctx);
    }

    /// The page's search as the server keeps it.
    pub fn query(&self) -> PageQuery {
        PageQuery {
            scope: Some(self.scope),
            terms: self.terms.clone(),
            file_domain: Some(self.file_domain.clone().unwrap_or_else(|| "my files".to_string())),
            tag_domain: self.tag_domain.clone(),
            sort: sort_name(SORTS[self.sort].0).to_string(),
            descending: self.descending,
            seed: self.seed,
        }
    }

    /// The file open in the viewer, by its id (while the one to reopen is
    /// still on its way, it is still the one).
    pub fn viewing(&self) -> Option<u32> {
        self.viewer.as_ref().and_then(|v| self.files.get(v.index())).map(|f| f.id).or(self.reopen)
    }

    /// Which of the rail's five the page is showing, if it is one of them:
    /// the trash, the deleted, or "my files" whole or by inbox or archive.
    pub fn shown(&self) -> Option<Shown> {
        if self.in_trash() {
            return Some(Shown::Trash);
        }
        if self.in_deleted() {
            return Some(Shown::Deleted);
        }
        self.file_domain.is_none().then_some(match self.scope {
            InboxScope::All => Shown::Files,
            InboxScope::Inbox => Shown::Inbox,
            InboxScope::Archive => Shown::Archive,
        })
    }

    /// Say something in the status bar.
    pub fn say(&mut self, words: String) {
        self.notice = Some(words);
    }

    /// Something changed on the server that this page may show (files
    /// added, their tags, inbox or place, the rules): it reads what it has
    /// loaded again soon, keeping the scroll and the choice.
    pub fn nudge(&mut self) {
        self.stale = self.stale.or(Some(std::time::Instant::now()));
    }

    /// Read again what is loaded (at most 2048), when a nudge is due. Not
    /// while the viewer is open: the file on show stays where it is.
    fn refresh_when_due(&mut self, ctx: &Context) {
        let Some(since) = self.stale else { return };
        let burst = std::time::Duration::from_millis(400);
        let steady = std::time::Duration::from_millis(1500);
        let wait = burst.saturating_sub(since.elapsed()).max(self.refreshed.map_or(std::time::Duration::ZERO, |r| steady.saturating_sub(r.elapsed())));
        if !wait.is_zero() || self.loading || self.viewer.is_some() || self.dragging.is_some() {
            ctx.request_repaint_after(wait.max(std::time::Duration::from_millis(100)));
            return;
        }
        (self.stale, self.refreshed) = (None, Some(std::time::Instant::now()));
        // the picked files' tags are asked for again too
        self.picked_asked.clear();
        let limit = self.fetched.clamp(PAGE, 2048);
        self.fetch_n(0, limit, ctx);
    }

    /// The terms of the search, as typed.
    pub fn terms(&self) -> &[String] {
        &self.terms
    }

    /// Put `term` first in place of every term `is` names, and search.
    pub fn replace_terms(&mut self, is: fn(&str) -> bool, term: &str, ctx: &Context) {
        self.terms.retain(|t| !is(t));
        self.terms.insert(0, term.to_string());
        self.chosen_term = None;
        self.search(ctx);
    }

    /// Search again where the page is: the choice and the viewer stay.
    pub fn reload(&mut self, ctx: &Context) {
        self.serial += 1;
        self.fetch(0, ctx);
    }

    /// The search as the server is asked it.
    fn request(&self, offset: usize, limit: usize) -> SearchRequest {
        SearchRequest {
            scope: self.scope,
            terms: self.terms.clone(),
            file_domain: self.file_domain.clone(),
            // none is all known tags, the web app's default
            tag_domain: self.tag_domain.clone(),
            sort: SORTS[self.sort].0,
            descending: self.descending,
            offset,
            limit,
            seed: self.seed,
            ids_only: false,
        }
    }

    fn fetch(&mut self, offset: usize, ctx: &Context) {
        self.fetch_n(offset, PAGE, ctx);
    }

    fn fetch_n(&mut self, offset: usize, limit: usize, ctx: &Context) {
        (self.loading, self.error) = (true, None);
        let request = self.request(offset, limit);
        let domain = self.tag_domain.clone();
        // the page of deleted files shows no tags
        let untagged = self.in_deleted();
        let (client, tx, ctx, serial) = (self.client.clone(), self.tx.clone(), ctx.clone(), self.serial);
        crate::bench::mark("files-asked");
        std::thread::spawn(move || {
            let result = client.search(&request).map(|r| (r.result.total, r.files)).map_err(|e| e.to_string());
            let ids: Option<Vec<u32>> = (offset == 0).then(|| result.as_ref().map(|(_, files)| files.iter().map(|f| f.id).filter(|id| !crate::stream::Scope::Files.hidden(*id)).collect()).unwrap_or_default());
            let _ = tx.send(Msg::Files { serial, offset, result });
            ctx.request_repaint();
            // the tags of the page's first files, for the list at the side
            if let Some(ids) = ids {
                let tags = if ids.is_empty() || untagged { Vec::new() } else { client.tags_summary(&TagsSummaryBody { ids, service: domain, limit: Some(2000), display: true }).unwrap_or_default() };
                let _ = tx.send(Msg::Tags { serial, tags });
                ctx.request_repaint();
            }
        });
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Files { serial, offset, result } if serial == self.serial => {
                    crate::bench::mark("files-came");
                    self.loading = false;
                    match result {
                        Ok((total, mut files)) => {
                            // what stream mode hides is left out as it comes
                            let came = files.len();
                            files.retain(|f| !crate::stream::Scope::Files.hidden(f.id));
                            let out = (came - files.len()) as u64;
                            if offset == 0 {
                                self.files = files;
                                (self.fetched, self.hidden_out) = (came, out);
                                let there: HashSet<u32> = self.files.iter().map(|f| f.id).collect();
                                self.selected.retain(|id| there.contains(id));
                            } else if offset == self.fetched {
                                self.files.extend(files);
                                self.fetched += came;
                                self.hidden_out += out;
                            }
                            self.raw_total = total;
                            self.total = total.saturating_sub(self.hidden_out);
                            // the file that was open last time, if the search still has it
                            if let Some(id) = self.reopen.take()
                                && let Some(index) = self.files.iter().position(|f| f.id == id)
                            {
                                self.open(index);
                            }
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Tags { serial, tags } if serial == self.serial => {
                    self.tags = tags;
                    self.tag_gen += 1;
                }
                Msg::PickedTags { ids, tags } if ids == self.picked_asked => {
                    self.picked_tags = Some((ids, tags));
                    self.tag_gen += 1;
                }
                Msg::Hits { prefix, hits } if prefix == self.asked => self.hits = hits.into_iter().filter(|h| !crate::stream::hidden_tag(&h.0)).collect(),
                Msg::Acted { act, ids, result } => match result {
                    Ok(()) => {
                        let n = ids.len();
                        let did = match act {
                            Act::Archive => "archived",
                            Act::Inbox => "sent to the inbox",
                            Act::Trash => "sent to the trash",
                            Act::Restore => "undeleted",
                            Act::Purge => "deleted permanently",
                            Act::Discard => "removed",
                        };
                        self.notice = Some(format!("{} file{} {did}", commas(n as u64), if n == 1 { "" } else { "s" }));
                        // the files shown are put right here: asking again
                        // would lose the place in the grid
                        let ids: HashSet<u32> = ids.into_iter().collect();
                        match act {
                            Act::Archive | Act::Inbox => {
                                for file in self.files.iter_mut().filter(|f| ids.contains(&f.id)) {
                                    file.inbox = act == Act::Inbox;
                                }
                            }
                            Act::Trash | Act::Restore | Act::Purge | Act::Discard => {
                                let before = self.files.len();
                                self.files.retain(|f| !ids.contains(&f.id));
                                self.total = self.total.saturating_sub((before - self.files.len()) as u64);
                                self.selected.retain(|id| !ids.contains(id));
                                // the tags at the side are of the files shown
                                self.refresh_tags(ctx);
                            }
                        }
                        self.changed = true;
                    }
                    Err(e) => self.notice = Some(e),
                },
                Msg::Notice(words) => self.notice = Some(words),
                Msg::Services(services) => self.services = services,
                Msg::Copied(tags) => {
                    self.notice = Some(format!("copied {} tag{}", commas(tags.len() as u64), if tags.len() == 1 { "" } else { "s" }));
                    self.copied = tags;
                }
                Msg::AllIds { serial, ids } if serial == self.serial => self.selected = ids.into_iter().collect(),
                Msg::Moved(result) => match result {
                    Ok(()) => self.reload(ctx),
                    Err(e) => self.notice = Some(format!("could not move the files: {e}")),
                },
                Msg::Thumb { id, image } => {
                    self.pending.remove(&id);
                    let thumb = match image {
                        Some((image, veil)) => Thumb::Ready(ctx.load_texture(format!("file-{id}"), image, egui::TextureOptions::LINEAR), ctx.load_texture(format!("veil-{id}"), veil, egui::TextureOptions::LINEAR)),
                        None => Thumb::Missing,
                    };
                    self.thumbs.insert(id, thumb);
                }
                Msg::Preview { id, image } => {
                    if let Some(p) = self.preview.as_mut().filter(|p| p.id == id) {
                        p.big = image.map(|image| ctx.load_texture(format!("preview-{id}"), image, egui::TextureOptions::LINEAR));
                    }
                }
                _ => {}
            }
        }
    }

    /// Ask for the thumbnails of what is on screen, at most sixteen at a
    /// time; what scrolls away before its turn is never fetched. More are
    /// only asked for as a frame is drawn, so the cap sets how many frames
    /// a screenful takes: at three, a grid came in three times slower than
    /// the web app's (measured 2026-12-09; one thumbnail is ~2.5 ms of work).
    /// Thumbnails come from the owner's own server, never an outside site.
    fn want(&mut self, ids: &[u32], ctx: &Context) {
        for &id in ids {
            if self.pending.len() >= 16 {
                break;
            }
            if !self.pending.insert(id) {
                continue;
            }
            let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let image = client.thumbnail(id).ok().and_then(|bytes| decode(&bytes)).map(|image| {
                    let veil = crate::stream::Scope::Files.veil(&image);
                    (image, veil)
                });
                let _ = tx.send(Msg::Thumb { id, image });
                ctx.request_repaint();
            });
        }
    }

    // ------------------------------------------------------------- actions

    /// Do `act` to the chosen files, on another thread.
    fn act(&mut self, act: Act, ctx: &Context) {
        let ids = self.chosen();
        // of a file deleted for good there is only the record
        if ids.is_empty() || self.in_deleted() {
            return;
        }
        // said while it runs, so a press is never met with nothing; and
        // given up after a minute, said too, rather than waiting unseen
        let n = ids.len();
        let doing = match act {
            Act::Archive => "archiving",
            Act::Inbox => "sending to the inbox",
            Act::Trash => "sending to the trash",
            Act::Restore => "undeleting",
            Act::Purge => "deleting permanently",
            Act::Discard => "removing",
        };
        self.notice = Some(format!("{doing} {} file{}\u{2026}", commas(n as u64), if n == 1 { "" } else { "s" }));
        let (client, tx, ctx) = (self.client.within(std::time::Duration::from_secs(60)), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let done = match act {
                Act::Archive => client.archive(&ids).map(|_| ()),
                Act::Inbox => client.inbox(&ids).map(|_| ()),
                Act::Trash => client.trash(&ids, None).map(|_| ()),
                Act::Restore => client.restore(&ids).map(|_| ()),
                Act::Purge => client.purge(&ids).map(|_| ()),
                Act::Discard => client.discard(&ids).map(|_| ()),
            };
            let what = match act {
                Act::Archive => "archive",
                Act::Inbox => "send to the inbox",
                Act::Trash => "send to the trash",
                Act::Restore => "undelete",
                Act::Purge => "delete permanently",
                Act::Discard => "remove",
            };
            let result = done.map_err(|e| format!("could not {what}: {e}"));
            let _ = tx.send(Msg::Acted { act, ids, result });
            ctx.request_repaint();
        });
    }

    /// Have the chosen files, deleted for good, downloaded again from the
    /// links saved with them. Each leaves this list as it arrives.
    fn download_again(&mut self, ctx: &Context) {
        let ids = self.chosen();
        if ids.is_empty() {
            return;
        }
        self.notice = Some(format!("asking for {} file{} again\u{2026}", commas(ids.len() as u64), if ids.len() == 1 { "" } else { "s" }));
        let (client, tx, ctx) = (self.client.within(std::time::Duration::from_secs(60)), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let files = |n: u32| format!("{} file{}", commas(u64::from(n)), if n == 1 { "" } else { "s" });
            let said = match client.download_again(&ids) {
                Ok(out) => {
                    let mut words = Vec::new();
                    if let Some(job) = &out.job {
                        words.push(format!("downloading {} again, into the inbox", files(job.total)));
                    }
                    if out.without_link > 0 {
                        words.push(format!("{} {} no link saved, so there is nowhere to download {} from", files(out.without_link), if out.without_link == 1 { "has" } else { "have" }, if out.without_link == 1 { "it" } else { "them" }));
                    }
                    if out.still_here > 0 {
                        words.push(format!("{} in the library already", files(out.still_here)));
                    }
                    words.join(" \u{b7} ")
                }
                Err(e) => format!("could not download them again: {e}"),
            };
            let _ = tx.send(Msg::Notice(said));
            ctx.request_repaint();
        });
    }

    /// Over the deleted files' grid: what the list is, and the button that
    /// gets the chosen ones back. Gives back the room under it.
    fn deleted_bar(&mut self, ui: &mut Ui, space: Rect) -> Rect {
        let ctx = ui.ctx().clone();
        let t = tokens(&ctx);
        let n = self.selected.len();
        let mut go = false;
        let used = ui
            .scope_builder(UiBuilder::new().max_rect(space), |ui| {
                kit::card(ui, 14.0, |ui| {
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 16.0;
                            let label = if n > 1 { format!("Download {} again", commas(n as u64)) } else { "Download again".to_string() };
                            let r = ui.add(Button::new(&label).icon(&kit::icon::IMPORT).primary().enabled(n > 0));
                            kit::tooltip(ui, &r, if n > 0 { "fetch the chosen files from the links saved with them, and put them back in the inbox with their tags" } else { "choose files below first (Ctrl+A for all)" });
                            go = r.clicked();
                            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                kit::say_wrapped(ui, "Deleted for good", BODY, BOLD, t.text);
                                kit::say_wrapped(ui, "The files are gone; their tags and links are kept. A file comes back if its site still has the very same one.", 13.0, REGULAR, t.muted);
                            });
                        });
                    });
                });
            })
            .response
            .rect;
        if go {
            self.download_again(&ctx);
        }
        Rect::from_min_max(pos2(space.left(), used.bottom() + 12.0), space.max)
    }

    /// A dialog is over the page: its keys are not the page's.
    fn modal(&self) -> bool {
        self.confirm.is_some() || self.details.is_some() || self.manage.is_some()
    }

    /// F3 opens manage tags for what is chosen, F2 the details of one
    /// file. In the grid and in the viewer.
    fn dialog_keys(&mut self, ctx: &Context) {
        let (tags, details) = ctx.input(|i| (i.key_pressed(egui::Key::F3), i.key_pressed(egui::Key::F2)));
        if tags {
            self.open_manage(ctx, false);
        }
        if details {
            self.open_details(ctx);
        }
    }

    /// Manage tags for what is chosen; with `paste`, opened to take
    /// copied tags.
    fn open_manage(&mut self, ctx: &Context, paste: bool) {
        let ids = self.chosen();
        if !ids.is_empty() {
            let dialog = ManageTags::new(self.client.clone(), ids, ctx);
            self.manage = Some(if paste { dialog.pasting(self.copied.clone()) } else { dialog });
        }
    }

    fn open_details(&mut self, ctx: &Context) {
        if self.selected.len() == 1
            && let Some(&id) = self.selected.iter().next()
        {
            self.details = Some(Details::new(self.client.clone(), id, ctx));
        }
    }

    /// Ask again for the tags at the side, after some were changed.
    fn refresh_tags(&mut self, ctx: &Context) {
        let ids: Vec<u32> = self.files.iter().take(PAGE).map(|f| f.id).collect();
        if ids.is_empty() {
            return;
        }
        let (client, tx, ctx, serial) = (self.client.clone(), self.tx.clone(), ctx.clone(), self.serial);
        std::thread::spawn(move || {
            let tags = client.tags_summary(&TagsSummaryBody { ids, service: None, limit: Some(2000), display: true }).unwrap_or_default();
            let _ = tx.send(Msg::Tags { serial, tags });
            ctx.request_repaint();
        });
    }

    /// Draw the open dialogs, and take in what they changed.
    fn dialogs(&mut self, ctx: &Context) {
        let mut changed = false;
        if std::mem::take(&mut self.details_asked) {
            self.open_details(ctx);
        }
        if let Some(dialog) = &mut self.details {
            let out = dialog.ui(ctx);
            changed |= out.changed;
            if !out.open {
                self.details = None;
            }
        }
        if let Some(dialog) = &mut self.manage {
            let out = dialog.ui(ctx);
            changed |= out.changed;
            if !out.open {
                self.manage = None;
            }
        }
        if changed {
            self.refresh_tags(ctx);
        }
    }

    /// Open the viewer at the first of the chosen files.
    fn open_chosen(&mut self) {
        if let Some(index) = self.files.iter().position(|f| self.selected.contains(&f.id)) {
            self.open(index);
        }
    }

    fn open(&mut self, index: usize) {
        if let Some(file) = self.files.get(index) {
            self.selected = HashSet::from([file.id]);
            if self.in_deleted() {
                // nothing to view: what is known of it instead
                self.details_asked = true;
                return;
            }
            self.viewer = Some(Viewer::new(self.client.clone(), index));
        }
    }

    /// The viewer, in the grid's place (`viewer.rs`): what it asks for is
    /// done here, to the page's files.
    fn view(&mut self, ui: &mut Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        let Some(mut viewer) = self.viewer.take() else { return };
        if self.files.is_empty() {
            return;
        }
        let keys = !ctx.egui_wants_keyboard_input() && !self.modal();
        let file = self.files[viewer.index().min(self.files.len() - 1)].clone();
        if keys {
            self.selected = HashSet::from([file.id]);
            self.dialog_keys(&ctx);
            if ctx.input(|i| i.key_pressed(egui::Key::I)) {
                self.open_details(&ctx);
            }
        }
        let thumbs = &self.thumbs;
        let thumb = |id: u32| match thumbs.get(&id) {
            Some(Thumb::Ready(texture, veil)) => Some(if crate::stream::Scope::Files.blurred(id) { veil.clone() } else { texture.clone() }),
            _ => None,
        };
        let events = viewer.ui(ui, rect, &self.files, self.total, &thumb, keys, true);
        if let Some(words) = events.notice {
            self.notice = Some(words);
        }
        if events.archive {
            self.selected = HashSet::from([file.id]);
            self.act(if file.inbox { Act::Archive } else { Act::Inbox }, &ctx);
        }
        if events.trash {
            self.selected = HashSet::from([file.id]);
            self.ask_delete();
        }
        if let Some(now) = self.files.get(viewer.index())
            && now.id != file.id
        {
            self.selected = HashSet::from([now.id]);
        }
        // more of the search comes in as the end nears
        if viewer.index() + 8 >= self.files.len() && !self.loading && (self.files.len() as u64) < self.total {
            self.fetch(self.fetched, &ctx);
        }
        // leaving the viewer lets go of everything fetched for it
        if !events.close {
            self.viewer = Some(viewer);
        }
    }

    /// The grid's keys (`SearchPage.tsx`): F7 archives, Delete asks about
    /// the trash (or, in the trash, about deleting for good), Insert
    /// brings back from the trash, F5 searches again, Ctrl+A chooses
    /// everything the search matches, Escape nothing, Enter opens the
    /// viewer, Ctrl+C copies the picture. Not while something is being typed.
    fn keys(&mut self, ctx: &Context) {
        if !self.modal()
            && self.viewer.is_none()
            && let Some(take) = crate::clip::asked(ctx)
        {
            self.copy_image(take, ctx);
        }
        if ctx.egui_wants_keyboard_input() || self.modal() || self.viewer.is_some() {
            return;
        }
        self.dialog_keys(ctx);
        let (archive, delete, insert, again, all, none, enter) = ctx.input(|i| {
            use egui::Key;
            (i.key_pressed(Key::F7), i.key_pressed(Key::Delete), i.key_pressed(Key::Insert), i.key_pressed(Key::F5), i.modifiers.command && i.key_pressed(Key::A), i.key_pressed(Key::Escape), i.key_pressed(Key::Enter))
        });
        if enter {
            self.open_chosen();
        }
        if archive {
            self.act(Act::Archive, ctx);
        }
        if delete {
            self.ask_delete();
        }
        if insert && self.in_trash() {
            self.act(Act::Restore, ctx);
        }
        if again {
            self.reload(ctx);
        }
        if all {
            self.select_all(ctx);
        }
        if none {
            self.selected.clear();
        }
    }

    /// Delete means delete: to the trash, or from the trash for good.
    /// Either is asked about first.
    fn ask_delete(&mut self) {
        if !self.selected.is_empty() && !self.in_deleted() {
            self.confirm = Some(if self.in_trash() { Act::Purge } else { Act::Trash });
        }
    }

    /// The trash is the file domain being searched.
    fn in_trash(&self) -> bool {
        // by its name too, for before the services have come
        self.file_domain.as_ref().is_some_and(|name| name == "trash" || self.services.iter().any(|s| s.kind == "Trash" && &s.name == name))
    }

    /// The page lists files deleted for good: records, with no file.
    fn in_deleted(&self) -> bool {
        self.file_domain.as_deref() == Some(DELETED)
    }

    /// Arranging moves files in the library's import-time order, so it
    /// needs that sort.
    fn can_arrange(&self) -> bool {
        SORTS[self.sort].0 == SortField::ImportTime && !self.in_deleted()
    }

    /// What is chosen, in the order of the page, then whatever is chosen
    /// that the page has not loaded (select all reaches those).
    fn chosen(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.files.iter().map(|f| f.id).filter(|id| self.selected.contains(id)).collect();
        if ids.len() < self.selected.len() {
            let seen: HashSet<u32> = ids.iter().copied().collect();
            let mut rest: Vec<u32> = self.selected.iter().copied().filter(|id| !seen.contains(id)).collect();
            rest.sort_unstable();
            ids.extend(rest);
        }
        ids
    }

    /// Choose every file the search matches, loaded or not: the loaded
    /// ones at once, the rest when a search for ids alone has answered.
    fn select_all(&mut self, ctx: &Context) {
        self.selected = self.files.iter().map(|f| f.id).collect();
        if self.files.len() as u64 >= self.total {
            return;
        }
        let (client, tx, ctx, serial, total) = (self.client.clone(), self.tx.clone(), ctx.clone(), self.serial, self.raw_total);
        let mut request = self.request(0, 5000);
        request.ids_only = true;
        std::thread::spawn(move || {
            let mut ids = Vec::new();
            while (request.offset as u64) < total {
                let Ok(found) = client.search(&request) else { return };
                let short = found.result.ids.len() < request.limit;
                ids.extend(found.result.ids.into_iter().filter(|id| !crate::stream::Scope::Files.hidden(*id)));
                if short {
                    break;
                }
                request.offset += request.limit;
            }
            let _ = tx.send(Msg::AllIds { serial, ids });
            ctx.request_repaint();
        });
    }

    /// Copy every tag of what is chosen, from every tag service: to the
    /// computer's clipboard one to a line, and into the app's own keeping
    /// for "paste tags".
    fn copy_tags(&mut self, ctx: &Context) {
        let ids = self.chosen();
        if ids.is_empty() {
            return;
        }
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let said = match client.tags_summary(&TagsSummaryBody { ids, service: None, limit: Some(5000), display: false }) {
                Ok(tags) => {
                    let mut seen = HashSet::new();
                    let lines: Vec<String> = tags.into_iter().map(|t| t.tag).filter(|t| seen.insert(t.clone())).collect();
                    crate::clip::text(&ctx, lines.join("\n"), "tags copied");
                    Msg::Copied(lines)
                }
                Err(e) => Msg::Notice(format!("could not copy the tags: {e}")),
            };
            let _ = tx.send(said);
            ctx.request_repaint();
        });
    }

    /// Copy the picture of the one file chosen, or the whole of one that
    /// moves; with none chosen, of the one under the pointer.
    fn copy_image(&self, take: crate::clip::Take, ctx: &Context) {
        if self.in_deleted() {
            crate::clip::refuse(ctx, "nothing to copy: these files were deleted for good");
            return;
        }
        let id = match self.selected.len() {
            0 => self.over,
            1 => self.selected.iter().next().copied(),
            _ => {
                crate::clip::refuse(ctx, "choose one image: the clipboard holds one at a time");
                return;
            }
        };
        match id.and_then(|id| self.files.iter().find(|f| f.id == id)) {
            Some(file) => crate::clip::file(ctx, &self.client, file, take, None),
            None => crate::clip::refuse(ctx, "point at an image, or choose one, to copy it"),
        }
    }

    /// The files to move, as the server wants them: newest first.
    fn newest_first(&self) -> Vec<u32> {
        let mut ids = self.chosen();
        if !self.descending {
            ids.reverse();
        }
        ids
    }

    /// Move what is chosen to the very top or bottom of this search,
    /// whatever of it is loaded.
    fn move_to_edge(&mut self, top: bool, ctx: &Context) {
        let ids = self.newest_first();
        if ids.is_empty() || !self.can_arrange() {
            return;
        }
        // the top of a newest-first list is the newest end
        let newest = top == self.descending;
        let mut request = self.request(0, ids.len() + 1);
        (request.ids_only, request.sort, request.descending) = (true, SortField::ImportTime, newest);
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let moving: HashSet<u32> = ids.iter().copied().collect();
            let result = client.search(&request).map_err(|e| e.to_string()).and_then(|found| match found.result.ids.into_iter().find(|id| !moving.contains(id)) {
                Some(anchor) => client.arrange(&ids, anchor, if newest { Place::Newer } else { Place::Older }).map(|_| ()).map_err(|e| e.to_string()),
                // everything the search matches is being moved: it is in place already
                None => Ok(()),
            });
            let _ = tx.send(Msg::Moved(result));
            ctx.request_repaint();
        });
    }

    /// Drop what is chosen beside `target`: before it as the page shows
    /// it, or after.
    fn move_beside(&mut self, target: u32, before: bool, ctx: &Context) {
        let ids = self.newest_first();
        if ids.is_empty() || self.selected.contains(&target) || !self.can_arrange() {
            return;
        }
        // before, in a newest-first list, is newer than the target
        let place = if before == self.descending { Place::Newer } else { Place::Older };
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Moved(client.arrange(&ids, target, place).map(|_| ()).map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }

    /// The right-click menu of the grid (`menuSections` of
    /// `SearchPage.tsx`) and the question before a deletion.
    fn menu(&mut self, ctx: &Context) {
        let n = self.selected.len();
        let any = n > 0;
        let (trash, arrange) = (self.in_trash(), self.can_arrange());
        let files = format!("{} file{}", commas(n as u64), if n == 1 { "" } else { "s" });
        let title = format!("{files} selected");
        if self.in_deleted() {
            let sections = [
                MenuSection { title: Some(&title), items: vec![MenuItem::new("download again").icon(&kit::icon::IMPORT).enabled(any), MenuItem::new("details, ratings, notes and urls\u{2026} (F2)").enabled(n == 1)] },
                MenuSection { title: Some("clipboard"), items: vec![MenuItem::new("copy sha256").enabled(n == 1), MenuItem::new("copy tags").enabled(any)] },
                MenuSection { title: Some("selection"), items: vec![MenuItem::new("select all (ctrl+A)"), MenuItem::new("clear selection (Esc)")] },
            ];
            match kit::context_menu(ctx, menu_id(), &sections) {
                Some((0, 0)) => self.download_again(ctx),
                Some((0, 1)) => self.open_details(ctx),
                Some((1, 0)) => {
                    if let Some(file) = self.files.iter().find(|f| self.selected.contains(&f.id)) {
                        crate::clip::text(ctx, file.sha256.clone(), "hash copied");
                    }
                }
                Some((1, 1)) => self.copy_tags(ctx),
                Some((2, 0)) => self.select_all(ctx),
                Some((2, 1)) => self.selected.clear(),
                _ => {}
            }
            return;
        }
        let delete = if trash {
            vec![MenuItem::new("delete permanently\u{2026} (Delete)").icon(&kit::icon::TRASH_CAN).danger().enabled(any), MenuItem::new("undelete (Insert)").enabled(any), MenuItem::new("remove as if never imported\u{2026}").danger().enabled(any)]
        } else {
            vec![MenuItem::new("send to trash\u{2026} (Delete)").icon(&kit::icon::TRASH_CAN).danger().enabled(any), MenuItem::new("remove as if never imported\u{2026}").danger().enabled(any)]
        };
        // a picture is copied whole, of a video its thumbnail or all of it
        let mut copies = self.files.iter().find(|f| n == 1 && self.selected.contains(&f.id)).map(|f| crate::clip::file_lines(f, false)).unwrap_or_default();
        let copyable = !copies.is_empty();
        if !copyable {
            copies.push((crate::clip::Take::Still, "copy image".to_string()));
        }
        for (take, label) in &mut copies {
            label.push_str(if *take == crate::clip::Take::Whole { " (ctrl+shift+C)" } else { " (ctrl+C)" });
        }
        let mut clipboard: Vec<MenuItem> = copies.iter().map(|(_, label)| MenuItem::new(label).enabled(copyable)).collect();
        clipboard.extend([MenuItem::new("copy sha256").enabled(n == 1), MenuItem::new("copy tags").enabled(any), MenuItem::new("paste tags\u{2026}").enabled(any)]);
        let sections = [
            MenuSection { title: Some(&title), items: vec![MenuItem::new("open in full view (Enter)").enabled(any), MenuItem::new("manage tags\u{2026} (F3)").enabled(any), MenuItem::new("details, ratings, notes and urls\u{2026} (F2)").enabled(n == 1)] },
            MenuSection { title: Some("inbox"), items: vec![MenuItem::new("archive (F7)").icon(&kit::icon::ARCHIVE_BOX).enabled(any), MenuItem::new("send back to inbox").icon(&kit::icon::INBOX_TRAY).enabled(any)] },
            MenuSection { title: Some("clipboard"), items: clipboard },
            MenuSection { title: Some("selection"), items: vec![MenuItem::new("select all (ctrl+A)"), MenuItem::new("clear selection (Esc)")] },
            MenuSection {
                // the web's title adds "stored in the library": too long for the menu here
                title: Some("arrange (import time order)"),
                items: vec![MenuItem::new("move to top").enabled(any && arrange), MenuItem::new("move to bottom").enabled(any && arrange), MenuItem::new(if self.arranging { "stop arranging" } else { "arrange by drag and drop" }).icon(&kit::icon::GRIP).enabled(arrange)],
            },
            MenuSection { title: Some("delete"), items: delete },
        ];
        match kit::context_menu(ctx, menu_id(), &sections) {
            Some((0, 0)) => self.open_chosen(),
            Some((0, 1)) => self.open_manage(ctx, false),
            Some((0, 2)) => self.open_details(ctx),
            Some((1, 0)) => self.act(Act::Archive, ctx),
            Some((1, 1)) => self.act(Act::Inbox, ctx),
            Some((2, at)) if at < copies.len() => self.copy_image(copies[at].0, ctx),
            Some((2, at)) if at == copies.len() => {
                if let Some(file) = self.files.iter().find(|f| self.selected.contains(&f.id)) {
                    crate::clip::text(ctx, file.sha256.clone(), "hash copied");
                }
            }
            Some((2, at)) if at == copies.len() + 1 => self.copy_tags(ctx),
            Some((2, _)) => self.open_manage(ctx, true),
            Some((3, 0)) => self.select_all(ctx),
            Some((3, 1)) => self.selected.clear(),
            Some((4, 0)) => self.move_to_edge(true, ctx),
            Some((4, 1)) => self.move_to_edge(false, ctx),
            Some((4, 2)) => self.arranging = !self.arranging,
            Some((5, 0)) => self.ask_delete(),
            Some((5, 1)) if trash => self.act(Act::Restore, ctx),
            Some((5, _)) => self.confirm = Some(Act::Discard),
            _ => {}
        }
        if let Some(act) = self.confirm {
            // the words of the web app's three questions
            let (head, body, yes) = match act {
                Act::Purge => (
                    format!("Delete {files} permanently?"),
                    "Deletes the files from disk and keeps a deletion record, so the same files are not imported again by accident. This cannot be undone.",
                    "Delete permanently",
                ),
                Act::Discard => (
                    format!("Remove {files} as if never imported?"),
                    "Deletes the files from disk from any domain and keeps no deletion record, so the same files would be imported again as new. Use this to clean up after a test; for normal deletion send files to the trash.",
                    "Remove",
                ),
                _ => (format!("Send {files} to the trash?"), "They stay in the trash until you delete them permanently, so this can be undone.", "Send to trash"),
            };
            let ((yes, no), dismissed) = kit::dialog(ctx, Id::unique("hyrust-search-confirm"), 480.0, &head, |ui| {
                kit::paragraph(ui, body);
                ui.horizontal(|ui| (ui.add(Button::new(yes).danger()).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
            });
            let yes = yes || kit::dialog_enter(ctx, Id::unique("hyrust-search-confirm"));
            if yes {
                self.act(act, ctx);
            }
            if yes || no || dismissed || n == 0 {
                self.confirm = None;
            }
        }
    }

    // --------------------------------------------------------- suggestions

    /// The entry's keys and the tags offered under it (`.suggestions
    /// .floating`), after the field `r` is drawn; `was_empty` is whether
    /// it held nothing before this frame's typing.
    fn suggest(&mut self, r: &egui::Response, was_empty: bool, ctx: &Context) {
        let t = tokens(ctx);
        let typed = self.entry.trim().to_string();
        let negative = typed.starts_with('-');
        let prefix = typed.strip_prefix('-').unwrap_or(&typed).to_string();
        if prefix != self.asked {
            self.asked = prefix.clone();
            self.highlight = 0;
            if prefix.is_empty() {
                self.hits.clear();
            } else if prefix.starts_with("system:") {
                self.hits = SYSTEM.iter().filter(|s| s.starts_with(&prefix)).map(|s| (s.to_string(), None)).collect();
            } else {
                // what is shown stays until the answer comes
                let (client, tx, wake, domain) = (self.client.clone(), self.tx.clone(), ctx.clone(), self.tag_domain.clone());
                std::thread::spawn(move || {
                    let hits = client.autocomplete_display(&prefix, domain.as_deref(), 20).unwrap_or_default().into_iter().map(|h| (h.tag, Some(h.count))).collect();
                    let _ = tx.send(Msg::Hits { prefix, hits });
                    wake.request_repaint();
                });
            }
        }
        let offer = |hit: &str| format!("{}{hit}", if negative { "-" } else { "" });
        let mut add = None;
        let focused = r.has_focus();
        if focused {
            // up and down belong to the list here: without this egui moves
            // the focus to the next widget with them
            ctx.memory_mut(|m| m.set_focus_lock_filter(r.id, egui::EventFilter { tab: false, horizontal_arrows: true, vertical_arrows: true, escape: false }));
            let (down, up, back, escape) = ctx.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::Backspace), i.key_pressed(egui::Key::Escape)));
            if down {
                self.highlight = (self.highlight + 1).min(self.hits.len().saturating_sub(1));
            }
            if up {
                self.highlight = self.highlight.saturating_sub(1);
            }
            if back && was_empty && !self.terms.is_empty() {
                self.remove_term(self.terms.len() - 1, ctx);
            }
            if escape {
                self.entry.clear();
                r.surrender_focus();
            }
        }
        if r.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
            // Enter takes the lit suggestion, or what was typed
            add = Some(self.hits.get(self.highlight).map_or(typed.clone(), |(hit, _)| offer(hit)));
        }
        // shown while typing, and while the pointer is on the list (a press
        // there takes the focus from the field before it is seen here)
        let on_list = self.offered.is_some_and(|rect| ctx.pointer_latest_pos().is_some_and(|p| rect.contains(p)));
        if self.hits.is_empty() || self.entry.trim().is_empty() || !(focused || on_list) {
            self.offered = None;
        } else {
            // rows: 13.5px medium, padding 5px 10px; the list: padding 6px, at most 340px
            let row_h = (BODY * text::NORMAL).round() + 10.0;
            // `r` is the text inside the field's pill: the list is as wide as
            // the pill (13px of padding each side) and 4px under it
            let width = r.rect.width() + 26.0;
            let height = (self.hits.len() as f32 * row_h).min(340.0 - 14.0) + 14.0;
            let at = pos2(r.rect.left() - 13.0, r.rect.center().y + kit::tokens::CONTROL_H / 2.0 + 4.0);
            let pressed = ctx.input(|i| i.pointer.primary_pressed());
            let moved = ctx.input(|i| i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::ArrowUp));
            let area = egui::Area::new(Id::unique("hyrust-search-offered")).order(egui::Order::Foreground).fixed_pos(at).show(ctx, |ui| {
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
                            if response.hovered() || i == self.highlight {
                                ui.painter().rect_filled(row, paint::corner(8.0), t.select_soft());
                            }
                            if i == self.highlight && moved {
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
                            let g = text::line(ui.ctx(), &offer(hit), BODY, 500.0, ink, text::NORMAL);
                            let at = pos2(row.left() + 10.0, row.center().y - g.size().y / 2.0);
                            let width = g.size().x;
                            ui.painter().with_clip_rect(Rect::from_min_max(row.min, pos2(right, row.bottom()))).galley(at, g, ink);
                            if negative {
                                // .neg: struck through
                                ui.painter().hline(at.x..=(at.x + width).min(right), row.center().y + 1.0, egui::Stroke::new(1.0, ink));
                            }
                            // taken on the press, as the web's does (onMouseDown)
                            if pressed && response.hovered() {
                                add = Some(offer(hit));
                            }
                        }
                    });
                });
                rect
            });
            self.offered = Some(area.inner);
        }
        if let Some(term) = add {
            self.entry.clear();
            self.add_term(&term, ctx);
            r.request_focus();
        }
    }

    // --------------------------------------------------------------- terms

    fn add_term(&mut self, term: &str, ctx: &Context) {
        let term = term.trim();
        if term.is_empty() || self.terms.iter().any(|t| t == term) {
            return;
        }
        self.terms.push(term.to_string());
        self.search(ctx);
    }

    fn remove_term(&mut self, at: usize, ctx: &Context) {
        if at < self.terms.len() {
            self.terms.remove(at);
            self.chosen_term = None;
            self.search(ctx);
        }
    }

    // ------------------------------------------------------------- drawing

    /// The page, in the space it is given (`.search-page`: padding
    /// 6px 24px 8px, its two columns 14px down, 16px apart).
    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        self.poll(ui.ctx());
        self.refresh_when_due(&ui.ctx().clone());
        // stream mode changed: blurred copies are made again at the new
        // strength, and the files are asked for again when what is hidden changed
        let seen = crate::stream::Scope::Files.epochs();
        if seen != self.stream_seen {
            if seen.1 != self.stream_seen.1 {
                self.thumbs.clear();
            }
            let again = seen.0 != self.stream_seen.0;
            self.stream_seen = seen;
            if again {
                let ctx = ui.ctx().clone();
                self.reload(&ctx);
            }
        }
        self.keys(ui.ctx());
        let inner = Rect::from_min_max(space.min + vec2(24.0, 20.0), space.max - vec2(24.0, 8.0));
        // 420 wide; narrower in a narrow window, and gone in a very narrow one
        let side_w = if inner.width() >= 900.0 {
            420.0
        } else if inner.width() >= 620.0 {
            280.0
        } else {
            0.0
        };
        let content = if side_w > 0.0 {
            let side = Rect::from_min_max(inner.min, pos2(inner.left() + side_w, inner.bottom()));
            ui.scope_builder(UiBuilder::new().max_rect(side), |ui| self.sidebar(ui));
            Rect::from_min_max(pos2(side.right() + 16.0, inner.top()), inner.max)
        } else {
            inner
        };
        let content = if self.in_deleted() && self.viewer.is_none() { self.deleted_bar(ui, content) } else { content };
        if self.viewer.is_some() {
            self.view(ui, content);
        } else {
            self.content(ui, content);
        }
        self.menu(ui.ctx());
        self.dialogs(ui.ctx());
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let t = tokens(ui.ctx());
        let ctx = ui.ctx().clone();
        let bottom = ui.max_rect().bottom();
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        // `.search-panel.collapsed`: only the entry and the button that
        // opens the rest again
        let folded = FOLDED.load(std::sync::atomic::Ordering::Relaxed);
        if folded {
            kit::card(ui, 8.0, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let n = self.terms.len();
                    let hint = match (n, self.scope) {
                        (0, InboxScope::All) => "search tags: everything".to_string(),
                        (0, InboxScope::Inbox) => "search tags: the inbox".to_string(),
                        (0, InboxScope::Archive) => "search tags: the archive".to_string(),
                        _ => format!("add a tag: {} {} (backspace removes the last)", commas(n as u64), if n == 1 { "predicate" } else { "predicates" }),
                    };
                    let was_empty = self.entry.is_empty();
                    let r = Field::new(&mut self.entry).hint(&hint).width((ui.available_width() - 38.0).max(80.0)).show(ui);
                    self.suggest(&r, was_empty, &ctx);
                    let open = ui.add(Button::new("").small().width(30.0).icon(&CHEVRON_DOWN));
                    kit::tooltip(ui, &open, "show the search and sort controls");
                    if open.clicked() {
                        FOLDED.store(false, std::sync::atomic::Ordering::Relaxed);
                    }
                });
            });
        }
        // .search-panel: a card with no padding but 14px at its bottom,
        // 10px between its parts
        if !folded {
        kit::card(ui, 0.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            // .section-head: 14px bold, padding 12px 16px 8px
            egui::Frame::NONE.inner_margin(egui::Margin { left: 16, right: 12, top: 9, bottom: 5 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    kit::say(ui, "search", 14.0, BOLD, t.text);
                    // .section-head-actions
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        // up: it folds the controls up, as the folded box's down arrow opens them
                        let fold = ui.add(Button::new("").small().width(30.0).icon(&kit::icon::CHEVRON_UP));
                        kit::tooltip(ui, &fold, "hide the search and sort controls: more room for the tag list");
                        if fold.clicked() {
                            FOLDED.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    });
                });
            });
            // .predicates: 104px high
            let mut remove = None;
            kit::listbox(ui, "predicates", 92.0, |ui| {
                ui.set_min_height(92.0);
                for (i, term) in self.terms.iter().enumerate() {
                    let negative = term.starts_with('-');
                    let row = kit::tag_row(ui, term, None, self.chosen_term == Some(i), true, negative);
                    if row.remove || row.response.double_clicked() {
                        remove = Some(i);
                    } else if row.response.clicked() {
                        self.chosen_term = Some(i);
                    }
                }
                if self.terms.is_empty() {
                    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(10, 3)).show(ui, |ui| {
                        let what = match self.scope {
                            InboxScope::All => "everything",
                            InboxScope::Inbox => "the inbox",
                            InboxScope::Archive => "the archive",
                        };
                        kit::say(ui, &format!("no predicates: {what} in {}", self.file_domain.as_deref().unwrap_or("my files")), BODY, REGULAR, t.muted);
                    });
                }
            });
            if remove.is_none()
                && let Some(at) = self.chosen_term
                && !ctx.text_edit_focused()
                && ctx.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace))
            {
                remove = Some(at);
            }
            if let Some(at) = remove {
                self.remove_term(at, &ctx);
            }
            // .entry: padding 0 8px 8px
            egui::Frame::NONE.inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 8 }).show(ui, |ui| {
                let was_empty = self.entry.is_empty();
                let r = Field::new(&mut self.entry).hint("type a tag, -tag, namespace:*, or system:\u{2026}").show(ui);
                self.suggest(&r, was_empty, &ctx);
            });
            // the section's line: 4px under the entry, then 4px and the gap
            ui.add_space(4.0);
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter().rect_filled(line, 0.0, t.line);
            ui.add_space(14.0);
            // .sort-row: padding 0 16px, 8px apart, the two sharing the width
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(16, 0)).show(ui, |ui| {
                let each = ((ui.available_width() - 8.0) / 2.0).floor();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let deleted = self.in_deleted();
                    let names: Vec<&str> = SORTS.iter().map(|s| if deleted && s.0 == SortField::ImportTime { "time deleted" } else { s.1 }).collect();
                    let changed = ui.allocate_ui(vec2(each, 0.0), |ui| kit::labelled(ui, "sort by", |ui| kit::select(ui, "sort", &mut self.sort, &names, each))).inner;
                    let order = SORTS[self.sort].2[usize::from(!self.descending)];
                    let half = ((each - 8.0) / 2.0).floor();
                    let (flipped, arrange) = ui
                        .with_layout(egui::Layout::left_to_right(egui::Align::Max), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let flip = ui.add(Button::new(order).width(half));
                            kit::tooltip(ui, &flip, "toggle order");
                            let flipped = flip.clicked();
                            let can = self.can_arrange();
                            let r = ui.add(Button::new("arrange").icon(&kit::icon::GRIP).width(half).on(self.arranging && can).enabled(can));
                            let why = if !can {
                                "arranging needs the import time sort: it moves files in the library's import order"
                            } else if self.arranging {
                                "arranging: drag thumbnails into order (click to stop). Moves are stored in the library, so every viewer shows the new order"
                            } else {
                                "arrange: drag thumbnails into order. Moves are stored in the library, so every viewer shows the new order"
                            };
                            kit::tooltip(ui, &r, why);
                            (flipped, r.clicked())
                        })
                        .inner;
                    if arrange {
                        self.arranging = !self.arranging;
                    }
                    if changed {
                        self.seed = (SORTS[self.sort].0 == SortField::Random).then(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64));
                    }
                    if flipped {
                        self.descending = !self.descending;
                    }
                    if changed || flipped {
                        self.search(&ctx);
                    }
                });
                // .row: the file domain and the tag domain, sharing the width
                ui.add_space(8.0);
                let files: Vec<String> = self.services.iter().filter(|s| s.kind == "LocalFiles" || s.kind == "Trash").map(|s| s.name.clone()).collect();
                let mut files = if files.is_empty() { vec!["my files".to_string()] } else { files };
                files.push(DELETED.to_string());
                let mut tags = vec!["all known tags".to_string()];
                tags.extend(self.services.iter().filter(|s| s.kind == "LocalTags" || s.kind == "TagRepository").map(|s| s.name.clone()));
                let mut file_at = self.file_domain.as_ref().and_then(|d| files.iter().position(|n| n == d)).or_else(|| files.iter().position(|n| n == "my files")).unwrap_or(0);
                let mut tag_at = self.tag_domain.as_ref().and_then(|d| tags.iter().position(|n| n == d)).unwrap_or(0);
                let mut changed = false;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let names: Vec<&str> = files.iter().map(|n| if n == DELETED { "deleted for good" } else { n.as_str() }).collect();
                    changed |= ui.allocate_ui(vec2(each, 0.0), |ui| kit::labelled(ui, "file domain", |ui| kit::select(ui, "file-domain", &mut file_at, &names, each))).inner;
                    let names: Vec<&str> = tags.iter().map(String::as_str).collect();
                    changed |= ui.allocate_ui(vec2(each, 0.0), |ui| kit::labelled(ui, "tag domain", |ui| kit::select(ui, "tag-domain", &mut tag_at, &names, each))).inner;
                });
                if changed {
                    self.file_domain = Some(files[file_at].clone()).filter(|name| name != "my files");
                    self.tag_domain = (tag_at > 0).then(|| tags[tag_at].clone());
                    self.search(&ctx);
                }
            });
            ui.add_space(14.0);
        });
        }
        // the page of deleted files has no tag list and no preview box
        if self.in_deleted() {
            return;
        }
        ui.add_space(16.0);
        // the page's tags take the rest of the column, but for the preview
        // box under them (where the column is tall enough for both)
        let left = bottom - ui.cursor().top();
        let preview_h = if left >= 430.0 { (left * 0.36).clamp(190.0, 320.0).round() } else { 0.0 };
        // the tags card's own margins and heading are measured, not
        // counted: what the column ended short of (or past) its foot last
        // time is given to (or taken from) the list, so the column's foot
        // lies level with the gallery's
        let slack_id = Id::unique("search-side-slack");
        let slack = ui.data(|d| d.get_temp::<f32>(slack_id)).unwrap_or(0.0);
        let room = (left - if preview_h > 0.0 { preview_h + 16.0 } else { 0.0 } - 62.0 + slack).max(60.0);
        self.tag_list(ui, room, &ctx);
        if preview_h > 0.0 {
            ui.add_space(16.0);
            self.preview_box(ui, preview_h);
        }
        let off = bottom - ui.min_rect().bottom();
        if off.abs() > 0.5 && room > 60.0 {
            ui.data_mut(|d| d.insert_temp(slack_id, (slack + off).clamp(-300.0, 300.0)));
            ui.ctx().request_repaint();
        }
    }

    /// `TagListPanel`: the tags of the files picked, or of the page's
    /// first files when none is; in the web's three orders, filtered. A
    /// click adds a tag to the search, a double click opens it in a new
    /// page, "\u{2212}" leaves it out, a right click has the rest.
    fn tag_list(&mut self, ui: &mut Ui, room: f32, ctx: &Context) {
        let t = tokens(ui.ctx());
        // the picked files' tags, asked for when the selection changes
        let mut picked: Vec<u32> = self.selected.iter().copied().collect();
        picked.sort_unstable();
        if picked != self.picked_asked {
            self.picked_asked = picked.clone();
            if picked.is_empty() {
                self.picked_tags = None;
                self.tag_gen += 1;
            } else {
                let (client, tx, wake, domain) = (self.client.clone(), self.tx.clone(), ctx.clone(), self.tag_domain.clone());
                let ids = picked.clone();
                std::thread::spawn(move || {
                    let tags = client.tags_summary(&TagsSummaryBody { ids: ids.clone(), service: domain, limit: Some(2000), display: true }).unwrap_or_default();
                    let _ = tx.send(Msg::PickedTags { ids, tags });
                    wake.request_repaint();
                });
            }
        }
        let loading = !picked.is_empty() && self.picked_tags.as_ref().is_none_or(|(ids, _)| *ids != picked);
        let scope = if picked.is_empty() { "page".to_string() } else { format!("{} selected", commas(picked.len() as u64)) };
        let filter = self.tag_filter.trim().to_lowercase();
        if self.tag_rows.0 != self.tag_gen || self.tag_rows.1 != self.tag_sort || self.tag_rows.2 != filter {
            let source = if picked.is_empty() { &self.tags } else { self.picked_tags.as_ref().map_or(&self.tags, |(_, tags)| tags) };
            let mut rows: Vec<TagCount> = source.iter().filter(|t| filter.is_empty() || t.tag.contains(&filter)).cloned().collect();
            match self.tag_sort {
                0 => rows.sort_by(|a, b| tag_order_default(&a.tag, &b.tag)),
                2 => rows.sort_by(|a, b| tag_order_name(&a.tag, &b.tag)),
                _ => {}
            }
            self.tag_rows = (self.tag_gen, self.tag_sort, filter, rows);
        }
        let (mut include, mut exclude, mut open, mut menu) = (None, None, None, None);
        let title = format!("tags \u{b7} {scope}");
        let (mut sort, mut typed) = (self.tag_sort, self.tag_filter.clone());
        kit::section(
            ui,
            &title,
            |ui| {
                // .head-tools: the order and the filter
                ui.spacing_mut().item_spacing.x = 6.0;
                Field::new(&mut typed).hint("filter").width(84.0).show(ui);
                kit::segmented(ui, "tag-sort", &mut sort, &["default", "count", "a-z"]);
            },
            |ui| {
                let rows = &self.tag_rows.3;
                let height = kit::tag_row_height();
                if rows.is_empty() {
                    kit::listbox(ui, "page-tags", room, |ui| {
                        ui.set_min_height(room);
                        let words = if self.files.is_empty() && picked.is_empty() {
                            "nothing selected"
                        } else if loading {
                            "loading\u{2026}"
                        } else {
                            "no tags"
                        };
                        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(10, 3)).show(ui, |ui| kit::say(ui, words, BODY, REGULAR, t.muted));
                    });
                    return;
                }
                kit::listbox_rows(ui, "page-tags", room, height, rows.len(), |ui, range| {
                    for tag in &rows[range] {
                        let row = kit::tag_row_marked(ui, &tag.tag, Some(&format!("({})", commas(tag.count))), false, Some("\u{2212}"), false);
                        if row.remove {
                            exclude = Some(tag.tag.clone());
                        } else if row.response.double_clicked() {
                            open = Some(tag.tag.clone());
                        } else if row.response.clicked() {
                            include = Some(tag.tag.clone());
                        }
                        if row.response.secondary_clicked() {
                            menu = row.response.interact_pointer_pos().map(|at| (tag.tag.clone(), at));
                        }
                        kit::tooltip(ui, &row.response, "click: add to search \u{b7} double-click: open in new page \u{b7} right-click: more");
                    }
                });
            },
        );
        (self.tag_sort, self.tag_filter) = (sort, typed);
        if let Some(tag) = include {
            self.add_term(&tag, ctx);
        }
        if let Some(tag) = exclude {
            self.add_term(&format!("-{tag}"), ctx);
        }
        if let Some(tag) = open {
            self.open_tag = Some(tag);
        }
        if let Some((tag, at)) = menu {
            self.tag_menu = Some(tag);
            kit::open_menu(ctx, Id::unique("search-tag-menu"), at);
        }
        self.tag_menu_ui(ctx);
    }

    /// The tag list's right-click menu (`menuSections`).
    fn tag_menu_ui(&mut self, ctx: &Context) {
        let Some(tag) = self.tag_menu.clone() else { return };
        let (namespace, bare) = match tag.split_once(':') {
            Some((ns, bare)) if !ns.is_empty() => (Some(ns.to_string()), bare.to_string()),
            _ => (None, tag.clone()),
        };
        let every = namespace.as_ref().map(|ns| format!("every \u{201c}{ns}:\u{201d} tag")).unwrap_or_default();
        let anywhere = format!("\u{201c}{bare}\u{201d} in any namespace");
        let all = format!("copy all {} tags listed", commas(self.tag_rows.3.len() as u64));
        let mut opens = vec![kit::MenuItem::new("this tag")];
        let mut copies = vec![kit::MenuItem::new("copy tag")];
        if namespace.is_some() {
            opens.extend([kit::MenuItem::new(&every), kit::MenuItem::new(&anywhere)]);
            copies.push(kit::MenuItem::new("copy tag without its namespace"));
        }
        copies.extend([kit::MenuItem::new(&all), kit::MenuItem::new("copy all listed, with counts")]);
        let sections = [
            kit::MenuSection { title: Some(&tag), items: vec![kit::MenuItem::new("add to this search"), kit::MenuItem::new("exclude from this search"), kit::MenuItem::new("search only this tag here")] },
            kit::MenuSection { title: Some("open in a new page"), items: opens },
            kit::MenuSection { title: Some("copy"), items: copies },
        ];
        let picked = kit::context_menu(ctx, Id::unique("search-tag-menu"), &sections);
        let ns = namespace.is_some();
        match picked {
            Some((0, 0)) => self.add_term(&tag, ctx),
            Some((0, 1)) => self.add_term(&format!("-{tag}"), ctx),
            Some((0, _)) => {
                self.terms = vec![tag.clone()];
                self.chosen_term = None;
                self.search(ctx);
            }
            Some((1, 0)) => self.open_tag = Some(tag.clone()),
            Some((1, 1)) => self.open_tag = namespace.map(|ns| format!("{ns}:*")),
            Some((1, _)) => self.open_tag = Some(format!("*:{bare}")),
            Some((2, 0)) => crate::clip::text(ctx, tag.clone(), "tag copied"),
            Some((2, 1)) if ns => crate::clip::text(ctx, bare, "tag copied"),
            Some((2, i)) if i == 1 + usize::from(ns) => crate::clip::text(ctx, self.tag_rows.3.iter().map(|t| t.tag.clone()).collect::<Vec<_>>().join("\n"), "tags copied"),
            Some((2, _)) => crate::clip::text(ctx, self.tag_rows.3.iter().map(|t| format!("{} ({})", t.tag, t.count)).collect::<Vec<_>>().join("\n"), "tags copied"),
            _ => {}
        }
        if picked.is_some() || !kit::menu_open(ctx, Id::unique("search-tag-menu")) {
            self.tag_menu = None;
        }
    }

    /// `PreviewPanel`: the file last picked, scaled to fit, playing if it
    /// is a video; a double click opens it.
    fn preview_box(&mut self, ui: &mut Ui, height: f32) {
        let t = tokens(ui.ctx());
        let ctx = ui.ctx().clone();
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
        let painter = ui.painter().clone();
        painter.add(paint::shadow_shape(rect, RADIUS, t.shadow[1]));
        painter.add(paint::shadow_shape(rect, RADIUS, t.shadow[0]));
        painter.rect(rect, paint::corner(RADIUS), t.card, egui::Stroke::new(1.0, t.line), egui::StrokeKind::Inside);
        // the one picked last, if it is still picked; else the only one picked
        let focus = self.anchor.filter(|id| self.selected.contains(id)).or_else(|| (self.selected.len() == 1).then(|| self.selected.iter().next().copied()).flatten());
        let Some((index, file)) = focus.and_then(|id| self.files.iter().enumerate().find(|(_, f)| f.id == id)).map(|(i, f)| (i, f.clone())) else {
            self.preview = None;
            let g = text::line(&ctx, "select a file to preview it", BODY, REGULAR, t.muted, text::NORMAL);
            painter.galley(rect.center() - g.size() / 2.0, g, t.muted);
            return;
        };
        let blurred = crate::stream::Scope::Files.blurred(file.id);
        if self.preview.as_ref().is_none_or(|p| p.id != file.id) {
            #[cfg_attr(not(feature = "video"), allow(unused_mut))]
            let mut preview = Preview {
                id: file.id,
                big: None,
                #[cfg(feature = "video")]
                player: None,
            };
            let video = file.mime.starts_with("video/") && cfg!(feature = "video");
            if blurred || self.in_deleted() {
                // only its veiled thumbnail is ever shown; or it has none
            } else if video {
                #[cfg(feature = "video")]
                {
                let name = format!("{}.{}", file.sha256, file.extension);
                let k = ctx.pixels_per_point();
                preview.player = Some(Box::new(crate::video::Player::open(self.client.clone(), file.id, file.size, name, None, [(rect.width() * k) as u32, (rect.height() * k) as u32], &ctx).silent()));
                }
            } else if file.mime.starts_with("image/") {
                let (client, tx, wake, id) = (self.client.clone(), self.tx.clone(), ctx.clone(), file.id);
                std::thread::spawn(move || {
                    let mut bytes = Vec::new();
                    let image = client.content(id, &mut bytes).ok().and_then(|_| crate::viewer::decode_full(&bytes, PREVIEW_MOST).ok()).and_then(|mut frames| (!frames.is_empty()).then(|| frames.remove(0).0));
                    let _ = tx.send(Msg::Preview { id, image });
                    wake.request_repaint();
                });
            }
            self.preview = Some(preview);
        }
        // `.preview-caption`: one line under the picture
        let bar = 32.0;
        let media = Rect::from_min_max(rect.min + vec2(1.0, 1.0), pos2(rect.right() - 1.0, rect.bottom() - bar));
        let round = egui::CornerRadius { nw: (RADIUS - 1.0) as u8, ne: (RADIUS - 1.0) as u8, sw: 0, se: 0 };
        painter.rect_filled(media, round, t.card_soft);
        painter.hline(media.x_range(), media.bottom(), egui::Stroke::new(1.0, t.line));
        let thumb = match self.thumbs.get(&file.id) {
            Some(Thumb::Ready(texture, veil)) => Some(if blurred { veil.clone() } else { texture.clone() }),
            _ => None,
        };
        if thumb.is_none() && !self.in_deleted() {
            self.want(&[file.id], &ctx);
        }
        let shown = match self.preview.as_mut() {
            Some(p) if !blurred => {
                #[cfg(feature = "video")]
                let playing = p.player.as_mut().and_then(|player| player.texture(&ctx).cloned());
                #[cfg(not(feature = "video"))]
                let playing: Option<egui::TextureHandle> = None;
                playing.or_else(|| p.big.clone()).or(thumb)
            }
            _ => thumb,
        };
        // a right click copies it, as in the grid
        #[cfg(feature = "video")]
        let player = self.preview.as_ref().and_then(|p| p.player.as_ref());
        #[cfg(feature = "video")]
        let plays = player.is_some();
        #[cfg(not(feature = "video"))]
        let plays = false;
        let lines = if self.in_deleted() { Vec::new() } else { crate::clip::file_lines(&file, plays) };
        if let Some(take) = crate::clip::menu(&response, Id::unique("hyrust-preview-copy"), &lines) {
            #[cfg(feature = "video")]
            let frame = player.and_then(|p| p.frame()).map(crate::clip::Frame::Pixels);
            #[cfg(not(feature = "video"))]
            let frame = None;
            crate::clip::file(&ctx, &self.client, &file, take, frame);
        }
        // inset so the picture never reaches the card's rounded corners
        let inner = media.shrink(10.0);
        match shown {
            Some(texture) => {
                let pixels = texture.resolution_vec2();
                if pixels.x > 0.0 && pixels.y > 0.0 {
                    let scale = (inner.width() / pixels.x).min(inner.height() / pixels.y);
                    let fit = Rect::from_center_size(inner.center(), pixels * scale);
                    painter.image(texture.id(), fit, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
                }
            }
            None => {
                let g = text::line(&ctx, &file.mime_name, BODY, REGULAR, t.muted, text::NORMAL);
                painter.galley(inner.center() - g.size() / 2.0, g, t.muted);
            }
        }
        let mut words = file.mime_name.clone();
        if let (Some(w), Some(h)) = (file.width, file.height) {
            words.push_str(&format!(" \u{b7} {w}\u{d7}{h}"));
        }
        words.push_str(&format!(" \u{b7} {}", size_words(file.size)));
        if !file.creators.is_empty() {
            words.push_str(&format!(" \u{b7} {}", file.creators.join(", ")));
        }
        let g = text::line(&ctx, &words, 12.0, REGULAR, t.muted, text::NORMAL);
        let line = Rect::from_min_max(pos2(rect.left() + 16.0, media.bottom()), pos2(rect.right() - 16.0, rect.bottom()));
        painter.with_clip_rect(line).galley(pos2(line.left(), line.center().y - g.size().y / 2.0), g, t.muted);
        kit::tooltip(ui, &response, "double-click to open");
        if response.double_clicked() {
            self.open(index);
        }
    }

    /// `.content`: the card holding the grid (`.grid`: padding 12px 4px).
    fn content(&mut self, ui: &mut Ui, rect: Rect) {
        let t = tokens(ui.ctx());
        let ctx = ui.ctx().clone();
        let painter = ui.painter().clone();
        painter.add(paint::shadow_shape(rect, RADIUS, t.shadow[1]));
        painter.add(paint::shadow_shape(rect, RADIUS, t.shadow[0]));
        painter.rect(rect, paint::corner(RADIUS), t.card, egui::Stroke::new(1.0, t.line), egui::StrokeKind::Inside);
        // two points in from the card's edge, and its border drawn again over
        // the grid afterwards: on a scaled display a clip a point in lands
        // between pixels and thumbnails painted over the border line
        // (six points at the top and the bottom: there the card's rounded
        // corner has come in as far as the grid's side, so no thumbnail's
        // corner shows outside it)
        let inside = rect.shrink2(vec2(5.0, 6.0));
        ui.scope_builder(UiBuilder::new().max_rect(inside), |ui| {
            ui.set_clip_rect(inside.intersect(ui.clip_rect()));
            // what scrolls out fades into the card, not into the page behind it
            let ui = &mut ui.new_child(UiBuilder::new().ui_stack_info(egui::UiStackInfo::new(egui::UiKind::Frame).with_frame(egui::Frame::NONE.fill(t.card))));
            if let Some(e) = &self.error {
                kit::connect::error(ui, &format!("search failed: {e}"));
                return;
            }
            if self.files.is_empty() {
                kit::empty(ui, if self.loading { "searching\u{2026}" } else if self.in_deleted() && self.terms.is_empty() { "nothing has been deleted for good" } else { "no files match" });
                return;
            }
            // as the grid works it out: columns of at least 200, 8px apart
            let width = ui.available_width();
            let across = (((width - GAP) / (MIN_CELL + GAP)).floor() as usize).max(1);
            let cell = ((width - GAP * (across + 1) as f32) / across as f32).floor();
            let rows = self.files.len().div_ceil(across);
            let mut wanted = Vec::new();
            let mut pressed = None;
            let mut menu = None;
            let mut open = None;
            let mut near_end = false;
            let mut on_cell = false;
            let mut over = None;
            // arranging by drag and drop
            let arranging = self.arranging && self.can_arrange();
            let deleted = self.in_deleted();
            let pointer = ui.ctx().pointer_interact_pos();
            let released = ui.input(|i| i.pointer.any_released());
            let mut began = None;
            let mut dropped = None;
            if !arranging || !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
                self.dragging = None;
            }
            let dragging = self.dragging;
            ui.spacing_mut().item_spacing = vec2(GAP, GAP);
            egui::ScrollArea::vertical().id_salt(self.grid_id).auto_shrink(false).show_rows(ui, cell, rows, |ui, range| {
                near_end = range.end + 2 >= rows;
                if range.start == 0 {
                    ui.add_space(12.0 - GAP);
                }
                for row in range {
                    ui.horizontal(|ui| {
                        ui.add_space(0.0);
                        for (index, file) in self.files.iter().enumerate().skip(row * across).take(across) {
                            let picture = match self.thumbs.get(&file.id) {
                                Some(Thumb::Ready(t, veil)) => Some((if crate::stream::Scope::Files.blurred(file.id) { veil.id() } else { t.id() }, t.resolution_vec2())),
                                Some(Thumb::Missing) => None,
                                None => {
                                    if file.has_thumbnail && !deleted {
                                        wanted.push(file.id);
                                    }
                                    None
                                }
                            };
                            // deleted, there is no picture: what it was
                            let note = deleted.then(|| match (file.width, file.height) {
                                (Some(w), Some(h)) => format!("{}\n{w}\u{d7}{h}\n{}", file.mime_name, size_words(file.size)),
                                _ => format!("{}\n{}", file.mime_name, size_words(file.size)),
                            });
                            let length = file.duration_ms.filter(|ms| *ms > 0).map(|ms| format!("{}:{:02}", ms / 60_000, ms / 1000 % 60));
                            let shown = Cell { picture, inbox: file.inbox, selected: self.selected.contains(&file.id), banner: file.creators.first().map(String::as_str), duration: length.as_deref(), crop: false, note: note.as_deref() };
                            let r = kit::thumb_cell(ui, Vec2::splat(cell), shown);
                            on_cell |= r.hovered();
                            if r.hovered() {
                                over = Some(file.id);
                            }
                            // the web's `title`: what it is, then who made it
                            let mut about = format!("{} \u{b7} {}\u{d7}{} \u{b7} {}", file.mime_name, file.width.map_or("?".to_string(), |w| w.to_string()), file.height.map_or("?".to_string(), |h| h.to_string()), size_words(file.size));
                            if !file.creators.is_empty() {
                                about.push_str(&format!("\n{}", file.creators.join(", ")));
                            }
                            if !arranging {
                                kit::tooltip(ui, &r, &about);
                            }
                            if r.clicked() {
                                pressed = Some(file.id);
                            }
                            if r.double_clicked() {
                                open = Some(index);
                            }
                            if arranging {
                                if ui.interact(r.rect, r.id.with("arrange"), egui::Sense::drag()).drag_started() {
                                    began = Some(file.id);
                                }
                                // the side of this thumbnail the pointer is over is where the drop goes
                                if dragging.is_some()
                                    && !self.selected.contains(&file.id)
                                    && let Some(p) = pointer.filter(|p| r.rect.expand(GAP / 2.0).contains(*p))
                                {
                                    let before = p.x < r.rect.center().x;
                                    // just inside the thumbnail's edge: the grid's clip ends at the first column's
                                    let x = if before { r.rect.left() + 1.5 } else { r.rect.right() - 1.5 };
                                    ui.painter().vline(x, r.rect.y_range(), egui::Stroke::new(3.0, t.accent));
                                    if released {
                                        dropped = Some((file.id, before));
                                    }
                                }
                            }
                            if r.secondary_clicked() {
                                menu = Some((file.id, r.interact_pointer_pos().unwrap_or(r.rect.center())));
                            }
                        }
                    });
                }
            });
            self.over = over;
            // a press between the thumbnails (not on one, not with Ctrl or
            // Shift) lets the choice go; only one on the grid itself, not on
            // a menu or a dialog drawn over it (a press on the right-click
            // menu's "manage tags" or "delete permanently" once let the
            // choice go too, so they acted on nothing)
            if pressed.is_none()
                && !on_cell
                && ui.input(|i| i.pointer.primary_clicked() && !i.modifiers.command && !i.modifiers.shift)
                && ui.rect_contains_pointer(ui.clip_rect())
            {
                self.selected.clear();
            }
            if let Some(id) = pressed {
                // Shift reaches from the last plain press to this one; Ctrl
                // adds to or takes from what is chosen; a plain press chooses one
                let (shift, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
                let place = |id: u32| self.files.iter().position(|f| f.id == id);
                match (shift, self.anchor.and_then(place), place(id)) {
                    (true, Some(a), Some(b)) => {
                        let reach = self.files[a.min(b)..=a.max(b)].iter().map(|f| f.id);
                        if ctrl {
                            self.selected.extend(reach);
                        } else {
                            self.selected = reach.collect();
                        }
                    }
                    _ if ctrl => {
                        if !self.selected.remove(&id) {
                            self.selected.insert(id);
                        }
                    }
                    _ => self.selected = HashSet::from([id]),
                }
                if !shift {
                    self.anchor = Some(id);
                }
            }
            // arranging: what is chosen is dropped beside the thumbnail the drag ends on
            if let Some((target, before)) = dropped {
                self.move_beside(target, before, &ctx);
            }
            if let Some((id, at)) = menu {
                // the menu is about what is chosen: a file outside it becomes the choice
                if !self.selected.contains(&id) {
                    self.selected = HashSet::from([id]);
                }
                kit::open_menu(&ctx, menu_id(), at);
            }
            if let Some(index) = open {
                self.open(index);
            }
            if let Some(id) = began {
                // a drag that begins on a file outside the choice moves that file
                if !self.selected.contains(&id) {
                    self.selected = HashSet::from([id]);
                }
                self.dragging = Some(id);
            }
            if released {
                self.dragging = None;
            }
            if !self.files.is_empty() && wanted.is_empty() {
                crate::bench::mark("grid-ready");
            }
            self.want(&wanted, &ctx);
            if near_end && !self.loading && (self.files.len() as u64) < self.total {
                self.fetch(self.fetched, &ctx);
            }
        });
        painter.rect_stroke(rect, paint::corner(RADIUS), egui::Stroke::new(1.0, t.line), egui::StrokeKind::Inside);
    }
}

/// `formatSize` of the web app: a size in the unit that suits it.
pub fn size_words(bytes: u64) -> String {
    let n = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", n / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", n / 1024.0 / 1024.0)
    } else {
        format!("{:.2} GB", n / 1024.0 / 1024.0 / 1024.0)
    }
}

fn menu_id() -> Id {
    Id::unique("hyrust-search-menu")
}

pub fn decode(bytes: &[u8]) -> Option<egui::ColorImage> {
    let picture = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, picture.as_raw()))
}

/// A count with commas between the thousands.
pub fn commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// A tag's namespace (`namespaceOf`): before its first colon, if any.
fn namespace_of(tag: &str) -> &str {
    match tag.find(':') {
        Some(at) if at > 0 => &tag[..at],
        _ => "",
    }
}

/// `namespaceRank`: who made it, who is in it, what it is from, what they
/// are, other namespaces, plain tags, then the file's own and its source.
fn namespace_rank(ns: &str) -> u8 {
    match ns {
        "creator" | "artist" => 0,
        "character" => 1,
        "series" | "copyright" | "fandom" => 2,
        "species" => 3,
        "" => 5,
        "meta" | "media" => 6,
        "source" => 7,
        _ => 4,
    }
}

/// `compareTagsDefault`: by namespace rank, then namespace, then the tag
/// (numbers by their value, case aside).
fn tag_order_default(a: &str, b: &str) -> std::cmp::Ordering {
    let (na, nb) = (namespace_of(a), namespace_of(b));
    namespace_rank(na).cmp(&namespace_rank(nb)).then_with(|| crate::site::natural(&na.to_lowercase(), &nb.to_lowercase())).then_with(|| crate::site::natural(&a.to_lowercase(), &b.to_lowercase()))
}

/// `compareTags`: plain tags first, then by namespace, then the tag.
fn tag_order_name(a: &str, b: &str) -> std::cmp::Ordering {
    let (na, nb) = (namespace_of(a), namespace_of(b));
    (!na.is_empty()).cmp(&!nb.is_empty()).then_with(|| crate::site::natural(&na.to_lowercase(), &nb.to_lowercase())).then_with(|| crate::site::natural(&a.to_lowercase(), &b.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_get_their_commas() {
        assert_eq!(commas(0), "0");
        assert_eq!(commas(999), "999");
        assert_eq!(commas(1204), "1,204");
        assert_eq!(commas(1_234_567), "1,234,567");
    }
}
