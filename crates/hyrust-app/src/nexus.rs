//! Nexus, the game library: the third face of a Hyrust, beside the
//! management view and the booru, on the management view's connection.
//!
//! Two screens: the library (a grid of covers with a search, filters and
//! sorting) and a game's page (everything about it, edited in place and
//! saved with one button). Adding a game starts from the library's header.
//!
//! Tags are typed as in a file search: spaces between tags, underscores
//! inside one, `-` in front for must not have, `*` for anything.
//! Collections are `collection:<name>` tags.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Context, Id, Painter, Pos2, Rect, Sense, TextureHandle, TextureId, Ui, UiBuilder, Vec2, pos2, vec2};
use hyrust_api_types::{
    Game, GameArchive, GameBody, GameCard, GameList, GameSearch, GameFolder, GameSort, NexusSettings, NexusTask, NexusTaskKind, NexusTaskState, NexusTasks,
};
use hyrust_client::Client;

use crate::keys::{note, tags_of, words_of, wrapped};
use crate::kit::text::{BOLD, REGULAR, SEMIBOLD};
use crate::kit::tokens::Tokens;
use crate::kit::{self, Button, Chip, Field, MenuItem, MenuSection};
use crate::nexus_local as local;
use crate::search::commas;
use crate::stream::Scope;
use crate::suggest::{Sep, Suggest};

/// A cover in the grid: 3:4, as game covers are.
const CARD_W: f32 = 176.0;
/// The title and developer under the cover.
const CAPTION_H: f32 = 50.0;
const GAP: f32 = 18.0;
/// Extra room around the grid so favourited cards' outer glows never clip.
const GRID_PAD: f32 = 14.0;
/// Covers asked for at once.
const LOADING_AT_ONCE: usize = 6;

const SORTS: [(&str, GameSort, bool); 7] = [
    ("Title", GameSort::Title, false),
    ("Recently added", GameSort::Added, true),
    ("Recently updated", GameSort::Updated, true),
    ("Last played", GameSort::LastPlayed, true),
    ("Most played", GameSort::PlayTime, true),
    ("Highest rated", GameSort::Rating, true),
    ("Collection order", GameSort::Collection, false),
];
const FILTERS: [&str; 3] = ["All", "Favorites", "Updates"];
/// Where a game's files are; any number can be chosen, and a game in any
/// of the chosen places is listed.
const PLACES: [(&str, &str); 3] = [
    ("Installed", "Games installed on this PC"),
    ("On NAS", "Games with files kept on the NAS"),
    ("Neither", "Games in the list only: no files on this PC or the NAS"),
];

/// Which of [`PLACES`] a game is in.
fn places_of(g: &GameCard, this_pc: &str) -> [bool; 3] {
    let here = !g.installed_on.is_empty() && g.installed_on.eq_ignore_ascii_case(this_pc);
    let stored = g.archives > 0 || g.has_folder;
    [here, stored, !here && !stored]
}

/// Is a game listed with these places chosen? None chosen lists all.
fn in_places(chosen: [bool; 3], places: [bool; 3]) -> bool {
    chosen == [false; 3] || chosen.iter().zip(places).any(|(c, p)| *c && p)
}

const PROGRESS: [&str; 5] = ["not-started", "in-progress", "finished", "on-hold", "dropped"];
const PROGRESS_SAID: [&str; 5] = ["Not started", "Playing", "Finished", "On hold", "Dropped"];
const CATEGORIES: [&str; 5] = ["game", "comic", "animation", "asset", "mod"];
const CATEGORIES_SAID: [&str; 5] = ["Game", "Comic", "Animation", "Asset", "Mod"];

enum Msg {
    Listed(GameSearch, Result<GameList, String>),
    Opened(Result<Game, String>),
    Saved(Result<Game, String>),
    /// What could not be deleted on this PC, in words (empty: all gone).
    Deleted(u64, Result<(String, bool), String>),
    /// A game added from its page's address (or the one that had it).
    AddedFrom(Result<Box<hyrust_api_types::GameFromUrl>, String>),
    /// Pictures read from this computer for the add-by-hand form's slot
    /// (0 cover, 1 banner, 2 gallery).
    ManualLoaded(usize, Result<Loaded, String>),
    /// A game added by hand, and what went wrong with its pictures.
    ManualAdded(Result<(Game, Vec<String>), String>),
    /// Nothing to do (a file dialog closed without a choice).
    Nothing,
    Picture(String, Option<egui::ColorImage>),
    Tasks(Result<NexusTasks, String>),
    /// Something pressed was done (or not): said on the page.
    Said(Result<String, String>),
    /// The games deleted from Nexus, for the settings page's list.
    DeletedList(Result<Vec<hyrust_api_types::DeletedGame>, String>),
    /// The open game as the server has it now.
    GameNow(Result<Game, String>),
    Settings(Result<NexusSettings, String>),
    /// A folder chosen in Explorer for one of the settings' paths
    /// (`Where`), or none when the dialog was closed.
    FolderChosen(Where, Result<Option<std::path::PathBuf>, String>),
    /// The server's folders at a path, for the server folder browser.
    ServerFolders(String, Result<hyrust_api_types::FolderListing, String>),
    /// Where a game's files are (the game, what it was asked for).
    Place(u64, String, Result<GameFolder, String>),
    /// Who on the booru sees the library, as kept (and whether just saved).
    Sharing(Result<hyrust_api_types::NexusSharing, String>, bool),
    /// A game read for a cover's quick button: play it (`true`) or
    /// install it here.
    Quick(bool, Result<Game, String>),
    /// A game read for a line of a card's right-click menu.
    Menu(CardAct, Result<Game, String>),
    /// The collections, read or as a change left them.
    Collections(Result<Vec<hyrust_api_types::GameCollection>, String>),
    /// A game put in or taken out of a collection: the collections and the game now.
    Collected(Result<(Vec<hyrust_api_types::GameCollection>, Game), String>),
    /// Picked games put in or taken out of a collection: the collections
    /// now, and what to say.
    CollectedMany(Result<(Vec<hyrust_api_types::GameCollection>, String), String>),
    /// Picked games changed together: what to say.
    Batch(Result<String, String>),
    /// Where a game's files are on the server, to show its storage folder.
    Storage(Result<hyrust_api_types::GameFolder, String>),
    /// A refetch asked from a card's menu was queued (or not).
    Queued(Result<(), String>),
    /// A favourite toggled directly from a card or the game page's hero row.
    Favourited(u64, Result<Game, String>),
    /// The saves an uninstall would keep.
    SavesFound(u64, SavesFound),
    /// A game rated on its page, without opening its editor.
    Rated(u64, Result<Game, String>),
    /// Pictures added to (or one taken out of) a game's gallery: the game
    /// as it is now, and what went wrong.
    Gallery(u64, Option<Game>, Vec<String>),
    /// A folder or archive picked via Windows Explorer in the Add game files dialog.
    UploadPicked(u64, Result<Option<std::path::PathBuf>, String>),
    /// Inspection result for the selected folder or archive in the Add game files dialog.
    UploadInspected(u64, std::path::PathBuf, Result<local::UploadSourceInfo, String>),
    /// The pictures kept for a game, for the cover/banner chooser.
    PictureNames(u64, Result<Vec<String>, String>),
    /// A cover or banner set from the chooser: only the pictures change,
    /// the edit under way stays open.
    Pictured(Result<Game, String>),
}

/// The cover/banner chooser, from the pen on either while editing: the
/// pictures kept for the game, a place to drop one, and a web address.
struct Chooser {
    /// `cover` or `banner`.
    what: &'static str,
    /// None while they are asked for.
    names: Option<Result<Vec<String>, String>>,
    url: String,
    busy: bool,
}

/// The Collections dialog, for one game (from its menu or its page) or the
/// games picked in the library; and what the Collections page is typing.
#[derive(Default)]
struct Collecting {
    /// The game whose collections these are: id, title, tags.
    game: Option<(u64, String, Vec<String>)>,
    /// The games picked in the library, when it is for them.
    many: Vec<u64>,
    /// The name being typed for a new one.
    new: String,
    busy: bool,
    error: Option<String>,
    /// The collection whose Delete was pressed once: the next press deletes.
    sure: Option<String>,
}

impl Collecting {
    fn of(game: &Game) -> Self {
        Self { game: Some((game.id, game.title.clone(), game.tags.clone())), ..Default::default() }
    }
}

/// The tag a collection's games have.
fn collection_tag(name: &str) -> String {
    format!("collection:{name}")
}

/// "Add game": the address of the game's page, which the server reads.
#[derive(Default)]
struct Adding {
    url: String,
    busy: bool,
    error: Option<String>,
    /// The page that was refused as a game you deleted: Add becomes "Add
    /// again" for it.
    deleted: Option<String>,
}

/// What deleting a game deletes, a line each.
fn delete_lines(game: &Game, place: Option<&GameFolder>) -> Vec<String> {
    let mut lines = Vec::new();
    match place.filter(|p| p.assigned) {
        Some(p) => lines.push(format!("its folder in the game library on the server: {}", p.path)),
        None if !game.folder.trim().is_empty() => lines.push(format!("its folder in the game library on the server: {}", game.folder)),
        None => {}
    }
    if let Some(i) = local::installed_here(game) {
        lines.push(format!("its install on this PC: {}", i.folder));
    }
    lines.push("its saves and archives kept on the server".into());
    lines.push("its page in Nexus: pictures, tags, notes, play time".into());
    lines
}

/// Does this look like a page's address?
fn looks_like_page(url: &str) -> bool {
    let u = url.trim();
    (u.starts_with("http://") || u.starts_with("https://")) && u.len() > 10 && !u.contains(char::is_whitespace)
}

/// A picture for a game added by hand: one from this computer (shown
/// here when the app can draw it), or a web address the server fetches
/// once the game is made.
enum NewPicture {
    File { name: String, bytes: Vec<u8>, texture: Option<TextureHandle> },
    Web(String),
}

/// Pictures read from this computer: name, bytes, and the drawable
/// picture when the app can decode it.
type Loaded = Vec<(String, Vec<u8>, Option<egui::ColorImage>)>;

/// The add-by-hand form's picture places: what the server calls each.
const SLOTS: [&str; 3] = ["cover", "banner", "screenshot"];
/// The kinds the file chooser offers for a picture.
const PICTURE_FILES: &str = "*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp;*.avif";

/// A game added by hand: every field and its pictures, all sent when
/// "Add game" is pressed.
struct Manual {
    draft: Draft,
    /// Cover (one), banner (one), gallery (any number).
    pictures: [Vec<NewPicture>; 3],
    /// Each place's typed web address.
    urls: [String; 3],
    busy: bool,
    error: Option<String>,
}

impl Manual {
    fn new(source: &str) -> Self {
        let mut draft = draft_of(&Game::default());
        draft.category = 0;
        draft.progress = 0;
        if looks_like_page(source) {
            draft.sources = source.trim().to_string();
        }
        Self { draft, pictures: Default::default(), urls: Default::default(), busy: false, error: None }
    }
}

/// Read pictures from this computer (off the drawing thread).
fn load_pictures(paths: Vec<std::path::PathBuf>) -> Loaded {
    paths
        .into_iter()
        .filter(|p| p.is_file())
        .map(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let bytes = std::fs::read(&p).unwrap_or_default();
            let image = if bytes.is_empty() { None } else { crate::search::decode(&bytes) };
            (name, bytes, image)
        })
        .collect()
}

/// A picture to send once the game is made.
enum Upload {
    Bytes(Vec<u8>),
    Web(String),
}

/// Make the game, then send its pictures one by one: the game is kept
/// even when a picture is refused, and what was refused is said.
fn add_by_hand(c: &Client, body: &GameBody, pictures: Vec<(&'static str, Upload)>) -> Result<(Game, Vec<String>), String> {
    let mut game = c.add_game(body).map_err(|e| e.to_string())?;
    let id = game.id;
    let mut problems = Vec::new();
    for (what, picture) in pictures {
        let sent = match picture {
            Upload::Bytes(b) if what == "cover" => c.set_game_cover(id, b),
            Upload::Bytes(b) if what == "banner" => c.set_game_banner(id, b),
            Upload::Bytes(b) => c.add_game_screenshot(id, b),
            Upload::Web(url) => c.set_game_picture_from(id, &hyrust_api_types::GamePictureBody { what: what.into(), image: String::new(), url }),
        };
        match sent {
            Ok(g) => game = g,
            Err(e) => problems.push(format!("{}: {e}", if what == "screenshot" { "a gallery picture" } else { what })),
        }
    }
    Ok((game, problems))
}

/// Send pictures to a game's gallery one by one: one refused does not
/// stop the rest, and is said.
fn add_to_gallery(c: &Client, id: u64, paths: Vec<std::path::PathBuf>) -> Msg {
    let (mut game, mut problems) = (None, Vec::new());
    for path in paths {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let sent = if path.is_file() { std::fs::read(&path).map_err(|e| e.to_string()) } else { Err("not a file".into()) };
        match sent.and_then(|b| c.add_game_screenshot(id, b).map_err(|e| e.to_string())) {
            Ok(g) => game = Some(g),
            Err(e) => problems.push(format!("{name}: {e}")),
        }
    }
    Msg::Gallery(id, game, problems)
}

/// One picture place of the add-by-hand form: what it holds (a press
/// chooses a file, a drop takes one), a file button, and a web address.
#[allow(clippy::too_many_arguments)]
fn picture_place(ui: &mut Ui, ctx: &Context, t: &Tokens, m: &mut Manual, slot: usize, width: f32, pick: &mut Option<usize>, dropped: &mut Option<(usize, Vec<std::path::PathBuf>)>) {
    let (label, height) = match slot {
        0 => ("Cover", 224.0),
        1 => ("Banner", 224.0),
        _ => ("Gallery", 84.0),
    };
    kit::say(ui, label, 13.0, SEMIBOLD, t.text);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let dragging = ctx.input(|i| !i.raw.hovered_files.is_empty()) && ui.rect_contains_pointer(rect);
    let p = ui.painter_at(rect.expand(3.0));
    let held = if slot < 2 { m.pictures[slot].first() } else { None };
    match held {
        Some(NewPicture::File { texture: Some(tex), .. }) => fill_cropped(&p, rect, (tex.id(), tex.resolution_vec2()), 0.5),
        Some(held) => {
            p.rect_filled(rect, 12.0, t.card_soft);
            let words = match held {
                NewPicture::File { name, .. } => format!("{name}\n(the server checks it)"),
                NewPicture::Web(u) => format!("From the web:\n{}", u.chars().take(60).collect::<String>()),
            };
            let g = kit::text::wrapped(ctx, &words, 12.0, REGULAR, t.muted, 1.3, width - 24.0);
            p.galley(pos2(rect.left() + 12.0, rect.center().y - g.size().y / 2.0), g, t.muted);
        }
        None => {
            let fill = if dragging { kit::tokens::mix(t.accent, 0.14, t.card_soft) } else { t.card_soft };
            p.rect_filled(rect, 12.0, fill);
            let icon = kit::icon::Icon { size: 22.0, stroke: Some(1.8), ..kit::icon::UPLOAD };
            kit::icon::paint(&p, &icon, pos2(rect.center().x, rect.center().y - 14.0), if dragging { t.accent } else { t.muted });
            let words = if dragging { "Release to use it" } else if slot == 2 { "Drop pictures here, or click to choose" } else { "Drop a picture here, or click" };
            let g = kit::text::line(ctx, words, 12.5, SEMIBOLD, t.text, 1.2);
            p.galley(pos2(rect.center().x - g.size().x / 2.0, rect.center().y + 8.0), g, t.text);
        }
    }
    let h = ctx.animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    let edge = if dragging { t.accent } else { kit::paint::lerp(t.line_strong, t.accent, h) };
    p.rect_stroke(rect, 12.0, egui::Stroke::new(if dragging { 2.0 } else { 1.2 }, edge), egui::StrokeKind::Inside);
    if resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() && !m.busy {
        *pick = Some(slot);
    }
    let files: Vec<std::path::PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
    if !files.is_empty() && ui.rect_contains_pointer(rect) && !m.busy {
        *dropped = Some((slot, files));
    }
    // the gallery's pictures, each with a press to take it out
    if slot == 2 && !m.pictures[2].is_empty() {
        let mut gone = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for (i, pic) in m.pictures[2].iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(132.0, 74.0), Sense::click());
                let p = ui.painter_at(r.expand(2.0));
                match pic {
                    NewPicture::File { texture: Some(tex), .. } => fill_cropped(&p, r, (tex.id(), tex.resolution_vec2()), 0.5),
                    NewPicture::File { name, .. } | NewPicture::Web(name) => {
                        p.rect_filled(r, 10.0, t.card_soft);
                        paint_truncated(&p, name, 11.0, REGULAR, t.muted, pos2(r.left() + 8.0, r.center().y - 7.0), r.width() - 16.0);
                    }
                }
                if resp.hovered() {
                    p.rect_filled(r, 10.0, Color32::from_black_alpha(150));
                    let g = kit::text::line(ctx, "Remove", 12.0, SEMIBOLD, Color32::WHITE, 1.2);
                    p.galley(r.center() - g.size() / 2.0, g, Color32::WHITE);
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() && !m.busy {
                    gone = Some(i);
                }
            }
        });
        if let Some(i) = gone {
            m.pictures[2].remove(i);
        }
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if crate::choose::AVAILABLE && ui.add(Button::new(if slot == 2 { "Choose files\u{2026}" } else { "Choose a file\u{2026}" }).small().enabled(!m.busy)).clicked() {
            *pick = Some(slot);
        }
        if slot < 2 && !m.pictures[slot].is_empty() && ui.add(Button::new("Remove").small().enabled(!m.busy)).clicked() {
            m.pictures[slot].clear();
        }
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let field = Field::new(&mut m.urls[slot]).hint("or its web address: https://\u{2026}").width((width - 70.0).max(100.0)).id(Id::unique(("nexus-new-url", slot))).show(ui);
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let ok = looks_like_page(&m.urls[slot]) && !m.busy;
        if (ui.add(Button::new(if slot == 2 { "Add" } else { "Use" }).enabled(ok)).clicked() || enter) && ok {
            let url = std::mem::take(&mut m.urls[slot]).trim().to_string();
            if slot == 2 {
                m.pictures[2].push(NewPicture::Web(url));
            } else {
                m.pictures[slot] = vec![NewPicture::Web(url)];
            }
        }
    });
}

/// Nexus's settings on the server, as typed.
#[derive(Clone, Default)]
struct SettingsDraft {
    hours: String,
    itch: String,
    forget_itch: bool,
    archives: String,
    library: String,
    images: String,
    ollama: String,
    model: String,
    storage_off: bool,
}

fn settings_draft(s: &NexusSettings) -> SettingsDraft {
    SettingsDraft {
        hours: if s.check_every_hours == 0 { String::new() } else { s.check_every_hours.to_string() },
        itch: String::new(),
        forget_itch: false,
        archives: s.archives.clone(),
        library: s.library.clone(),
        images: s.images.clone(),
        ollama: s.ollama.clone(),
        model: s.ollama_model.clone(),
        storage_off: s.storage_off,
    }
}

/// Bytes, said short.
pub fn size(b: u64) -> String {
    match b {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{} KB", b >> 10),
        b => format!("{b} B"),
    }
}

/// Whether stream mode blurs a game now.
fn veiled(id: u64) -> bool {
    Scope::Nexus.blurred(id as u32)
}

/// Whether stream mode leaves a game out now.
fn hidden(id: u64) -> bool {
    Scope::Nexus.hidden(id as u32)
}

/// A game's name as stream mode lets it be said.
fn name_of(id: u64, title: &str) -> String {
    if Scope::Nexus.covered(id as u32) { "Blurred game".to_string() } else { title.to_string() }
}

/// Work on a job of this PC, as stream mode lets it be said.
fn job_said(j: &local::Job) -> String {
    format!("{}: {}", j.what, name_of(j.game, &j.title))
}

/// A server task's title and message as stream mode lets them be said;
/// `None` when every game it is about is hidden. A task about several
/// games is titled by how many, but its message names them.
fn task_said(k: &NexusTask) -> Option<(String, String)> {
    if !k.games.is_empty() && k.games.iter().all(|g| hidden(*g)) {
        return None;
    }
    let covered = |g: &u64| Scope::Nexus.covered(*g as u32);
    if !k.games.iter().any(covered) && !(k.games.is_empty() && Scope::Nexus.mode().on()) {
        return Some((k.title.clone(), k.message.clone()));
    }
    let title = if k.games.len() == 1 { "Blurred game".to_string() } else { k.title.clone() };
    Some((title, String::new()))
}

fn queued(k: &NexusTask) -> String {
    format!("Queued: {}", task_said(k).map_or("a hidden game".to_string(), |s| s.0))
}

enum Picture {
    Loading,
    /// The picture, and the same as stream mode shows it.
    Ready(TextureHandle, TextureHandle),
    /// Not there, or not a picture this app can read (AVIF, for now).
    Missing,
}

/// State for the drag-and-drop "Add game files" dialog.
struct UploadDialog {
    path: Option<std::path::PathBuf>,
    info: Option<Result<local::UploadSourceInfo, String>>,
    inspecting: bool,
    picking: bool,
    version: String,
    replace: bool,
    /// Install on this PC from what is picked, keeping nothing in storage
    /// (storage is off), in place of uploading it.
    here: bool,
}

impl UploadDialog {
    fn new(version: String) -> Self {
        Self { path: None, info: None, inspecting: false, picking: false, version, replace: true, here: false }
    }

    /// The same box, to install on this PC.
    fn install_here(version: String) -> Self {
        Self { here: true, ..Self::new(version) }
    }
}

/// A game's page: the game as the server has it, and the fields as typed.
struct Open {
    game: Game,
    draft: Draft,
    /// Whether the details/description form fields are open for editing.
    editing: bool,
    saving: bool,
    error: Option<String>,
    deleting: bool,
    /// Ticked in the delete dialog: delete it as a bad game.
    deleting_bad: bool,
    /// What waits on a second press: "uninstall", or "archive:<name>".
    confirm: Option<String>,
    /// How many pictures are being sent to the gallery.
    adding_pictures: usize,
    /// Drag-and-drop dialog for adding the game's files to the game library.
    uploading: Option<UploadDialog>,
    /// Where its files are in the game library and whether they are there,
    /// and what about the game that answer was for.
    place: Option<GameFolder>,
    place_for: String,
    /// The gallery screenshot currently shown in the lightbox.
    viewing: Option<usize>,
    /// Choosing the cover or the banner.
    choosing: Option<Chooser>,
}

fn open_of(game: Game) -> Open {
    Open { draft: draft_of(&game), editing: false, game, saving: false, error: None, deleting: false, deleting_bad: false, confirm: None, adding_pictures: 0, uploading: None, viewing: None, choosing: None, place: None, place_for: String::new() }
}

#[derive(Clone, PartialEq)]
struct Draft {
    title: String,
    developers: String,
    description: String,
    engine: String,
    category: usize,
    progress: usize,
    tags: String,
    rating: f32,
    favourite: bool,
    disliked: bool,
    version: String,
    your_version: String,
    sources: String,
    links: String,
    launch: String,
    notes: String,
}

fn draft_of(g: &Game) -> Draft {
    Draft {
        title: g.title.clone(),
        developers: g.developers.join(", "),
        description: g.description.clone(),
        engine: g.engine.clone(),
        category: CATEGORIES.iter().position(|c| *c == g.category).unwrap_or(0),
        progress: PROGRESS.iter().position(|p| *p == g.progress).unwrap_or(0),
        tags: words_of(&g.tags),
        rating: g.rating,
        favourite: g.favourite,
        disliked: g.disliked,
        version: g.version.clone(),
        your_version: g.your_version.clone(),
        sources: g.sources.iter().map(|s| s.url.as_str()).collect::<Vec<_>>().join("\n"),
        links: g.links.join("\n"),
        launch: g.launch.clone(),
        notes: g.notes.clone(),
    }
}

fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// What changed between the game and the draft, as the body to send.
fn body_of(was: &Draft, now: &Draft) -> GameBody {
    let mut b = GameBody::default();
    let changed = |a: &String, z: &String| (a != z).then(|| z.trim().to_string());
    b.title = changed(&was.title, &now.title);
    if was.developers != now.developers {
        b.developers = Some(now.developers.split(',').map(str::trim).filter(|d| !d.is_empty()).map(str::to_string).collect());
    }
    b.description = changed(&was.description, &now.description);
    b.engine = changed(&was.engine, &now.engine);
    if was.category != now.category {
        b.category = Some(CATEGORIES[now.category].to_string());
    }
    if was.progress != now.progress {
        b.progress = Some(PROGRESS[now.progress].to_string());
    }
    if tags_of(&was.tags) != tags_of(&now.tags) {
        b.tags = Some(tags_of(&now.tags));
    }
    if (was.rating - now.rating).abs() > f32::EPSILON {
        b.rating = Some(now.rating);
    }
    if was.favourite != now.favourite {
        b.favourite = Some(now.favourite);
    }
    if was.disliked != now.disliked {
        b.disliked = Some(now.disliked);
    }
    b.version = changed(&was.version, &now.version);
    b.your_version = changed(&was.your_version, &now.your_version);
    if was.sources != now.sources {
        b.sources = Some(lines(&now.sources).into_iter().map(|url| hyrust_api_types::GameSource { url, ..Default::default() }).collect());
    }
    if was.links != now.links {
        b.links = Some(lines(&now.links));
    }
    b.launch = changed(&was.launch, &now.launch);
    b.notes = changed(&was.notes, &now.notes);
    b
}

pub(crate) fn hours(seconds: u64) -> String {
    match seconds {
        0 => "Never played".to_string(),
        s if s < 3600 => format!("{} min", s.div_ceil(60)),
        s => format!("{:.1} h", s as f64 / 3600.0),
    }
}

/// A notice for the bell: id, kind, title, words, and the game it is about.
pub type GameNotice = (String, hyrust_api_types::NoticeKind, String, Option<String>, Option<u64>);

/// Which path a folder is being chosen for on the Settings page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Where {
    /// Where games install on this PC.
    ThisPc,
    Library,
    Archives,
    Images,
    /// Not chosen, only looked at: a game's folder in storage.
    Storage,
}

/// What a line of a game card's right-click menu does, once the game is read.
#[derive(Clone, Copy, Debug, PartialEq)]
enum CardAct {
    Uninstall,
    Upload,
    InstallFrom,
    Edit,
    Collect,
    OpenLocal,
}

/// The game cards' right-click menu.
fn card_menu_id() -> Id {
    Id::unique("nexus-card-menu")
}

/// Shows a folder on this PC in Windows Explorer.
fn show_folder(path: &str) -> Result<(), String> {
    if !std::path::Path::new(path).is_dir() {
        return Err(format!("The folder {path} is not there."));
    }
    let opener = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener).arg(path).spawn().map(|_| ()).map_err(|e| format!("Could not open {path}: {e}"))
}

impl Where {
    fn title(self) -> &'static str {
        match self {
            Where::Storage => "The game's storage folder",
            Where::ThisPc => "Choose where games install on this PC",
            Where::Library => "Choose the game library folder",
            Where::Archives => "Choose the archives folder",
            Where::Images => "Choose the cover images folder",
        }
    }
}

/// A path on the Settings page: its caption, then the field with a
/// Browse button (and anything `more` adds) on one line, centred.
/// Gives whether Browse was pressed.
fn path_row(ui: &mut Ui, label: &str, value: &mut String, hint: &str, width: f32, more: impl FnOnce(&mut Ui)) -> bool {
    kit::labelled(ui, label, |ui| {
        // A horizontal row is only as tall as what is in it; a left-to-right
        // layout took the card's whole height and centred the row in it.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            Field::new(value).hint(hint).width(width).id(Id::unique(("nexus-path", label))).show(ui);
            let browse = ui.add(Button::new("Browse\u{2026}").icon(&kit::icon::FOLDER)).on_hover_text("Choose the folder");
            more(ui);
            browse.clicked()
        })
        .inner
    })
}

pub struct NexusPage {
    client: Client,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    suggest: Suggest,
    text: String,
    terms: String,
    filter: usize,
    /// Which of [`PLACES`] are chosen.
    places: [bool; 3],
    sort: usize,
    /// The search as last sent, and when the fields last changed.
    asked: Option<GameSearch>,
    typed_at: Option<Instant>,
    list: Option<GameList>,
    error: Option<String>,
    pictures: HashMap<String, Picture>,
    loading: HashSet<String>,
    open: Option<Open>,
    /// The new game's page address, while the box for it shows.
    adding: Option<Adding>,
    /// A game being added by hand, while its form shows.
    manual: Option<Manual>,
    busy: bool,
    /// The Downloads page shows instead of the library.
    downloads_view: bool,
    /// The Settings page shows instead of the library.
    settings_view: bool,
    /// The server's queue, when last read, and when it was asked for.
    tasks: Vec<NexusTask>,
    tasks_at: Option<Instant>,
    tasks_waiting: bool,
    /// Each running server task's speed, sampled as the queue is read.
    speeds: HashMap<u64, Vec<f32>>,
    settings: Option<NexusSettings>,
    settings_draft: SettingsDraft,
    settings_asked: bool,
    sharing_asked: bool,
    /// The games deleted from Nexus (the settings page's list), and whether
    /// they were asked for since the list last changed.
    deleted: Option<Vec<hyrust_api_types::DeletedGame>>,
    deleted_asked: bool,
    /// Nexus's collections, once read, and the dialog over them while open.
    collections: Option<Vec<hyrust_api_types::GameCollection>>,
    collecting: Option<Collecting>,
    /// The Collections page shows instead of the library; whether its list
    /// was asked for since it opened; and what it is typing.
    collections_view: bool,
    collections_asked: bool,
    col: Collecting,
    /// The games picked in the library, whether plain clicks pick, and the
    /// game a Shift+click picks from.
    picked: std::collections::BTreeSet<u64>,
    selecting: bool,
    anchor: Option<u64>,
    /// Where games go on this PC, as typed.
    games_folder: String,
    /// What the last press said, and whether it went wrong.
    said: Option<(String, bool)>,
    /// Local jobs' states when last looked: one that finishes reads the game again.
    local_seen: HashMap<u64, local::State>,
    /// What finished since the shell last asked, for the bell: id, kind,
    /// title, words, and the game it is about.
    notices: Vec<GameNotice>,
    /// The server's folders being browsed for one of its paths.
    browsing: Option<(Where, crate::library::Picker)>,
    /// A game whose uninstall waits on the person saying yes.
    uninstall_ask: Option<(Game, Option<SavesFound>)>,
    /// A translation waiting on the person saying yes, because a game
    /// not started from Nexus looks to be running: the game, its folder,
    /// and what is running.
    translate_ask: Option<(Game, std::path::PathBuf, String, bool)>,
    /// Asking whether to translate a game from the beginning again.
    over_ask: Option<(Game, std::path::PathBuf)>,
    /// The translation settings, as typed.
    translate_model: String,
    translate_language: String,
    /// Who on the booru sees the library: as kept, and as being changed.
    sharing: Option<hyrust_api_types::NexusSharing>,
    sharing_draft: hyrust_api_types::NexusSharing,
    /// Finding people to leave out, one for each part.
    pickers: Vec<crate::shared_games::PeoplePicker>,
    /// Stream mode's settings, its tag suggestions, how strongly it blurred
    /// when last looked, and whether it was on.
    stream_card: crate::screen::StreamCard,
    stream_suggest: Suggest,
    veil_seen: u64,
    stream_was: bool,
}

impl NexusPage {
    pub fn new(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut page = Self {
            suggest: Suggest::games(client.clone()),
            stream_card: crate::screen::StreamCard::new(Scope::Nexus),
            stream_suggest: Suggest::games(client.clone()),
            veil_seen: Scope::Nexus.epochs().1,
            stream_was: false,
            client,
            tx,
            rx,
            text: String::new(),
            terms: String::new(),
            filter: 0,
            places: [false; 3],
            // newest first, as the file pages show imports: a game just added is at the top
            sort: 1,
            asked: None,
            typed_at: None,
            list: None,
            error: None,
            pictures: HashMap::new(),
            loading: HashSet::new(),
            open: None,
            adding: None,
            manual: None,
            busy: false,
            downloads_view: false,
            settings_view: false,
            tasks: Vec::new(),
            tasks_at: None,
            tasks_waiting: false,
            speeds: HashMap::new(),
            settings: None,
            settings_draft: SettingsDraft::default(),
            settings_asked: false,
            sharing_asked: false,
            deleted: None,
            deleted_asked: false,
            collections: None,
            collecting: None,
            collections_view: false,
            collections_asked: false,
            col: Collecting::default(),
            picked: std::collections::BTreeSet::new(),
            selecting: false,
            anchor: None,
            games_folder: local::settings().games,
            said: None,
            local_seen: HashMap::new(),
            notices: Vec::new(),
            browsing: None,
            uninstall_ask: None,
            translate_ask: None,
            over_ask: None,
            translate_model: local::settings().translate_model,
            translate_language: local::settings().translate_language,
            sharing: None,
            sharing_draft: hyrust_api_types::NexusSharing::default(),
            pickers: Vec::new(),
        };
        page.search(ctx);
        page
    }

    fn run(&self, ctx: &Context, work: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let (client, tx, ctx) = (self.client.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&client));
            ctx.request_repaint();
        });
    }

    fn inspect_upload(&self, ctx: &Context, id: u64, path: std::path::PathBuf) {
        // a game with files already may be given a part of one
        let patch = self.open.as_ref().is_some_and(|o| o.game.id == id && !o.game.folder.is_empty());
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let res = local::inspect_upload_source(&path, patch);
            let _ = tx.send(Msg::UploadInspected(id, path, res));
            ctx.request_repaint();
        });
    }

    fn pick_upload(&self, ctx: &Context, id: u64, pick_folder: bool) {
        let owner = crate::choose::owner();
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let res = if pick_folder {
                crate::choose::folder(owner, "Select the game's folder")
            } else {
                crate::choose::archive(owner, "Select game archive (.zip, .7z, .rar)")
            };
            let _ = tx.send(Msg::UploadPicked(id, res));
            ctx.request_repaint();
        });
    }

    fn wanted(&self) -> GameSearch {
        let (_, sort, descending) = SORTS[self.sort];
        GameSearch {
            text: self.text.trim().to_string(),
            terms: self.terms.split_whitespace().map(|t| t.replace('_', " ")).collect(),
            sort,
            descending,
            favourites: self.filter == 1,
            updates: self.filter == 2,
            offset: 0,
            limit: Some(2000),
        }
    }

    fn search(&mut self, ctx: &Context) {
        let wanted = self.wanted();
        self.asked = Some(wanted.clone());
        self.run(ctx, move |c| {
            let got = c.games(&wanted).map_err(|e| e.to_string());
            Msg::Listed(wanted, got)
        });
    }

    /// The games changed on the server (here or elsewhere): read them again.
    pub fn changed(&mut self, ctx: &Context) {
        Scope::Nexus.look_again();
        self.collections_asked = false;
        self.search(ctx);
        self.read_tasks(ctx);
        self.read_game(ctx);
    }

    fn read_tasks(&mut self, ctx: &Context) {
        if self.tasks_waiting {
            return;
        }
        self.tasks_waiting = true;
        self.tasks_at = Some(Instant::now());
        self.run(ctx, |c| Msg::Tasks(c.nexus_tasks().map_err(|e| e.to_string())));
    }

    /// The open game again, as the server has it.
    fn read_game(&mut self, ctx: &Context) {
        if let Some(o) = &self.open {
            let id = o.game.id;
            self.run(ctx, move |c| Msg::GameNow(c.game(id).map_err(|e| e.to_string())));
        }
    }

    /// The Downloads page.
    pub fn downloads(&mut self) {
        self.downloads_view = true;
        self.settings_view = false;
        self.collections_view = false;
        self.open = None;
    }

    /// The Collections page.
    pub fn show_collections(&mut self) {
        (self.downloads_view, self.settings_view, self.collections_view) = (false, false, true);
        self.collections_asked = false;
        self.col = Collecting::default();
        self.open = None;
    }

    pub fn on_collections(&self) -> bool {
        self.collections_view
    }

    /// The Settings page: where games, archives and pictures are kept.
    pub fn settings(&mut self) {
        self.settings_view = true;
        self.deleted_asked = false;
        self.downloads_view = false;
        self.collections_view = false;
        self.open = None;
    }

    pub fn on_settings(&self) -> bool {
        self.settings_view
    }

    pub fn on_downloads(&self) -> bool {
        self.downloads_view
    }

    /// Whether game files are kept in storage on the server (the setting
    /// "Keep game files in storage"); taken as on until the settings are read.
    fn storage_on(&self) -> bool {
        self.settings.as_ref().is_none_or(|s| !s.storage_off)
    }

    /// Opens a game's page (from a notice or the downloads panel).
    pub fn show_game(&mut self, ctx: &Context, id: u64) {
        (self.downloads_view, self.settings_view, self.collections_view) = (false, false, false);
        self.run(ctx, move |c| Msg::Opened(c.game(id).map_err(|e| e.to_string())));
    }

    /// What finished since last asked, for the bell.
    pub fn take_notices(&mut self) -> Vec<GameNotice> {
        std::mem::take(&mut self.notices)
    }

    /// The game library's work for the status bar's downloads pill: the
    /// server's downloads and update checks, and this PC's installs,
    /// copies and uploads.
    pub fn download_cards(&self) -> Vec<crate::downloads::Card> {
        use crate::downloads::{Card, Tone};
        use hyrust_api_types::JobState;
        let mut out: Vec<Card> = self
            .tasks
            .iter()
            .filter_map(|task| {
                let (title, message) = task_said(task)?;
                let state = match task.state {
                    NexusTaskState::Queued => JobState::Queued,
                    NexusTaskState::Running => JobState::Running,
                    NexusTaskState::Paused | NexusTaskState::Waiting => JobState::Paused,
                    NexusTaskState::Done => JobState::Done,
                    NexusTaskState::Failed => JobState::Failed,
                    NexusTaskState::Cancelled => JobState::Cancelled,
                };
                let download = task.kind == NexusTaskKind::Download;
                let outcome = match (download, state) {
                    (true, JobState::Done) => vec![(format!("{} saved on the server", size(task.total.max(task.done))), Tone::Good)],
                    (false, JobState::Done | JobState::Running) if task.found > 0 => vec![(format!("{} new {}", task.found, if task.found == 1 { "release" } else { "releases" }), Tone::Good)],
                    (false, JobState::Done) => vec![("no new releases".to_string(), Tone::Muted)],
                    _ => Vec::new(),
                };
                Some(Card {
                    id: task.id,
                    target: task.games.first().copied().unwrap_or(0),
                    name: title,
                    kind: if download { "server download" } else if task.refetch { "metadata refetch" } else { "update check" }.to_string(),
                    state,
                    updated_ms: task.updated_ms,
                    done: task.done,
                    total: task.total,
                    bytes: download,
                    files: 0,
                    failures: state == JobState::Failed,
                    outcome,
                    error: (state == JobState::Failed).then_some(message),
                    // a check that found nothing is not news
                    news: download || task.found > 0 || state == JobState::Failed,
                    open_tip: "open the game's page",
                })
            })
            .collect();
        // this PC's jobs: ids kept apart from the server's
        out.extend(local::jobs().into_iter().filter(|j| !hidden(j.game)).map(|j| {
            let state = match j.state {
                local::State::Queued => JobState::Queued,
                local::State::Running => JobState::Running,
                local::State::Done => JobState::Done,
                local::State::Failed => JobState::Failed,
                local::State::Cancelled => JobState::Cancelled,
            };
            Card {
                id: (1 << 48) | j.id,
                target: j.game,
                name: name_of(j.game, &j.title),
                kind: j.what.to_string(),
                state,
                updated_ms: j.updated_ms,
                done: j.done,
                total: j.total,
                bytes: true,
                files: 0,
                failures: state == JobState::Failed,
                outcome: if state == JobState::Done { vec![("done".to_string(), Tone::Good)] } else { Vec::new() },
                error: (state == JobState::Failed).then(|| if veiled(j.game) { String::new() } else { j.message.clone() }),
                news: true,
                open_tip: "open the game's page",
            }
        }));
        out
    }

    /// Server tasks and local jobs still to finish.
    pub fn active(&self) -> usize {
        self.tasks.iter().filter(|t| matches!(t.state, NexusTaskState::Queued | NexusTaskState::Running)).count()
            + local::jobs().iter().filter(|j| matches!(j.state, local::State::Queued | local::State::Running)).count()
    }

    pub fn status(&self) -> String {
        if self.settings_view && self.open.is_none() {
            return "Settings".to_string();
        }
        if self.collections_view && self.open.is_none() {
            return match &self.collections {
                Some(l) => format!("{} {}", commas(l.len() as u64), if l.len() == 1 { "collection" } else { "collections" }),
                None => "Loading collections\u{2026}".to_string(),
            };
        }
        if self.downloads_view && self.open.is_none() {
            let n = self.active();
            return if n == 0 { "Idle".to_string() } else { format!("{n} active") };
        }
        match (&self.open, &self.list) {
            (Some(o), _) => format!("{} \u{b7} {}", name_of(o.game.id, &o.game.title), hours(o.game.play_seconds)),
            (None, Some(l)) => {
                let n = l.total - l.games.iter().filter(|g| hidden(g.id)).count();
                format!("{} {}", commas(n as u64), if n == 1 { "game" } else { "games" })
            }
            _ => "Loading games\u{2026}".to_string(),
        }
    }

    pub fn count(&self) -> Option<usize> {
        self.list.as_ref().map(|l| {
            if self.places == [false; 3] {
                return l.total - l.games.iter().filter(|g| hidden(g.id)).count();
            }
            let pc = local::this_pc();
            l.games.iter().filter(|g| !hidden(g.id)).filter(|g| in_places(self.places, places_of(g, &pc))).count()
        })
    }

    pub fn loading(&self) -> bool {
        self.busy || self.list.is_none()
    }

    /// Back to the library from a game's page.
    pub fn library(&mut self) {
        self.open = None;
        self.downloads_view = false;
        self.settings_view = false;
        self.collections_view = false;
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                // an answer to a search since replaced is not shown
                Msg::Listed(asked, got) if Some(&asked) == self.asked.as_ref() => match got {
                    Ok(list) => (self.list, self.error) = (Some(list), None),
                    Err(e) => self.error = Some(e),
                },
                Msg::Listed(..) => {}
                Msg::Opened(Ok(game)) => self.open = Some(open_of(game)),
                Msg::Opened(Err(e)) => self.error = Some(e),
                Msg::Quick(play, Ok(game)) => self.quick(ctx, play, game),
                Msg::Quick(_, Err(e)) => self.error = Some(e),
                Msg::Menu(act, Ok(game)) => self.menu_act(ctx, act, game),
                Msg::Menu(_, Err(e)) => self.error = Some(e),
                Msg::Collections(got) => {
                    if let Some(c) = &mut self.collecting {
                        c.busy = false;
                        c.error = got.as_ref().err().cloned();
                        if got.is_ok() {
                            (c.new, c.sure) = (String::new(), None);
                        }
                    }
                    self.col.busy = false;
                    self.col.error = got.as_ref().err().cloned();
                    if got.is_ok() {
                        (self.col.new, self.col.sure) = (String::new(), None);
                    }
                    if let Ok(list) = got {
                        self.collections = Some(list);
                    }
                }
                Msg::CollectedMany(Ok((list, said))) => {
                    self.collections = Some(list);
                    self.collecting = None;
                    crate::clip::done(ctx, said);
                    self.search(ctx);
                }
                Msg::CollectedMany(Err(e)) => match &mut self.collecting {
                    Some(c) => (c.busy, c.error) = (false, Some(e)),
                    None => self.error = Some(e),
                },
                Msg::Batch(got) => {
                    match got {
                        Ok(said) => crate::clip::done(ctx, said),
                        Err(e) => self.error = Some(e),
                    }
                    self.search(ctx);
                }
                Msg::Collected(got) => {
                    if let Some(c) = &mut self.collecting {
                        c.busy = false;
                        c.error = got.as_ref().err().cloned();
                    }
                    if let Ok((list, game)) = got {
                        self.collections = Some(list);
                        if let Some(c) = &mut self.collecting {
                            c.new.clear();
                            if let Some(g) = c.game.as_mut().filter(|g| g.0 == game.id) {
                                g.2 = game.tags.clone();
                            }
                        }
                        if let Some(o) = self.open.as_mut().filter(|o| o.game.id == game.id) {
                            // what is being typed stays
                            if draft_of(&o.game) == o.draft {
                                o.draft = draft_of(&game);
                            }
                            o.game = game;
                        }
                        self.search(ctx);
                    }
                }
                Msg::Storage(Ok(place)) => {
                    // a game kept only as archives has no folder of its own yet
                    let path = if place.exists { place.path } else { place.library };
                    if crate::config::is_this_computer(&self.client.server()) {
                        if let Err(e) = show_folder(&path) {
                            self.error = Some(e);
                        }
                    } else {
                        self.browsing = Some((Where::Storage, crate::library::Picker::new(4, &path)));
                    }
                }
                Msg::Storage(Err(e)) => self.error = Some(e),
                Msg::Queued(got) => match got {
                    Ok(()) => {
                        self.tasks_waiting = false;
                        self.read_tasks(ctx);
                    }
                    Err(e) => self.error = Some(e),
                },
                Msg::Favourited(id, Ok(game)) => {
                    if let Some(list) = &mut self.list
                        && let Some(card) = list.games.iter_mut().find(|c| c.id == id)
                    {
                        card.favourite = game.favourite;
                    }
                    if let Some(o) = &mut self.open
                        && o.game.id == id
                    {
                        o.game.favourite = game.favourite;
                        o.draft.favourite = game.favourite;
                    }
                    if self.filter == 1 {
                        self.search(ctx);
                    }
                }
                Msg::Favourited(_, Err(e)) => self.error = Some(e),
                Msg::SavesFound(id, got) => {
                    if let Some((game, found)) = &mut self.uninstall_ask
                        && game.id == id
                    {
                        *found = Some(got);
                    }
                }
                Msg::Rated(id, got) => {
                    if let Some(o) = &mut self.open
                        && o.game.id == id
                    {
                        match got {
                            Ok(game) => {
                                (o.game.rating, o.game.updated_ms, o.draft.rating) = (game.rating, game.updated_ms, game.rating);
                                o.error = None;
                            }
                            Err(e) => {
                                // the stars go back to what is kept
                                o.error = Some(e);
                                self.read_game(ctx);
                            }
                        }
                    }
                    self.search(ctx);
                }
                Msg::Gallery(id, game, problems) => {
                    if let Some(o) = &mut self.open
                        && o.game.id == id
                    {
                        o.adding_pictures = 0;
                        if let Some(game) = game {
                            // the pictures alone: what is typed in the editor stays
                            (o.game.screenshots, o.game.updated_ms) = (game.screenshots, game.updated_ms);
                        }
                        o.error = (!problems.is_empty()).then(|| problems.join("; "));
                    }
                }
                Msg::UploadPicked(id, res) => {
                    if let Some(o) = &mut self.open
                        && o.game.id == id
                        && let Some(u) = &mut o.uploading
                    {
                        u.picking = false;
                        match res {
                            Ok(Some(path)) => {
                                u.path = Some(path.clone());
                                u.info = None;
                                u.inspecting = true;
                                self.inspect_upload(ctx, id, path);
                            }
                            Ok(None) => {}
                            Err(e) => u.info = Some(Err(e)),
                        }
                    }
                }
                Msg::UploadInspected(id, path, res) => {
                    if let Some(o) = &mut self.open
                        && o.game.id == id
                        && let Some(u) = &mut o.uploading
                        && u.path.as_ref() == Some(&path)
                    {
                        u.inspecting = false;
                        u.info = Some(res);
                    }
                }
                Msg::Saved(got) => {
                    if let Some(o) = &mut self.open {
                        o.saving = false;
                        match got {
                            Ok(game) => {
                                o.draft = draft_of(&game);
                                o.game = game;
                                o.editing = false;
                                o.error = None;
                            }
                            Err(e) => o.error = Some(e),
                        }
                    }
                    self.search(ctx);
                }
                Msg::PictureNames(id, got) => {
                    if let Some(o) = &mut self.open
                        && o.game.id == id
                        && let Some(c) = &mut o.choosing
                    {
                        c.names = Some(got);
                    }
                }
                Msg::Pictured(got) => {
                    if let Some(o) = &mut self.open {
                        match got {
                            Ok(game) if game.id == o.game.id => {
                                (o.game.cover, o.game.banner, o.game.hand_edited, o.game.updated_ms) = (game.cover, game.banner, game.hand_edited, game.updated_ms);
                                o.choosing = None;
                                o.error = None;
                            }
                            Ok(_) => {}
                            Err(e) => {
                                if let Some(c) = &mut o.choosing {
                                    c.busy = false;
                                }
                                o.error = Some(e);
                            }
                        }
                    }
                    self.search(ctx);
                }
                Msg::Deleted(id, got) => match got {
                    Ok((left, bad)) => {
                        if self.open.as_ref().is_some_and(|o| o.game.id == id) {
                            self.open = None;
                        }
                        self.deleted_asked = false;
                        self.said = Some(if left.is_empty() { (if bad { "Deleted and marked as bad: Nexus will not add it again unless you ask." } else { "Deleted. It can be added again." }.into(), false) } else { (format!("Deleted, but this could not be deleted on this PC: {left}"), true) });
                        self.search(ctx);
                    }
                    Err(e) => {
                        if let Some(o) = self.open.as_mut().filter(|o| o.game.id == id) {
                            o.saving = false;
                            o.error = Some(format!("Not deleted: {e}"));
                        }
                    }
                },
                Msg::AddedFrom(got) => match got {
                    Ok(r) => {
                        self.adding = None;
                        self.deleted_asked = false;
                        let r = *r;
                        self.open = Some(open_of(r.game));
                        self.said = Some((
                            if r.existed { "That page is already a game in your library: here it is.".into() } else { "Added. Its page is being read for the title, pictures, tags and downloads.".into() },
                            false,
                        ));
                        self.search(ctx);
                        self.read_tasks(ctx);
                    }
                    Err(e) => {
                        if self.adding.is_none() {
                            self.said = Some((e.clone(), true));
                        }
                        if let Some(a) = &mut self.adding {
                            a.busy = false;
                            // one you deleted as bad: the next press adds it all the same
                            a.deleted = e.contains(hyrust_api_types::DELETED_GAME).then(|| a.url.trim().to_string());
                            a.error = Some(e);
                        }
                    }
                },
                Msg::ManualLoaded(slot, got) => {
                    if let Some(m) = &mut self.manual {
                        match got {
                            Ok(list) => {
                                for (name, bytes, image) in list {
                                    if bytes.is_empty() {
                                        m.error = Some(format!("{name} could not be read"));
                                        continue;
                                    }
                                    let texture = image.map(|i| ctx.load_texture(format!("nexus-new-{slot}-{name}"), i, egui::TextureOptions::LINEAR));
                                    let picture = NewPicture::File { name, bytes, texture };
                                    if slot == 2 {
                                        if m.pictures[2].len() < 60 {
                                            m.pictures[2].push(picture);
                                        }
                                    } else {
                                        m.pictures[slot] = vec![picture];
                                    }
                                }
                            }
                            Err(e) => m.error = Some(e),
                        }
                    }
                }
                Msg::ManualAdded(got) => match got {
                    Ok((game, problems)) => {
                        self.manual = None;
                        let mut o = open_of(game);
                        if !problems.is_empty() {
                            o.error = Some(format!("The game was added, but not every picture: {}", problems.join("; ")));
                        }
                        self.open = Some(o);
                        self.search(ctx);
                    }
                    Err(e) => {
                        if let Some(m) = &mut self.manual {
                            m.busy = false;
                            m.error = Some(e);
                        }
                    }
                },
                Msg::Nothing => {}
                Msg::Tasks(got) => {
                    self.tasks_waiting = false;
                    if let Ok(list) = got {
                        let open_id = self.open.as_ref().map(|o| o.game.id);
                        let mut refresh_open = false;
                        for t in &list.tasks {
                            if let Some(oid) = open_id
                                && t.games.contains(&oid)
                                && t.state == NexusTaskState::Done
                                && self.tasks.iter().any(|prev| prev.id == t.id && prev.state != NexusTaskState::Done)
                            {
                                refresh_open = true;
                            }
                            if t.state == NexusTaskState::Running && t.kind == NexusTaskKind::Download {
                                let h = self.speeds.entry(t.id).or_default();
                                h.push(t.speed as f32);
                                if h.len() > 120 {
                                    h.remove(0);
                                }
                            }
                        }
                        self.speeds.retain(|id, _| list.tasks.iter().any(|t| t.id == *id && t.state == NexusTaskState::Running));
                        // a task seen running or queued that has now ended rings the bell
                        for t in &list.tasks {
                            let ended = matches!(t.state, NexusTaskState::Done | NexusTaskState::Failed);
                            let was = self.tasks.iter().find(|p| p.id == t.id).map(|p| p.state);
                            if !ended || !was.is_some_and(|w| !matches!(w, NexusTaskState::Done | NexusTaskState::Failed | NexusTaskState::Cancelled)) {
                                continue;
                            }
                            let download = t.kind == NexusTaskKind::Download;
                            if t.state == NexusTaskState::Done && !download && t.found == 0 {
                                continue;
                            }
                            use hyrust_api_types::NoticeKind;
                            let (kind, said) = match (t.state, download) {
                                (NexusTaskState::Failed, _) => (NoticeKind::Danger, format!("{} failed", t.title)),
                                (_, true) => (NoticeKind::Success, format!("{} downloaded to the server", t.title)),
                                _ => (NoticeKind::Success, format!("{} found {} new {}", t.title, t.found, if t.found == 1 { "release" } else { "releases" })),
                            };
                            let body = (t.state == NexusTaskState::Failed && !t.message.is_empty()).then(|| t.message.clone());
                            self.notices.push((format!("{}task-{}", crate::notices::NEXUS, t.id), kind, said, body, t.games.first().copied()));
                        }
                        self.tasks = list.tasks;
                        if refresh_open {
                            self.read_game(ctx);
                            self.search(ctx);
                        }
                    }
                }
                Msg::DeletedList(got) => match got {
                    Ok(list) => self.deleted = Some(list),
                    Err(e) => self.said = Some((e, true)),
                },
                Msg::Said(got) => {
                    self.said = Some(match got {
                        Ok(s) => (s, false),
                        Err(e) => (e, true),
                    });
                    self.tasks_waiting = false;
                    self.read_tasks(ctx);
                }
                Msg::GameNow(Ok(game)) => {
                    if let Some(o) = &mut self.open
                        && o.game.id == game.id
                    {
                        // what is being typed stays
                        if draft_of(&o.game) == o.draft {
                            o.draft = draft_of(&game);
                        }
                        o.game = game;
                        o.saving = false;
                    }
                }
                Msg::Place(id, asked, got) => {
                    if let Some(o) = &mut self.open
                        && o.game.id == id
                        && o.place_for == asked
                    {
                        match got {
                            Ok(p) => o.place = Some(p),
                            Err(e) => o.error = Some(e),
                        }
                    }
                }
                Msg::GameNow(Err(e)) => {
                    if let Some(o) = &mut self.open {
                        o.saving = false;
                        o.error = Some(e);
                    }
                }
                Msg::Sharing(got, saved) => match got {
                    Ok(s) => {
                        self.sharing_draft = s.clone();
                        self.sharing = Some(s);
                        if saved {
                            self.said = Some(("Sharing settings saved.".into(), false));
                        }
                    }
                    Err(e) => self.said = Some((e, true)),
                },
                Msg::FolderChosen(which, got) => match got {
                    Ok(Some(path)) => {
                        let path = path.to_string_lossy().into_owned();
                        match which {
                            Where::ThisPc => self.games_folder = path,
                            Where::Library => self.settings_draft.library = path,
                            Where::Archives => self.settings_draft.archives = path,
                            Where::Images => self.settings_draft.images = path,
                            Where::Storage => {}
                        }
                    }
                    Ok(None) => {}
                    Err(e) => self.said = Some((e, true)),
                },
                Msg::ServerFolders(path, got) => {
                    if let Some((_, picker)) = &mut self.browsing {
                        picker.take(path, got);
                    }
                }
                Msg::Settings(got) => match got {
                    Ok(s) => {
                        self.settings_draft = settings_draft(&s);
                        self.settings = Some(s);
                        if self.said.as_ref().is_some_and(|(said, _)| said == "Saving\u{2026}") {
                            self.said = Some(("Settings saved.".into(), false));
                        }
                    }
                    Err(e) => self.said = Some((e, true)),
                },
                Msg::Picture(name, image) => {
                    self.loading.remove(&name);
                    let picture = match image {
                        Some(image) => {
                            let veil = ctx.load_texture(format!("nexus-veil-{name}"), Scope::Nexus.veil(&image), egui::TextureOptions::LINEAR);
                            Picture::Ready(ctx.load_texture(format!("nexus-{name}"), image, egui::TextureOptions::LINEAR), veil)
                        }
                        None => Picture::Missing,
                    };
                    self.pictures.insert(name, picture);
                }
            }
        }
    }

    /// A kept picture's texture: asked for the first time it is wanted.
    fn picture(&mut self, ctx: &Context, name: &str, veiled: bool) -> Option<(egui::TextureId, egui::Vec2)> {
        if name.is_empty() || name.contains("://") {
            return None;
        }
        match self.pictures.get(name) {
            Some(Picture::Ready(t, veil)) => {
                let t = if veiled { veil } else { t };
                Some((t.id(), t.resolution_vec2()))
            }
            Some(_) => None,
            None if self.loading.len() < LOADING_AT_ONCE => {
                self.pictures.insert(name.to_string(), Picture::Loading);
                self.loading.insert(name.to_string());
                let name = name.to_string();
                self.run(ctx, move |c| {
                    let image = c.game_image(&name).ok().and_then(|b| crate::search::decode(&b));
                    Msg::Picture(name, image)
                });
                None
            }
            None => {
                ctx.request_repaint_after(Duration::from_millis(100));
                None
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, space: Rect) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        for (id, title, why) in local::take_not_started() {
            match &mut self.open {
                Some(o) if o.game.id == id => o.error = Some(why),
                _ => self.error = Some(format!("{}: {why}", name_of(id, &title))),
            }
        }
        // the settings say whether storage is used, which every page needs
        if !self.settings_asked {
            self.settings_asked = true;
            self.run(&ctx, |c| Msg::Settings(c.nexus_settings().map_err(|e| e.to_string())));
        }
        let t = kit::tokens(&ctx);
        // stream mode: blurred copies are made again at a new strength, and
        // words said before it came on may name a game
        let veil = Scope::Nexus.epochs().1;
        if veil != self.veil_seen {
            self.veil_seen = veil;
            self.pictures.retain(|_, p| !matches!(p, Picture::Ready(..)));
        }
        let on = Scope::Nexus.mode().on();
        if on && !self.stream_was {
            (self.said, self.error) = (None, None);
        }
        self.stream_was = on;
        // the page of a game that is hidden now is left, once that is known
        if self.open.as_ref().is_some_and(|o| hidden(o.game.id)) && Scope::Nexus.hide_ready() {
            self.open = None;
        }
        // a search runs a moment after typing stops
        if let Some(at) = self.typed_at {
            if at.elapsed() > Duration::from_millis(300) {
                self.typed_at = None;
                if self.asked.as_ref() != Some(&self.wanted()) {
                    self.search(&ctx);
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(120));
            }
        }
        // the queue is read while it shows, faster while something runs
        {
            let busy = self.active() > 0;
            let every = Duration::from_secs(if busy { 2 } else { 15 });
            if self.tasks_at.is_none_or(|at| at.elapsed() >= every) {
                self.read_tasks(&ctx);
            }
            ctx.request_repaint_after(if busy { Duration::from_millis(500) } else { every });
        }
        // a job here that finished: its game is read again
        let mut finished = false;
        for j in local::jobs() {
            let was = self.local_seen.insert(j.id, j.state);
            if was.is_some_and(|w| w != j.state) && matches!(j.state, local::State::Done | local::State::Failed | local::State::Cancelled) {
                finished = true;
                use hyrust_api_types::NoticeKind;
                let (kind, said) = match j.state {
                    local::State::Done => (NoticeKind::Success, format!("{}: {} finished", j.title, j.what)),
                    local::State::Failed => (NoticeKind::Danger, format!("{}: {} failed", j.title, j.what)),
                    _ => (NoticeKind::Info, format!("{}: {} cancelled", j.title, j.what)),
                };
                let body = (j.state == local::State::Failed && !j.message.is_empty()).then(|| j.message.clone());
                self.notices.push((format!("{}job-{}", crate::notices::NEXUS, j.id), kind, said, body, Some(j.game)));
            }
        }
        if finished {
            self.read_game(&ctx);
            self.search(&ctx);
        }
        let inner = Rect::from_min_max(space.min + vec2(24.0, 6.0), space.max - vec2(24.0, 8.0));
        if self.open.is_some() {
            // a game's page runs edge to edge: its banner is the page's top
            ui.scope_builder(UiBuilder::new().max_rect(space), |ui| self.game_page(ui, &t));
            self.dialogs(&ctx, &t);
            crate::translate::overlay(ui, &t, space);
            return;
        }
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            if self.settings_view {
                self.settings_page(ui, &t);
            } else if self.collections_view {
                self.collections_page(ui, &t);
            } else if self.downloads_view {
                self.downloads_page(ui, &t);
            } else {
                self.library_page(ui, &t);
            }
        });
        self.dialogs(&ctx, &t);
        crate::translate::overlay(ui, &t, space);
    }

    // ------------------------------------------------------------ library

    fn header(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            let r = Field::new(&mut self.text).hint("Search title or developer").width(220.0).show(ui);
            if r.changed() {
                self.typed_at = Some(Instant::now());
            }
            let r = Field::new(&mut self.terms).hint("Filter tags (e.g. engine:renpy -collection:later)").width(300.0).id(Id::unique("nexus-terms")).show(ui);
            let took = self.suggest.under(&ctx, &r, &mut self.terms, Sep::Space, true);
            if r.changed() || took {
                self.typed_at = Some(Instant::now());
            }
            if kit::segmented(ui, "nexus-filter", &mut self.filter, &FILTERS) {
                self.search(&ctx);
            }
            // any number of these: a press turns one on or off
            let pc = local::this_pc();
            let mut held = [0usize; 3];
            for g in self.list.iter().flat_map(|l| &l.games).filter(|g| !hidden(g.id)) {
                for (n, p) in held.iter_mut().zip(places_of(g, &pc)) {
                    *n += p as usize;
                }
            }
            for (i, (label, hint)) in PLACES.iter().enumerate() {
                let words = format!("{label} ({})", held[i]);
                if ui.add(Button::new(&words).on(self.places[i])).on_hover_text(*hint).clicked() {
                    self.places[i] = !self.places[i];
                }
            }
            let names: Vec<&str> = SORTS.iter().map(|s| s.0).collect();
            if kit::select(ui, "nexus-sort", &mut self.sort, &names, 170.0) {
                self.search(&ctx);
            }
            let picking = self.selecting || !self.picked.is_empty();
            if ui.add(Button::new("Select").on(picking)).on_hover_text("Pick several games to change together, such as putting them in a collection. Ctrl+click and Shift+click pick too.").clicked() {
                self.selecting = !picking;
                if picking {
                    self.picked.clear();
                    self.anchor = None;
                }
            }
            if ui.add(Button::new("Add game").primary()).clicked() {
                self.adding = Some(Adding::default());
            }
        });
        if let Some(e) = &self.error {
            wrapped(ui, e, 12.5, t.danger);
        }
    }

    fn library_page(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.add_space(10.0);
        self.header(ui, t);
        ui.add_space(10.0);
        let Some(mut list) = self.list.clone() else {
            kit::empty(ui, "Loading games\u{2026}");
            return;
        };
        if !Scope::Nexus.hide_ready() {
            kit::empty(ui, "Loading games\u{2026}");
            return;
        }
        let had = list.games.len();
        list.games.retain(|g| !hidden(g.id));
        if had > 0 && list.games.is_empty() {
            kit::empty(ui, "Stream mode hides every game here");
            return;
        }
        if self.places != [false; 3] {
            let pc = local::this_pc();
            list.games.retain(|g| in_places(self.places, places_of(g, &pc)));
        }
        if list.games.is_empty() {
            let searching = !self.text.trim().is_empty() || !self.terms.trim().is_empty() || self.filter != 0 || self.places != [false; 3];
            if searching {
                kit::empty(ui, "No matching games");
            } else {
                kit::card(ui, 16.0, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    kit::say(ui, "No games yet", 14.0, BOLD, t.text);
                    note(ui, "Click \u{201c}Add game\u{201d} to add one from its page or by hand.", t);
                });
            }
            return;
        }
        let ctx = ui.ctx().clone();
        if self.selecting || !self.picked.is_empty() {
            self.pick_bar(ui, &ctx, t, &list.games);
            ui.add_space(8.0);
        }
        let mut chosen = None;
        let mut fav_toggle: Option<(u64, bool)> = None;
        kit::scroll::page(ui, "nexus-grid", |ui| {
            let full_w = ui.available_width();
            let width = (full_w - 2.0 * GRID_PAD).max(CARD_W);
            let columns = ((width + GAP) / (CARD_W + GAP)).floor().max(1.0) as usize;
            // the cards share the row's spare room, so the grid is flush both sides
            let card_w = ((width - GAP * (columns as f32 - 1.0)) / columns as f32).min(CARD_W * 1.4);
            let cover_h = card_w * 4.0 / 3.0;
            let row_h = cover_h + CAPTION_H + GAP;
            let rows = list.games.len().div_ceil(columns);
            let (area, _) = ui.allocate_exact_size(vec2(full_w, rows as f32 * row_h + GRID_PAD * 2.0), egui::Sense::hover());
            let seen = ui.clip_rect();
            for (i, g) in list.games.iter().enumerate() {
                let (row, col) = (i / columns, i % columns);
                let at = pos2(area.left() + GRID_PAD + col as f32 * (card_w + GAP), area.top() + GRID_PAD + row as f32 * row_h);
                let rect = Rect::from_min_size(at, vec2(card_w, cover_h + CAPTION_H));
                if !seen.intersects(rect.expand(cover_h)) {
                    continue;
                }
                let (resp, toggle_fav) = self.card(ui, &ctx, t, g, rect, cover_h);
                if resp.secondary_clicked()
                    && let Some(at) = resp.interact_pointer_pos()
                {
                    kit::open_about(&ctx, card_menu_id(), at, g.clone());
                }
                if toggle_fav {
                    fav_toggle = Some((g.id, !g.favourite));
                } else if resp.clicked() {
                    // Shift picks from the last game picked to this one, Ctrl
                    // this one; while games are picked, so does a plain click
                    let keys = ui.input(|i| i.modifiers);
                    let from = self.anchor.filter(|_| keys.shift).and_then(|a| list.games.iter().position(|x| x.id == a));
                    if let Some(from) = from {
                        self.picked.extend(list.games[from.min(i)..=from.max(i)].iter().map(|x| x.id));
                    } else if keys.command || keys.shift || self.selecting || !self.picked.is_empty() {
                        if !self.picked.remove(&g.id) {
                            self.picked.insert(g.id);
                        }
                        self.anchor = Some(g.id);
                    } else {
                        chosen = Some(g.id);
                    }
                }
            }
            ui.add_space(40.0);
        });
        if let Some((id, next)) = fav_toggle {
            if let Some(list) = &mut self.list
                && let Some(card) = list.games.iter_mut().find(|c| c.id == id)
            {
                card.favourite = next;
            }
            let body = GameBody { favourite: Some(next), ..Default::default() };
            self.run(&ctx, move |c| Msg::Favourited(id, c.edit_game(id, &body, Some(crate::shell::client_id())).map_err(|e| e.to_string())));
        }
        if let Some(id) = chosen {
            self.run(&ctx, move |c| Msg::Opened(c.game(id).map_err(|e| e.to_string())));
        }
    }

    fn card(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, g: &GameCard, rect: Rect, cover_h: f32) -> (egui::Response, bool) {
        let cover = Rect::from_min_size(rect.min, vec2(rect.width(), cover_h));
        let blurred = veiled(g.id);
        let picked = self.picked.contains(&g.id);
        let picture = self.picture(ctx, &g.cover, blurred);
        let dark = t.mode == kit::Mode::Dark;
        // Look up the previous frame's hover blend so the glow behind the cover
        // blooms smoothly without a one-frame layout lag.
        let hover_id = Id::unique(("nexus-warm", g.id));
        let prev_warm = ctx.data(|d| d.get_temp::<f32>(hover_id.with("last"))).unwrap_or(0.0);
        if g.favourite {
            let glow_painter = ui.painter_at(cover.expand(30.0));
            kit::paint::shimmer_glow(&glow_painter, cover, 14.0, 18.0 + 6.0 * prev_warm, 0.76 + 0.22 * prev_warm, g.id as f32, dark);
        }
        let mut response = ui
            .scope_builder(UiBuilder::new().max_rect(cover), |ui| {
                kit::thumb_cell(ui, cover.size(), kit::Cell { picture, inbox: false, selected: picked, banner: None, duration: None, crop: true, note: None })
            })
            .inner;
        let painter = ui.painter_at(rect.expand(6.0));
        // No cover: an intentional atmospheric card with title, developer & subtle watermark
        let missing = picture.is_none() && (g.cover.is_empty() || matches!(self.pictures.get(&g.cover), Some(Picture::Missing)));
        if missing {
            if blurred {
                paint_placeholder_cover(&painter, ctx, t, cover.shrink(2.0), "", "");
            } else {
                paint_placeholder_cover(&painter, ctx, t, cover.shrink(2.0), &g.title, &g.developer);
            }
        }
        let here = !g.installed_on.is_empty() && g.installed_on.eq_ignore_ascii_case(&local::this_pc());
        let job = local::jobs().into_iter().find(|j| j.game == g.id && matches!(j.state, local::State::Queued | local::State::Running));
        let playing = local::playing(g.id).is_some();
        let knob = match (&job, playing) {
            (_, true) => Knob::Playing,
            (Some(j), false) => Knob::Busy((j.total > 0).then(|| j.done as f32 / j.total as f32)),
            (None, false) if local::updating(g.id).is_some() => Knob::Busy(None),
            (None, false) if here => Knob::Play,
            (None, false) if g.archives > 0 || g.has_folder => Knob::Install,
            // Not downloaded yet: show a crisp Download button that opens the game's page.
            (None, false) if self.storage_on() => Knob::Send,
            (None, false) => Knob::Fetch,
        };
        // Interactive areas over the cover: favourite heart (top-right) and play/download button (center).
        let fav_center = cover.right_top() + vec2(-18.0, 18.0);
        let fav_rect = Rect::from_center_size(fav_center, vec2(28.0, 28.0));
        let fav_resp = ui.interact(fav_rect, Id::unique(("nexus-fav", g.id)), Sense::click());
        let r = (cover.width() * 0.13).clamp(18.0, 24.0).round();
        let quick = ui.interact(Rect::from_center_size(cover.center(), Vec2::splat(r * 2.0 + 6.0)), Id::unique(("nexus-quick", g.id)), Sense::click());
        let caption = Rect::from_min_max(cover.left_bottom(), rect.right_bottom());
        let cap_resp = ui.interact(caption, Id::unique(("nexus-caption", g.id)), Sense::click());
        let card_hovered = response.hovered() || fav_resp.hovered() || cap_resp.hovered() || quick.hovered();
        let warm = ctx.animate_bool_with_time(hover_id, card_hovered, 0.18);
        ctx.data_mut(|d| d.insert_temp(hover_id.with("last"), warm));
        let press = ctx.animate_bool_with_time(Id::unique(("nexus-press", g.id)), quick.hovered(), 0.12);
        let fav_hover = ctx.animate_bool_with_time(Id::unique(("nexus-fav-h", g.id)), fav_resp.hovered(), 0.12);

        // Subtle dark scrim on hover (or at the foot when bottom pills show) so overlays read cleanly on any art.
        let inner = cover.shrink(2.0);
        let has_bottom = !g.engine.is_empty() || here || g.rating > 0.0;
        if warm > 0.01 {
            painter.rect_filled(inner, 12.0, Color32::from_black_alpha((warm * 56.0).round() as u8));
        }
        if has_bottom || warm > 0.01 {
            let scrim_h = (inner.height() * 0.34).clamp(46.0, 84.0);
            let scrim = Rect::from_min_max(pos2(inner.left(), inner.bottom() - scrim_h), inner.max);
            let bot_a = ((if has_bottom { 155.0 } else { 0.0 }) + warm * 45.0).min(195.0).round() as u8;
            let bot = Color32::from_black_alpha(bot_a);
            kit::paint::gradient_corners(&painter, scrim, [0.0, 0.0, 12.0, 12.0], |p| {
                let f = ((p.y - scrim.top()) / scrim.height().max(1.0)).clamp(0.0, 1.0);
                kit::paint::lerp(Color32::TRANSPARENT, bot, f * f * (3.0 - 2.0 * f))
            });
        }

        // Being translated with the overlay put away: the cover fills from
        // the foot up in the stage's colour, so how far it is shows at a glance.
        if let Some((colour, share)) = crate::translate::card_progress(g.id) {
            paint_card_progress(&painter, ctx, inner, g.id, colour, share, 1.0 - warm);
        }

        // Top-left status badge: PLAYING or UPDATE (Nexus accent gradient),
        // then whether the cheat panel comes with it.
        let mut tx = cover.left() + 10.0;
        if playing || g.update {
            tx = paint_status_pill(&painter, ctx, t, pos2(tx, cover.top() + 10.0), if playing { "PLAYING" } else { "UPDATE" }) + 5.0;
        }
        if here && !g.installed_in.is_empty() && crate::nexus_update::has(ctx, std::path::Path::new(&g.installed_in)).cheats {
            paint_accent_pill(&painter, ctx, t, pos2(tx, cover.top() + 29.0), "cheats");
        }

        // Bottom-left metadata pills: engine + ready.
        let mut bx = inner.left() + 8.0;
        let by = inner.bottom() - 8.0;
        if here {
            bx = paint_accent_pill(&painter, ctx, t, pos2(bx, by), "ready") + 5.0;
        }
        if !g.engine.is_empty() {
            let eng = pretty_engine(&g.engine);
            let max_w = (inner.right() - bx - if g.rating > 0.0 { 58.0 } else { 10.0 }).max(0.0);
            if max_w > 34.0 {
                paint_glass_pill(&painter, ctx, pos2(bx, by), &eng, max_w);
            }
        }
        // Bottom-right rating badge with crisp star icon.
        if g.rating > 0.0 {
            paint_rating_pill(&painter, ctx, pos2(inner.right() - 8.0, by), g.rating);
        }

        // Iridescent border hugging the cover frame when favourited.
        if g.favourite {
            kit::paint::shimmer_border(&painter, cover.shrink(1.0), 13.5, 1.5, 0.70 + 0.25 * warm, g.id as f32, dark);
        }

        // Picked: the whole cover tinted and ringed in the selection's blue.
        if picked {
            painter.rect_filled(inner, 12.0, t.select().gamma_multiply(0.18));
            painter.rect_stroke(cover.shrink(1.0), 13.5, egui::Stroke::new(2.5, t.select()), egui::StrokeKind::Inside);
        }

        // Top-right favourite toggle button: clean frosted disc with filled heart when favourited,
        // fades in cleanly on hover when not favourited.
        if g.favourite || warm > 0.01 {
            let show = if g.favourite { 1.0 } else { warm };
            paint_fav_badge(&painter, ctx, fav_center, g.favourite, show, fav_hover, g.id as f32, dark);
        }
        let fav_resp = fav_resp.on_hover_text(if g.favourite { "Remove from favorites" } else { "Add to favorites" });
        if fav_resp.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // Center quick action button: Play if downloaded here, Download if not — shown only on hover
        // (while active installs and running games stay visible).
        let visible = match knob {
            Knob::Busy(_) | Knob::Playing => 1.0,
            Knob::Play | Knob::Install | Knob::Fetch | Knob::Send => warm,
        };
        if visible > 0.01 {
            paint_knob(&painter, t, cover.center(), r, knob, visible, press);
        }
        let quick = quick.on_hover_text(match knob {
            Knob::Play => "Play",
            Knob::Install => "Install from the server",
            Knob::Fetch => "Open game page to download",
            Knob::Send => "Open game page to upload its files to storage",
            Knob::Busy(_) => "In progress",
            Knob::Playing => "Running",
        });
        if quick.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if quick.clicked() {
            let id = g.id;
            match knob {
                Knob::Play | Knob::Install => {
                    let play = knob == Knob::Play;
                    self.run(ctx, move |c| Msg::Quick(play, c.game(id).map_err(|e| e.to_string())));
                }
                _ => response |= quick.clone(),
            }
        }

        // Caption under the cover: properly truncated title, then developer · version · playtime.
        let under = cover.left_bottom() + vec2(2.0, 8.0);
        let caption = |words: &str, size: f32, weight: f32, color: Color32, at: Pos2| {
            if blurred {
                kit::text::smudge(&painter, at, &kit::text::clipped(ctx, words, size, weight, color, 1.3, rect.width() - 4.0, 1), color);
            } else {
                paint_truncated(&painter, words, size, weight, color, at, rect.width() - 4.0);
            }
        };
        caption(&g.title, 13.5, SEMIBOLD, t.text, under);
        let ver = if !g.your_version.is_empty() && g.update && !g.version.is_empty() {
            format!("{} \u{2192} {}", g.your_version, g.version)
        } else if !g.your_version.is_empty() {
            g.your_version.clone()
        } else {
            g.version.clone()
        };
        let played = short_hours(g.play_seconds);
        let line2 = [g.developer.as_str(), ver.as_str(), played.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" \u{b7} ");
        if !line2.is_empty() {
            caption(&line2, 12.0, REGULAR, t.muted, under + vec2(0.0, 20.0));
        }

        response |= cap_resp;
        if response.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        (response, fav_resp.clicked())
    }

    // ------------------------------------------------------------ game page

    /// A game's page: persistent action bar across the top (never scrolls
    /// away), banner fading into the page, cover overlapping the seam, play
    /// row, and two-column cards below.
    fn game_page(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let Some(mut o) = self.open.take() else { return };
        let mut back = false;
        let id = o.game.id;
        if hidden(id) {
            // what the lists catch is still being asked: nothing shows till then
            kit::empty(ui, "Loading\u{2026}");
            self.open = Some(o);
            return;
        }
        if veiled(id) {
            let back = self.veiled_page(ui, &ctx, t, &mut o);
            self.open = (!back).then_some(o);
            return;
        }
        // where its files are, asked again whenever the game changes
        let place_for = format!("{}|{}|{}", o.game.folder, o.game.updated_ms, o.game.size_bytes);
        if o.place_for != place_for {
            o.place_for = place_for.clone();
            self.run(&ctx, move |c| Msg::Place(id, place_for, c.game_place(id).map_err(|e| e.to_string())));
        }
        let checking = self.tasks.iter().any(|k| {
            k.games.contains(&id)
                && k.kind == NexusTaskKind::Check
                && matches!(k.state, NexusTaskState::Queued | NexusTaskState::Running)
        });
        let has_sources = !o.game.sources.is_empty();
        // an RPG Maker game on this PC can be translated
        let here_folder = local::installed_here(&o.game).map(|i| std::path::PathBuf::from(&i.folder));
        let rpgm = here_folder.as_ref().is_some_and(|f| {
            let seen = crate::translate::found(&ctx, f);
            o.game.engine == "rpgm" || matches!(seen, Some(hyrust_localize::source::Found::Rpgm(_) | hyrust_localize::source::Found::OlderRpgm))
        });
        // Persistent top bar above the scroll region so Library, Add game,
        // Refetch metadata, and Edit are always visible regardless of scroll position.
        let top_bar_frame = egui::Frame::NONE
            .fill(t.canvas)
            .inner_margin(egui::Margin { left: EDGE as i8, right: EDGE as i8, top: 8, bottom: 8 });
        let bar_resp = top_bar_frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if ui.add(Button::new("Library").icon(&kit::icon::BACK)).clicked() {
                    back = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if o.editing {
                        if ui.add(Button::new("Delete").danger().enabled(!o.saving)).clicked() {
                            o.deleting = true;
                        }
                        if ui.add(Button::new("Cancel").enabled(!o.saving)).clicked() {
                            o.draft = draft_of(&o.game);
                            o.editing = false;
                        }
                        let dirty = draft_of(&o.game) != o.draft;
                        if ui.add(Button::new(if o.saving { "Saving\u{2026}" } else { "Save" }).primary().enabled(dirty && !o.saving)).clicked() {
                            o.saving = true;
                            let body = body_of(&draft_of(&o.game), &o.draft);
                            self.run(&ctx, move |c| Msg::Saved(c.edit_game(id, &body, Some(crate::shell::client_id())).map_err(|e| e.to_string())));
                        }
                    } else {
                        if ui.add(Button::new("Edit").icon(&kit::icon::EDIT)).on_hover_text("Edit game details, tags, and URLs").clicked() {
                            o.editing = true;
                        }
                        if ui.add(Button::new("Collections")).on_hover_text("Put this game in a collection, or take it out of one").clicked() {
                            self.collect(&ctx, Collecting::of(&o.game));
                        }
                        if let Some(folder) = &here_folder
                            && ui.add(Button::new("Open folder").icon(&kit::icon::FOLDER)).on_hover_text("Open the game's folder on this PC").clicked()
                        {
                            o.error = show_folder(&local::home(folder).to_string_lossy()).err();
                        }
                        if rpgm && let Some(folder) = &here_folder {
                            let running = crate::translate::busy_with();
                            let playing = local::any_playing();
                            let can = !playing && running.is_none() && !local::busy_with(id);
                            let label = if running == Some(id) { "Translating\u{2026}" } else { "Translate" };
                            let hint = if playing {
                                "Close the game first: translating needs the graphics card"
                            } else if running.is_some_and(|g| g != id) {
                                "Another game is being translated"
                            } else if running == Some(id) {
                                "Being translated"
                            } else if local::busy_with(id) {
                                "Wait for the game's files to finish changing"
                            } else {
                                "Translate the game from Japanese with the local Ollama, into a copy beside it: the game itself is not changed"
                            };
                            if ui.add(Button::new(label).icon(&kit::icon::LANGUAGES).enabled(can)).on_hover_text(hint).clicked() {
                                o.error = self.translate(&ctx, &o.game, folder, false).err();
                            }
                            if crate::translate::begun(id) && running != Some(id) && ui.add(Button::new("Start over").icon(&kit::icon::REFRESH).enabled(can)).on_hover_text(if can { "Translate the whole game again from the beginning" } else { hint }).clicked() {
                                self.over_ask = Some((o.game.clone(), folder.clone()));
                            }
                        }
                        if has_sources {
                            let label = if checking { "Refetching\u{2026}" } else { "Refetch metadata" };
                            if ui
                                .add(Button::new(label).icon(&kit::icon::REFRESH).enabled(!checking))
                                .on_hover_text("Re-read source URLs to refresh images, description, tags, and releases")
                                .clicked()
                            {
                                self.run(&ctx, move |c| Msg::Said(c.nexus_refetch(vec![id]).map(|k| queued(&k)).map_err(|e| e.to_string())));
                            }
                        }
                    }
                });
            });
        });
        ui.painter().line_segment(
            [bar_resp.response.rect.left_bottom(), bar_resp.response.rect.right_bottom()],
            egui::Stroke::new(1.0, t.line),
        );

        kit::scroll::page(ui, ("nexus-game", o.game.id), |ui| {
            let wide = ui.available_width() >= 1000.0;
            self.top_of_page(ui, &ctx, t, &mut o);
            // the cards, inside the page's edges
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(EDGE as i8, 0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 14.0;
                if let Some(e) = &o.error {
                    wrapped(ui, e, 12.5, t.danger);
                }
                let width = ui.available_width();
                if wide {
                    let side = 380.0_f32.min(width * 0.36);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 20.0;
                        ui.allocate_ui_with_layout(vec2(width - side - 20.0, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 14.0;
                            self.main_cards(ui, &ctx, t, &mut o);
                        });
                        ui.allocate_ui_with_layout(vec2(side, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.set_max_width(side);
                            ui.spacing_mut().item_spacing.y = 14.0;
                            self.side_cards(ui, &ctx, t, &mut o);
                        });
                    });
                } else {
                    self.main_cards(ui, &ctx, t, &mut o);
                    self.side_cards(ui, &ctx, t, &mut o);
                }
                ui.add_space(48.0);
            });
        });
        self.gallery_viewer(&ctx, t, &mut o);
        self.upload_dialog(&ctx, t, &mut o);
        self.picture_chooser(&ctx, t, &mut o);
        if o.deleting {
            let head = format!("Delete \u{201c}{}\u{201d}?", name_of(o.game.id, &o.game.title));
            let ((yes, no), dismissed) = kit::dialog(&ctx, Id::unique("nexus-delete"), 480.0, &head, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                kit::paragraph(ui, "This deletes the game and its files for good:");
                for line in delete_lines(&o.game, o.place.as_ref()) {
                    kit::paragraph(ui, &format!("\u{2022} {line}"));
                }
                if !o.game.disliked {
                    kit::paragraph(ui, "You can add it again later, from its page or an import.");
                }
                if o.game.disliked {
                    kit::paragraph(ui, "It is marked Disliked, so Nexus will remember it as a bad game and refuse to add it again. Settings \u{2192} Deleted games can undo this.");
                } else {
                    kit::checkbox(ui, &mut o.deleting_bad, "It is a bad game: do not add it again").on_hover_text("Nexus then refuses to add it again: from its page, a friend's library or an import. Settings \u{2192} Deleted games can undo this.");
                }
                ui.horizontal(|ui| (ui.add(Button::new("Delete").danger()).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
            });
            if yes {
                let (id, game, bad) = (o.game.id, o.game.clone(), o.deleting_bad || o.game.disliked);
                (o.saving, o.error) = (true, None);
                self.run(&ctx, move |c| Msg::Deleted(id, local::delete_everywhere(c, &game, bad).map(|left| (left, bad))));
            }
            if yes || no || dismissed {
                (o.deleting, o.deleting_bad) = (false, false);
            }
        }
        if back {
            self.open = None;
        } else {
            self.open = Some(o);
        }
    }

    /// The top of a game's page: the banner with the cover over its foot,
    /// the play row beside it, and Uninstall under Play.
    fn top_of_page(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, o: &mut Open) {
        let id = o.game.id;
        let full = ui.available_width();
        let wide = full >= 1000.0;
        let hero_h = (full * 0.22).clamp(160.0, 270.0).round();
        let (hero, hero_resp) = ui.allocate_exact_size(vec2(full, hero_h), Sense::hover());
        let cover_w = if wide { 176.0 } else { 132.0 };
        let cover_h = (cover_w * 4.0 / 3.0_f32).round();
        let cover = Rect::from_min_size(pos2(hero.left() + EDGE, hero.bottom() - (cover_h * 0.62).round()), vec2(cover_w, cover_h));
        // the room under the banner the cover and the play row reach into
        let below = (cover.bottom() - hero.bottom()).max(PLAY_H + 10.0 + UNDER_GAP + PLAY_H) + 22.0;
        ui.allocate_exact_size(vec2(full, below), Sense::hover());
        self.hero(ui, ctx, t, o, hero, &hero_resp, cover);
        // the play row, beside the cover under the banner
        let row = Rect::from_min_max(pos2(cover.right() + 22.0, hero.bottom() + 6.0), pos2(hero.right() - EDGE, hero.bottom() + 6.0 + PLAY_H));
        let mut row_ui = ui.new_child(UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let play = self.play_row(&mut row_ui, ctx, t, o);
        // under the play button, the same size: uninstall, when the game is on this PC
        if local::installed_here(&o.game).is_some() {
            let at = Rect::from_min_size(pos2(play.left(), play.bottom() + UNDER_GAP), play.size());
            let mut under = ui.new_child(UiBuilder::new().max_rect(at).layout(egui::Layout::left_to_right(egui::Align::Center)));
            let can = !local::busy_with(id) && local::playing(id).is_none();
            if uninstall_button(&mut under, t, play.width(), can).on_hover_text("Delete the game from this PC. Your save files are kept, and put back when you install it again").clicked() {
                self.ask_uninstall(ctx, o.game.clone());
            }
        }
    }

    /// The page of a game stream mode blurs: the banner, cover and gallery
    /// blurred, Play and what says nothing of which game it is. The rest
    /// (its words, tags, files, sources and the editor) is not drawn at
    /// all. Gives whether Library was pressed.
    fn veiled_page(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, o: &mut Open) -> bool {
        let id = o.game.id;
        let mut back = false;
        let bar = egui::Frame::NONE.fill(t.canvas).inner_margin(egui::Margin { left: EDGE as i8, right: EDGE as i8, top: 8, bottom: 8 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                back = ui.add(Button::new("Library").icon(&kit::icon::BACK)).clicked();
                note(ui, "Blurred by stream mode", t);
            });
        });
        ui.painter().line_segment([bar.response.rect.left_bottom(), bar.response.rect.right_bottom()], egui::Stroke::new(1.0, t.line));
        kit::scroll::page(ui, ("nexus-game-veiled", id), |ui| {
            self.top_of_page(ui, ctx, t, o);
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(EDGE as i8, 0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 14.0;
                if o.error.is_some() {
                    wrapped(ui, "Something went wrong: turn stream mode off to read what.", 12.5, t.danger);
                }
                let width = ui.available_width();
                kit::card(ui, 16.0, |ui| {
                    ui.set_width(width - 34.0);
                    ui.spacing_mut().item_spacing.y = 8.0;
                    kit::say(ui, "This game is blurred", 14.0, BOLD, t.text);
                    note(ui, "Its title, description, notes, tags, files and links are not shown, and it cannot be edited, while stream mode blurs it. Turn stream mode off in the status bar, or change its lists in Settings.", t);
                });
                self.gallery_card(ui, ctx, t, o, width);
                ui.add_space(48.0);
            });
        });
        self.gallery_viewer(ctx, t, o);
        back
    }

    /// The banner across the top fading into the page, the cover over the
    /// seam, and the title on the banner's faded foot. A picture dropped on
    /// the cover becomes the cover; anywhere else on the banner, the banner.
    #[allow(clippy::too_many_arguments)]
    fn hero(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, o: &mut Open, hero: Rect, hero_resp: &egui::Response, cover: Rect) {
        let painter = ui.painter_at(hero.union(cover).expand(24.0));
        let blurred = veiled(o.game.id);
        let banner = banner_of(&o.game).and_then(|name| self.picture(ctx, &name, blurred));
        match banner {
            Some(picture) => fill_cropped(&painter, hero, picture, 0.3),
            // no picture yet: the accent, softly
            None => kit::paint::gradient(&painter, hero, 0.0, 135.0, t.grad.0.gamma_multiply(0.55), t.card),
        }
        // darker under the bar at the top, so its buttons read on any picture
        fade(&painter, Rect::from_min_size(hero.min, vec2(hero.width(), 90.0)), Color32::from_black_alpha(110), Color32::TRANSPARENT);
        // the banner gives way to the page over its lower part
        let seam = Rect::from_min_max(pos2(hero.left(), hero.top() + hero.height() * 0.35), hero.max);
        fade(&painter, seam, Color32::TRANSPARENT, t.canvas);
        // the cover, over the seam, with a multicolored favourite glow (or shadow) under it
        let dark = t.mode == kit::Mode::Dark;
        if o.draft.favourite {
            kit::paint::shimmer_glow(&painter, cover, 14.0, 24.0, 0.90, o.game.id as f32, dark);
        } else {
            kit::paint::shadow(&painter, cover, 14.0, t.shadow_pop);
        }
        let picture = self.picture(ctx, &o.game.cover.clone(), blurred);
        let cover_resp = kit::thumb_cell(&mut ui.new_child(UiBuilder::new().max_rect(cover)), cover.size(), kit::Cell { picture, inbox: false, selected: false, banner: None, duration: None, crop: true, note: None });
        if picture.is_none() {
            if blurred {
                paint_placeholder_cover(&painter, ctx, t, cover.shrink(2.0), "", "");
            } else {
                paint_placeholder_cover(&painter, ctx, t, cover.shrink(2.0), &o.game.title, &o.game.developers.join(", "));
            }
        }
        if o.draft.favourite {
            kit::paint::shimmer_border(&painter, cover.shrink(1.0), 13.5, 2.0, 0.95, o.game.id as f32, dark);
        }
        // the title and who made it, on the faded foot of the banner
        let left = cover.right() + 22.0;
        let room = hero.right() - EDGE - left;
        let title = kit::text::wrapped(ctx, &o.game.title, 30.0, BOLD, t.text, 1.15, room.max(100.0));
        let eng = if o.game.engine.is_empty() { String::new() } else { pretty_engine(&o.game.engine) };
        let by = [o.game.developers.join(", "), eng].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{b7} ");
        let by = kit::text::line(ctx, &by, 13.5, SEMIBOLD, t.text_soft, 1.3);
        let has_sites = !o.game.sources.is_empty() && !blurred;
        let sites_h = if has_sites { 26.0 } else { 0.0 };
        let top = hero.bottom() - 12.0 - sites_h - by.size().y - 4.0 - title.size().y;
        if !blurred {
            painter.galley(pos2(left, top + 1.5), kit::text::wrapped(ctx, &o.game.title, 30.0, BOLD, Color32::from_black_alpha(140), 1.15, room.max(100.0)), Color32::BLACK);
        }
        kit::text::put(&painter, pos2(left, top), title.clone(), t.text, blurred);
        let by_y = top + title.size().y + 4.0;
        // a click on the name, or on who made it, copies it (never a blurred one)
        if !blurred {
            let makers = o.game.developers.join(", ");
            let makers_w = if makers.is_empty() { 0.0 } else { kit::text::line(ctx, &makers, 13.5, SEMIBOLD, t.text_soft, 1.3).size().x };
            let spots = [
                ("title", Rect::from_min_size(pos2(left, top), title.size()), o.game.title.clone(), "Click to copy the name", "name copied"),
                ("makers", Rect::from_min_size(pos2(left, by_y), vec2(makers_w, by.size().y)), makers, "Click to copy who made it", "author copied"),
            ];
            for (what, rect, text, hint, said) in spots {
                if text.is_empty() || rect.width() <= 0.0 {
                    continue;
                }
                let r = ui.interact(rect, Id::unique(("nexus-copy", what)), Sense::click());
                if r.clicked() {
                    crate::clip::text(ctx, text, said);
                }
                if r.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                r.on_hover_text(hint);
            }
        }
        kit::text::put(&painter, pos2(left, by_y), by.clone(), t.text_soft, blurred);
        if local::installed_here(&o.game).is_some_and(|i| crate::nexus_update::has(ctx, std::path::Path::new(&i.folder)).cheats) {
            let gap = if by.size().x > 0.0 { 8.0 } else { 0.0 };
            paint_accent_pill(&painter, ctx, t, pos2(left + by.size().x + gap, by_y + by.size().y / 2.0 + 9.5), "cheats");
        }
        if has_sites {
            let sites_rect = Rect::from_min_size(pos2(left, by_y + by.size().y + 6.0), vec2(room.max(100.0), 24.0));
            let mut sites_ui = ui.new_child(UiBuilder::new().max_rect(sites_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
            sites_ui.spacing_mut().item_spacing.x = 6.0;
            for s in o.game.sources.iter().take(4) {
                let label = if s.id.is_empty() { s.site.clone() } else { format!("{} \u{b7} {}", s.site, s.id) };
                if paint_site_chip(&mut sites_ui, t, &s.site, &label).on_hover_text(&s.url).clicked() {
                    ctx.open_url(egui::OpenUrl::new_tab(&s.url));
                }
            }
        }
        // while editing: a pen on the cover and on the banner opens the chooser
        if o.editing && o.choosing.is_none() && !blurred {
            let at_cover = Rect::from_center_size(pos2(cover.right() - 22.0, cover.top() + 22.0), Vec2::splat(32.0));
            let at_banner = Rect::from_center_size(pos2(hero.right() - EDGE - 18.0, hero.top() + 112.0), Vec2::splat(32.0));
            for (rect, what) in [(at_cover, "cover"), (at_banner, "banner")] {
                let pen = pen_button(ui, t, rect, Id::unique(("nexus-pen", what)));
                if pen.on_hover_text(if what == "cover" { "Choose the cover" } else { "Choose the banner" }).clicked() {
                    let id = o.game.id;
                    o.choosing = Some(Chooser { what, names: None, url: String::new(), busy: false });
                    self.run(ctx, move |c| Msg::PictureNames(id, c.game_pictures(id).map_err(|e| e.to_string())));
                }
            }
        }
        // pictures dropped on the page (ignored while a dialog is open)
        if o.uploading.is_none() && o.choosing.is_none() && self.manual.is_none() {
            let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
            let on_cover = cover_resp.contains_pointer();
            if hovering {
                let (rect, radius) = if on_cover { (cover, 14.0) } else if hero_resp.contains_pointer() { (hero.shrink(4.0), 6.0) } else { (Rect::NOTHING, 0.0) };
                if rect.is_positive() {
                    painter.rect_stroke(rect, radius, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
                }
            }
            let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
            if let Some(path) = dropped
                && path.is_file()
                && let Ok(bytes) = std::fs::read(&path)
            {
                let id = o.game.id;
                if ui.rect_contains_pointer(cover) {
                    o.saving = true;
                    self.run(ctx, move |c| Msg::Saved(c.set_game_cover(id, bytes).map_err(|e| e.to_string())));
                } else if ui.rect_contains_pointer(hero) {
                    o.saving = true;
                    self.run(ctx, move |c| Msg::Saved(c.set_game_banner(id, bytes).map_err(|e| e.to_string())));
                }
            }
        }
    }

    /// Play (or install, or what is happening to it), then what you have
    /// done with it.
    /// The play button and what sits beside it; gives back where the play
    /// button is, for the Uninstall button under it.
    fn play_row(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, o: &mut Open) -> Rect {
        ui.spacing_mut().item_spacing.x = 26.0;
        let id = o.game.id;
        let storage = self.storage_on();
        // a folder the server says is gone cannot be downloaded
        let has_folder = !o.game.folder.trim().is_empty() && o.place.as_ref().is_none_or(|p| p.exists);
        let none = if storage {
            NoFiles { label: "UPLOAD TO STORAGE", icon: &kit::icon::UPLOAD, hint: "Upload the game's files to storage: a folder, or a .zip, .7z or .rar archive", enabled: true }
        } else {
            NoFiles { label: "INSTALL GAME", icon: &kit::icon::DOWNLOAD, hint: "Install the game on this PC from its folder, or a .zip, .7z or .rar archive", enabled: true }
        };
        let (play, pressed) = play_or_get(ui, ctx, t, &self.client, &o.game, has_folder, &none);
        match pressed {
            PlayPress::Nothing => {}
            PlayPress::Failed(e) => o.error = Some(e),
            PlayPress::NoFiles => o.uploading = Some(if storage { UploadDialog::new(o.game.version.clone()) } else { UploadDialog::install_here(o.game.version.clone()) }),
        }
        // Sleek circular Favorite toggle beside the big Play/Install button.
        let fav_btn = hero_fav_button(ui, t, o.draft.favourite, id as f32);
        if fav_btn.clicked() {
            let next = !o.draft.favourite;
            o.draft.favourite = next;
            o.game.favourite = next;
            let body = GameBody { favourite: Some(next), ..Default::default() };
            self.run(ctx, move |c| Msg::Favourited(id, c.edit_game(id, &body, Some(crate::shell::client_id())).map_err(|e| e.to_string())));
        }
        stat_divider(ui, t);
        let last = o.game.last_played_ms.map_or("Never".to_string(), day);
        stat(ui, t, "LAST PLAYED", &last);
        stat(ui, t, "PLAY TIME", &hours(o.game.play_seconds));
        let yours = if o.game.your_version.is_empty() { "\u{2014}".to_string() } else { o.game.your_version.clone() };
        stat(ui, t, "INSTALLED", &yours);
        if hyrust_has_update(&o.game) {
            stat_tinted(ui, t, "LATEST", &o.game.version, t.accent);
        }
        let archives = o.game.archives.iter().filter(|a| a.kind != local::SAVES).count();
        if archives > 0 {
            stat(ui, t, "ARCHIVES", &archives.to_string());
        }
        play
    }

    /// Releases, local install, gallery, and description/notes.
    fn main_cards(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, o: &mut Open) {
        let width = ui.available_width();
        self.updates_card(ui, ctx, t, o, width);
        self.this_pc_card(ui, ctx, t, o);
        self.gallery_card(ui, ctx, t, o, width);
        if o.editing {
            let d = &mut o.draft;
            kit::card(ui, 16.0, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                kit::say(ui, "Description", 14.0, BOLD, t.text);
                kit::text_area(ui, &mut d.description, "Game description", Some(width - 32.0), 6);
                kit::say(ui, "Notes", 14.0, BOLD, t.text);
                kit::text_area(ui, &mut d.notes, "Personal notes", Some(width - 32.0), 4);
            });
        } else {
            let has_desc = !o.game.description.trim().is_empty();
            let has_notes = !o.game.notes.trim().is_empty();
            if has_desc || has_notes {
                kit::card(ui, 16.0, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    if has_desc {
                        kit::say(ui, "Description", 14.0, BOLD, t.text);
                        wrapped(ui, o.game.description.trim(), 13.0, t.text_soft);
                    }
                    if has_desc && has_notes {
                        ui.separator();
                    }
                    if has_notes {
                        kit::say(ui, "Notes", 14.0, BOLD, t.text);
                        wrapped(ui, o.game.notes.trim(), 13.0, t.text_soft);
                    }
                });
            }
        }
    }

    /// Screenshots grid; click any screenshot to open the lightbox.
    fn gallery_card(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, o: &mut Open, width: f32) {
        let shots = o.game.screenshots.clone();
        let kept: Vec<(usize, String)> = shots.iter().enumerate().filter(|(_, s)| !s.is_empty() && !s.contains("://")).map(|(i, s)| (i, s.clone())).collect();
        let waiting = shots.len() - kept.len();
        let id = o.game.id;
        let adding = o.adding_pictures;
        let mut choose = false;
        let card = ui.scope(|ui| kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            let inner = width - 34.0;
            ui.horizontal(|ui| {
                kit::say(ui, "Gallery", 14.0, BOLD, t.text);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = match adding {
                        0 => "Add images".to_string(),
                        1 => "Adding an image\u{2026}".to_string(),
                        n => format!("Adding {n} images\u{2026}"),
                    };
                    if crate::choose::AVAILABLE {
                        choose = ui.add(Button::new(&label).small().icon(&kit::icon::PLUS).enabled(adding == 0)).on_hover_text("Choose pictures from this PC").clicked();
                    } else if adding > 0 {
                        note(ui, &label, t);
                    }
                });
            });
            let per_row = ((inner + 10.0) / 230.0).floor().max(1.0);
            let w = ((inner - 10.0 * (per_row - 1.0)) / per_row).floor();
            let size = vec2(w, (w * 9.0 / 16.0).round());
            if !kept.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                for (i, name) in &kept {
                    let picture = self.picture(ctx, name, veiled(id));
                    let r = kit::thumb_cell(ui, size, kit::Cell { picture, inbox: false, selected: false, banner: None, duration: None, crop: true, note: None });
                    // Remove button shown on hover (or in edit mode)
                    let asked = o.confirm.as_deref() == Some(&format!("shot:{name}"));
                    let x = Rect::from_center_size(r.rect.right_top() + vec2(-18.0, 18.0), vec2(24.0, 24.0));
                    let remove = ui.interact(x, Id::unique(("nexus-shot-x", name)), Sense::click());
                    if r.hovered() || remove.hovered() || asked || o.editing {
                        let p = ui.painter_at(r.rect);
                        if asked {
                            let galley = kit::text::line(ctx, "Click again to remove", 11.5, BOLD, Color32::WHITE, 1.2);
                            let pill = Rect::from_min_size(r.rect.left_top() + vec2(8.0, 8.0), galley.size() + vec2(14.0, 6.0));
                            p.rect_filled(pill, 10.0, t.danger);
                            p.galley(pill.min + vec2(7.0, 3.0), galley, Color32::WHITE);
                        }
                        p.circle_filled(x.center(), 12.0, if asked || remove.hovered() { t.danger } else { Color32::from_black_alpha(150) });
                        kit::icon::paint(&p, &kit::icon::CLOSE, x.center(), Color32::WHITE);
                    }
                    if remove.clicked() {
                        if asked {
                            o.confirm = None;
                            let name = name.clone();
                            self.run(ctx, move |c| match c.remove_game_screenshot(id, &name) {
                                Ok(game) => Msg::Gallery(id, Some(game), Vec::new()),
                                Err(e) => Msg::Gallery(id, None, vec![e.to_string()]),
                            });
                        } else {
                            o.confirm = Some(format!("shot:{name}"));
                        }
                    } else if r.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if remove.hovered() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if r.clicked() {
                        o.viewing = Some(*i);
                    }
                }
            });
            }
            // always there, so there is somewhere to add the next one
            let words = if crate::choose::AVAILABLE { "Drop images here, or click to choose" } else { "Drop images here" };
            let (area, _) = kit::drop_area(ui, vec2(inner, if kept.is_empty() { 96.0 } else { 52.0 }), words, "Release to add them");
            choose |= area.clicked() && crate::choose::AVAILABLE && adding == 0;
            if waiting > 0 {
                note(ui, &format!("{waiting} more from the game's page will be fetched on the next update check."), t);
            }
        }));
        if choose {
            let owner = crate::choose::owner();
            let (tx, c, ctx) = (self.tx.clone(), self.client.clone(), ctx.clone());
            o.adding_pictures = 1;
            std::thread::spawn(move || {
                let msg = match crate::choose::pictures(owner, "Choose pictures for the gallery") {
                    Ok(paths) if paths.is_empty() => Msg::Gallery(id, None, Vec::new()),
                    Ok(paths) => add_to_gallery(&c, id, paths),
                    Err(e) => Msg::Gallery(id, None, vec![e]),
                };
                let _ = tx.send(msg);
                ctx.request_repaint();
            });
        }
        // Images dropped on the card join the gallery (ignored while Upload dialog is open).
        if o.uploading.is_none() && o.choosing.is_none() && self.manual.is_none() && adding == 0 {
            let rect = card.response.rect;
            if ctx.input(|i| !i.raw.hovered_files.is_empty()) && ui.rect_contains_pointer(rect) {
                ui.painter().rect_stroke(rect, 16.0, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
            }
            let dropped: Vec<std::path::PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
            if !dropped.is_empty() && ui.rect_contains_pointer(rect) {
                o.adding_pictures = dropped.len();
                self.run(ctx, move |c| add_to_gallery(c, id, dropped));
            }
        }
    }

    /// Screenshot lightbox with left/right arrows and active-pill pagination dots.
    fn gallery_viewer(&mut self, ctx: &Context, t: &Tokens, o: &mut Open) {
        let Some(at) = o.viewing else { return };
        let kept: Vec<usize> = o.game.screenshots.iter().enumerate().filter(|(_, s)| !s.is_empty() && !s.contains("://")).map(|(i, _)| i).collect();
        let Some(place) = kept.iter().position(|i| *i == at) else {
            o.viewing = None;
            return;
        };
        let name = o.game.screenshots[at].clone();
        let blurred = veiled(o.game.id);
        let picture = self.picture(ctx, &name, blurred);
        o.viewing = paint_gallery_lightbox(ctx, t, Id::unique("nexus-gallery"), if blurred { "" } else { &o.game.title }, picture, place, kept.len()).map(|next| kept[next]);
    }

    /// Right column: read-only Details/Tags/Sources by default, or edit form when `o.editing`.
    fn side_cards(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, o: &mut Open) {
        if !o.editing {
            self.side_cards_view(ui, ctx, t, o);
            return;
        }
        let d = &mut o.draft;
        let width = ui.available_width();
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            kit::say(ui, "Details", 14.0, BOLD, t.text);
            kit::labelled_field(ui, "Title", Field::new(&mut d.title).width(width - 32.0));
            kit::labelled_field(ui, "Developers", Field::new(&mut d.developers).hint("Comma-separated").width(width - 32.0));
            let half = ((width - 32.0 - 12.0) / 2.0).floor();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                kit::labelled(ui, "Status", |ui| kit::select(ui, "nexus-progress", &mut d.progress, &PROGRESS_SAID, half));
                kit::labelled(ui, "Category", |ui| kit::select(ui, "nexus-category", &mut d.category, &CATEGORIES_SAID, half));
            });
            kit::labelled_field(ui, "Engine", Field::new(&mut d.engine).hint("Ren'Py, Unity, RPGM\u{2026}").width(width - 32.0));
            kit::labelled(ui, &rating_said(d.rating), |ui| kit::stars(ui, &mut d.rating));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                kit::checkbox(ui, &mut d.favourite, "Favorite");
                kit::checkbox(ui, &mut d.disliked, "Disliked");
            });
        });
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal_wrapped(|ui| {
                kit::say(ui, "Versions", 14.0, BOLD, t.text);
                if hyrust_has_update(&o.game) {
                    kit::chip(ui, "Update available", Chip::Active, false);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(16.0, 10.0);
                let half = ((width - 32.0 - 16.0) / 2.0).floor();
                kit::labelled_field(ui, "Latest version", Field::new(&mut d.version).width(half));
                kit::labelled_field(ui, "Installed version", Field::new(&mut d.your_version).width(half));
            });
            note(ui, "Installed version is not overwritten by update checks.", t);
        });
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "Tags", 14.0, BOLD, t.text);
            let r = Field::new(&mut d.tags).hint("Space-separated tags (use _ for spaces)").width(width - 32.0).id(Id::unique(("nexus-tags", o.game.id))).show(ui);
            self.suggest.under(ctx, &r, &mut d.tags, Sep::Space, false);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for tag in tags_of(&d.tags) {
                    kit::tag_chip(ui, &tag);
                }
            });
            note(ui, "Collections are made and filled with the Collections button (a collection:<name> tag here does the same).", t);
        });
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "Sources", 14.0, BOLD, t.text);
            kit::caption(ui, "Source URLs (one per line)");
            kit::text_area(ui, &mut d.sources, "https://f95zone.to/threads/\u{2026}", Some(width - 32.0), 3);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for s in &o.game.sources {
                    let label = if s.id.is_empty() { s.site.clone() } else { format!("{} \u{b7} {}", s.site, s.id) };
                    if paint_site_chip(ui, t, &s.site, &label).on_hover_text(&s.url).clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab(&s.url));
                    }
                }
            });
            kit::caption(ui, "Download URLs (one per line)");
            kit::text_area(ui, &mut d.links, "https://\u{2026}", Some(width - 32.0), 2);
            kit::labelled_field(ui, "Launch executable", Field::new(&mut d.launch).hint("Game.exe").width(width - 32.0));
        });
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            kit::say(ui, "Images & Storage", 14.0, BOLD, t.text);
            note(ui, "Drop an image on the cover or banner above to replace it.", t);
            if let Some(p) = o.place.as_ref().filter(|p| p.assigned) {
                note(ui, &format!("Folder: {}", p.path), t);
            }
            if o.game.size_bytes > 0 {
                note(ui, &format!("Size: {}", size(o.game.size_bytes)), t);
            }
            if !o.game.hand_edited.is_empty() {
                note(ui, &format!("Manually edited: {}", o.game.hand_edited.join(", ")), t);
            }
        });
    }

    /// Drag-and-drop dialog for uploading a folder or auto-unpacking an archive
    /// (`.zip`, `.7z`, `.rar`) directly into the game's folder in the game library.
    /// The cover/banner chooser: the pictures kept for the game (a press
    /// sets it), a place to drop a picture from this computer, and a web
    /// address the server fetches.
    fn picture_chooser(&mut self, ctx: &Context, t: &Tokens, o: &mut Open) {
        let Some(mut c) = o.choosing.take() else { return };
        let id = o.game.id;
        let current = if c.what == "cover" { o.game.cover.clone() } else { o.game.banner.clone() };
        let head = if c.what == "cover" { "Choose the cover" } else { "Choose the banner" };
        let mut chosen: Option<String> = None;
        let mut use_url = false;
        let mut dropped: Option<std::path::PathBuf> = None;
        let mut from_file = false;
        let mut close = false;
        let names = c.names.clone();
        let (_, dismissed) = kit::dialog(ctx, Id::unique("nexus-choose-picture"), 640.0, head, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            kit::say(ui, "Pictures kept for this game", 13.0, SEMIBOLD, t.text);
            match &names {
                None => note(ui, "Loading\u{2026}", t),
                Some(Err(e)) => wrapped(ui, e, 12.5, t.danger),
                Some(Ok(list)) if list.is_empty() => note(ui, "None yet: drop one below or give its web address.", t),
                Some(Ok(list)) => {
                    let cell = vec2(132.0, if c.what == "cover" { 176.0 } else { 74.0 });
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                        for name in list {
                            let picture = self.picture(ctx, name, veiled(id));
                            let (rect, resp) = ui.allocate_exact_size(cell, Sense::click());
                            let p = ui.painter_at(rect.expand(3.0));
                            match picture {
                                Some(pic) => fill_cropped(&p, rect, pic, 0.5),
                                None => {
                                    p.rect_filled(rect, 10.0, t.card_soft);
                                }
                            }
                            let here = *name == current;
                            let h = ctx.animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
                            let edge = if here { t.accent } else { kit::paint::lerp(t.line, t.accent, h) };
                            p.rect_stroke(rect, 10.0, egui::Stroke::new(if here { 2.5 } else { 1.0 + h }, edge), egui::StrokeKind::Inside);
                            if resp.hovered() {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let resp = resp.on_hover_text(if here { "In use now" } else { "Use this one" });
                            if resp.clicked() && !c.busy && !here {
                                chosen = Some(name.clone());
                            }
                        }
                    });
                }
            }
            // a picture from this computer
            let w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(w, 84.0), Sense::hover());
            let dragging = ctx.input(|i| !i.raw.hovered_files.is_empty());
            let p = ui.painter();
            let fill = if dragging { kit::tokens::mix(t.accent, 0.14, t.card_soft) } else { t.card_soft };
            p.rect(rect, 12.0, fill, egui::Stroke::new(if dragging { 2.0 } else { 1.2 }, if dragging { t.accent } else { t.line_strong }), egui::StrokeKind::Inside);
            let icon = kit::icon::Icon { size: 22.0, stroke: Some(1.8), ..kit::icon::UPLOAD };
            kit::icon::paint(p, &icon, pos2(rect.center().x, rect.top() + 28.0), if dragging { t.accent } else { t.muted });
            let words = if dragging { "Release to use this picture" } else { "Drop a picture here" };
            let g = kit::text::line(ctx, words, 13.0, SEMIBOLD, t.text, 1.2);
            p.galley(pos2(rect.center().x - g.size().x / 2.0, rect.top() + 50.0), g, t.text);
            if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
                dropped = Some(path);
            }
            // or from the web, fetched by the server
            kit::say(ui, "Or its web address", 13.0, SEMIBOLD, t.text);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let field = Field::new(&mut c.url).hint("https://\u{2026}/picture.png").width((w - 90.0).max(120.0)).id(Id::unique("nexus-picture-url")).show(ui);
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ok = c.url.trim().starts_with("http") && !c.busy;
                if (ui.add(Button::new("Use").primary().enabled(ok)).clicked() || enter) && ok {
                    use_url = true;
                }
            });
            note(ui, "The server fetches it through your network routes, the same way it reads the game's sites.", t);
            ui.horizontal(|ui| {
                if crate::choose::AVAILABLE && ui.add(Button::new("Choose a file\u{2026}").enabled(!c.busy)).clicked() {
                    from_file = true;
                }
                if ui.add(Button::new("Close")).clicked() {
                    close = true;
                }
                if c.busy {
                    note(ui, "Setting it\u{2026}", t);
                }
            });
        });
        let what = c.what;
        if from_file {
            let owner = crate::choose::owner();
            let head = if what == "cover" { "Choose the cover" } else { "Choose the banner" };
            self.run(ctx, move |cl| match crate::choose::one(owner, head, "Pictures", PICTURE_FILES) {
                Ok(None) => Msg::Nothing,
                Ok(Some(path)) => Msg::Pictured(match std::fs::read(&path) {
                    Ok(bytes) => if what == "cover" { cl.set_game_cover(id, bytes) } else { cl.set_game_banner(id, bytes) }.map_err(|e| e.to_string()),
                    Err(e) => Err(format!("{} could not be read: {e}", path.display())),
                }),
                Err(e) => Msg::Pictured(Err(e)),
            });
        }
        if let Some(name) = chosen {
            c.busy = true;
            let body = hyrust_api_types::GamePictureBody { what: what.into(), image: name, url: String::new() };
            self.run(ctx, move |cl| Msg::Pictured(cl.set_game_picture_from(id, &body).map_err(|e| e.to_string())));
        } else if use_url {
            c.busy = true;
            let body = hyrust_api_types::GamePictureBody { what: what.into(), image: String::new(), url: c.url.trim().to_string() };
            self.run(ctx, move |cl| Msg::Pictured(cl.set_game_picture_from(id, &body).map_err(|e| e.to_string())));
        } else if let Some(path) = dropped {
            match std::fs::read(&path) {
                Ok(bytes) if path.is_file() => {
                    c.busy = true;
                    self.run(ctx, move |cl| Msg::Pictured(if what == "cover" { cl.set_game_cover(id, bytes) } else { cl.set_game_banner(id, bytes) }.map_err(|e| e.to_string())));
                }
                _ => o.error = Some(format!("{} could not be read", path.display())),
            }
        }
        if !(close || (dismissed && !c.busy)) {
            o.choosing = Some(c);
        }
    }

    fn upload_dialog(&mut self, ctx: &Context, t: &Tokens, o: &mut Open) {
        let Some(mut u) = o.uploading.take() else { return };
        let id = o.game.id;
        let existing_folder = o.place.as_ref().filter(|p| p.assigned).map(|p| p.path.clone()).unwrap_or_default();
        let library = o.place.as_ref().map(|p| p.library.clone()).unwrap_or_default();
        let mut close = false;
        let mut start_upload = false;
        let mut pick_folder = false;
        let mut pick_archive = false;
        let mut dropped_path: Option<std::path::PathBuf> = None;

        let here = u.here;
        let games = local::settings().games;
        let (_, dismissed) = kit::dialog(ctx, Id::unique("nexus-upload-nas"), 540.0, if here { "Install game" } else { "Add game files" }, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            let into = if here {
                if games.is_empty() { "the games folder (set it in Nexus settings first)".to_string() } else { format!("a new folder in {games}") }
            } else if !existing_folder.is_empty() {
                existing_folder.clone()
            } else if !library.is_empty() {
                format!("a new folder in {library}")
            } else {
                "the game library".to_string()
            };
            if here {
                kit::paragraph(ui, &format!("Drop the game's folder or a .zip, .7z or .rar archive below. It is copied or unpacked into {into}; a folder already in the games folder is used where it is."));
            } else {
                kit::paragraph(ui, &format!("Drop a game folder or a .zip, .7z or .rar archive below. Archives are unpacked into {into}."));
            }

            // Interactive drag-and-drop zone: click to open Windows Explorer folder picker.
            let drop_w = ui.available_width();
            let (rect, resp) = ui.allocate_exact_size(vec2(drop_w, 152.0), Sense::click());
            let dragging = ctx.input(|i| !i.raw.hovered_files.is_empty());
            let hover = resp.hovered() || dragging;
            let h = ctx.animate_bool_with_time(resp.id.with("h"), hover, 0.14);
            let p = ui.painter();
            let fill = if dragging {
                kit::tokens::mix(t.accent, 0.14, t.card_soft)
            } else {
                kit::paint::lerp(t.card_soft, t.card_hover, h * 0.7)
            };
            let border = if dragging {
                t.accent
            } else {
                kit::paint::lerp(t.line_strong, t.accent, h)
            };
            p.rect(rect, 14.0, fill, egui::Stroke::new(if dragging { 2.0 } else { 1.4 }, border), egui::StrokeKind::Inside);

            let cx = rect.center().x;
            let icon = kit::icon::Icon { size: 28.0, stroke: Some(1.9), ..kit::icon::UPLOAD };
            let icon_col = kit::paint::lerp(t.muted, t.accent, h.max(if u.path.is_some() { 0.85 } else { 0.0 }));
            kit::icon::paint(p, &icon, pos2(cx, rect.top() + 42.0), icon_col);

            let title = match &u.path {
                Some(path) => path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                None if dragging => "Release to select folder or archive".to_string(),
                None => "Drop a folder or archive here".to_string(),
            };
            let title_g = kit::text::line(ctx, &title, 14.5, BOLD, t.text, 1.2);
            let tw = title_g.size().x.min(drop_w - 32.0);
            paint_truncated(p, &title, 14.5, BOLD, t.text, pos2(cx - tw / 2.0, rect.top() + 70.0), drop_w - 32.0);

            let (sub, sub_col) = if u.inspecting {
                ("Scanning selected files\u{2026}".to_string(), t.muted)
            } else {
                match &u.info {
                    Some(Ok(local::UploadSourceInfo::Folder { files, bytes })) => (
                        format!("Folder \u{b7} {} {} \u{b7} {}", commas(*files as u64), if *files == 1 { "file" } else { "files" }, size(*bytes)),
                        t.accent,
                    ),
                    Some(Ok(local::UploadSourceInfo::Archive { label, bytes })) => (
                        format!("{label} \u{b7} {} \u{b7} Unpacked on {}", size(*bytes), if here { "install" } else { "upload" }),
                        t.accent,
                    ),
                    Some(Err(e)) => (e.clone(), t.danger),
                    None => ("Click to open Windows Explorer and select a folder, or pick an archive below".to_string(), t.muted),
                }
            };
            let sub_g = kit::text::wrapped(ctx, &sub, 12.0, REGULAR, sub_col, 1.3, drop_w - 36.0);
            p.galley(pos2(cx - sub_g.size().x / 2.0, rect.top() + 98.0), sub_g, sub_col);

            if resp.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() && !u.picking {
                pick_folder = true;
            }
            if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
                dropped_path = Some(path);
            }

            // Explicit Windows Explorer pickers for folder vs archive
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                if ui.add(Button::new("Select folder\u{2026}").icon(&kit::icon::FOLDER).enabled(!u.picking && crate::choose::AVAILABLE)).clicked() {
                    pick_folder = true;
                }
                if ui.add(Button::new("Select archive (.zip, .7z, .rar)\u{2026}").icon(&kit::icon::ARCHIVE_BOX).enabled(!u.picking && crate::choose::AVAILABLE)).clicked() {
                    pick_archive = true;
                }
                if u.path.is_some() && ui.add(Button::new("Clear").small()).clicked() {
                    u.path = None;
                    u.info = None;
                    u.inspecting = false;
                }
            });

            if let Some(path) = &u.path {
                note(ui, &path.display().to_string(), t);
            }

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(12.0, 8.0);
                kit::labelled_field(ui, "Version (optional)", Field::new(&mut u.version).hint("e.g. v1.2").width(180.0));
            });

            if !here && !existing_folder.is_empty() {
                kit::checkbox(ui, &mut u.replace, "Replace the files already there");
                note(ui, &format!("Into {existing_folder}"), t);
            }

            let ready = u.path.is_some() && matches!(u.info, Some(Ok(_))) && !u.inspecting && !local::busy_with(id);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let go = if here { Button::new("Install").primary().icon(&kit::icon::DOWNLOAD) } else { Button::new("Upload").primary().icon(&kit::icon::UPLOAD) };
                if ui.add(go.enabled(ready)).clicked() {
                    start_upload = true;
                }
                if ui.add(Button::new("Cancel")).clicked() {
                    close = true;
                }
            });
        });

        if let Some(path) = dropped_path {
            u.path = Some(path.clone());
            u.info = None;
            u.inspecting = true;
            self.inspect_upload(ctx, id, path);
        }
        if pick_folder {
            u.picking = true;
            self.pick_upload(ctx, id, true);
        } else if pick_archive {
            u.picking = true;
            self.pick_upload(ctx, id, false);
        }
        if start_upload && here && let Some(path) = u.path.clone() {
            match install_check() {
                Ok(()) => local::install_from(ctx, &self.client, &o.game, path, u.version.trim().to_string()),
                Err(e) => o.error = Some(e),
            }
            return;
        }
        if start_upload && let Some(path) = u.path.clone() {
            local::upload_to_nas(ctx, &self.client, &o.game, path, u.version.trim().to_string(), u.replace);
            self.said = Some(("Started uploading the game's files.".into(), false));
            return;
        }
        if !close && !dismissed {
            o.uploading = Some(u);
        }
    }

    /// Clean read-only sidebar shown when not editing.
    fn side_cards_view(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, o: &mut Open) {
        let g = o.game.clone();
        let id = g.id;
        let checking = self.tasks.iter().any(|k| {
            k.games.contains(&id)
                && k.kind == NexusTaskKind::Check
                && matches!(k.state, NexusTaskState::Queued | NexusTaskState::Running)
        });
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                kit::say(ui, "Details", 14.0, BOLD, t.text);
                if hyrust_has_update(&g) {
                    kit::chip(ui, "Update available", Chip::Active, false);
                }
                if g.disliked {
                    kit::chip(ui, "Disliked", Chip::Warn, false);
                }
            });
            let status_idx = PROGRESS.iter().position(|p| *p == g.progress).unwrap_or(0);
            detail_row(ui, t, "Status", PROGRESS_SAID[status_idx], t.text);
            let cat_idx = CATEGORIES.iter().position(|c| *c == g.category).unwrap_or(0);
            detail_row(ui, t, "Category", CATEGORIES_SAID[cat_idx], t.text);
            if !g.developers.is_empty() {
                detail_row(ui, t, "Developer", &g.developers.join(", "), t.text);
            }
            if !g.engine.is_empty() {
                detail_row(ui, t, "Engine", &pretty_engine(&g.engine), t.text);
            }
            // rated here at once, no editor needed
            ui.horizontal(|ui| {
                kit::say(ui, "Rating", 12.5, REGULAR, t.muted);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::stars(ui, &mut o.game.rating).changed() {
                        o.draft.rating = o.game.rating;
                        let body = GameBody { rating: Some(o.game.rating), ..Default::default() };
                        self.run(ctx, move |c| Msg::Rated(id, c.edit_game(id, &body, Some(crate::shell::client_id())).map_err(|e| e.to_string())));
                    }
                });
            });
            if !g.your_version.is_empty() {
                detail_row(ui, t, "Installed version", &g.your_version, t.text);
            }
            if !g.version.is_empty() {
                let col = if hyrust_has_update(&g) { t.accent } else { t.text };
                detail_row(ui, t, "Latest version", &g.version, col);
            }
            if !g.launch.is_empty() {
                detail_row(ui, t, "Launch executable", &g.launch, t.text_soft);
            }
            if !g.folder.is_empty() {
                detail_row(ui, t, "Folder", &g.folder, t.text_soft);
            }
            if g.size_bytes > 0 {
                detail_row(ui, t, "Size", &size(g.size_bytes), t.text_soft);
            }
        });
        if !g.tags.is_empty() {
            kit::card(ui, 16.0, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                kit::say(ui, "Tags", 14.0, BOLD, t.text);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for tag in &g.tags {
                        kit::tag_chip(ui, tag);
                    }
                });
            });
        }
        if !g.sources.is_empty() || !g.links.is_empty() {
            kit::card(ui, 16.0, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.horizontal(|ui| {
                    kit::say(ui, "Sources", 14.0, BOLD, t.text);
                    if !g.sources.is_empty() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let label = if checking { "Refetching\u{2026}" } else { "Refetch" };
                            if ui
                                .add(Button::new(label).small().icon(&kit::icon::REFRESH).enabled(!checking))
                                .on_hover_text("Re-fetch images and metadata from source URLs")
                                .clicked()
                            {
                                self.run(ctx, move |c| Msg::Said(c.nexus_refetch(vec![id]).map(|k| queued(&k)).map_err(|e| e.to_string())));
                            }
                        });
                    }
                });
                if !g.sources.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        for s in &g.sources {
                            let label = if s.id.is_empty() { s.site.clone() } else { format!("{} \u{b7} {}", s.site, s.id) };
                            if paint_site_chip(ui, t, &s.site, &label).on_hover_text(&s.url).clicked() {
                                ctx.open_url(egui::OpenUrl::new_tab(&s.url));
                            }
                        }
                    });
                }
                if !g.links.is_empty() {
                    kit::caption(ui, "Download URLs");
                    for l in &g.links {
                        if ui.add(Button::new(l).small().link()).clicked() {
                            ctx.open_url(egui::OpenUrl::new_tab(l));
                        }
                    }
                }
            });
        }
    }

    /// A cover's quick button was pressed and its game read: play it, or
    /// install its best archive here.
    fn quick(&mut self, ctx: &Context, play: bool, game: Game) {
        if play {
            if let Err(e) = local::play(ctx, &self.client, &game) {
                self.error = Some(format!("{}: {e}", name_of(game.id, &game.title)));
            }
            return;
        }
        if let Err(e) = install_check() {
            self.error = Some(e);
            return;
        }
        match best_archive(&game).cloned() {
            Some(a) => local::install(ctx, &self.client, &game, &a),
            None if !game.folder.trim().is_empty() => local::copy_from_nas(ctx, &self.client, &game),
            None => {
                let storage = self.storage_on();
                let mut o = open_of(game);
                if storage {
                    o.error = Some("No game files yet. Click Upload to storage to add a folder or archive.".into());
                } else {
                    o.uploading = Some(UploadDialog::install_here(o.game.version.clone()));
                }
                self.open = Some(o);
            }
        }
    }

    // ------------------------------------------------------------ dialogs

    /// The add-by-hand form: the game's pictures (each from a drop, a file,
    /// or a web address) and every field, sent when "Add game" is pressed.
    fn manual_dialog(&mut self, ctx: &Context, t: &Tokens) {
        let Some(mut m) = self.manual.take() else { return };
        let mut pick: Option<usize> = None;
        let mut dropped: Option<(usize, Vec<std::path::PathBuf>)> = None;
        let (mut add, mut back, mut close) = (false, false, false);
        let tall = (ctx.content_rect().height() - 200.0).max(240.0);
        let suggest = &mut self.suggest;
        let (_, dismissed) = kit::dialog(ctx, Id::unique("nexus-manual"), 780.0, "Add a game by hand", |ui| {
            egui::ScrollArea::vertical().max_height(tall).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                let w = ui.available_width() - 12.0;
                kit::say(ui, "Pictures", 14.0, BOLD, t.text);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    let cover_w = 168.0;
                    ui.vertical(|ui| {
                        ui.set_width(cover_w);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        picture_place(ui, ctx, t, &mut m, 0, cover_w, &mut pick, &mut dropped);
                    });
                    let rest = (w - cover_w - 16.0).max(200.0);
                    ui.vertical(|ui| {
                        ui.set_width(rest);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        picture_place(ui, ctx, t, &mut m, 1, rest, &mut pick, &mut dropped);
                    });
                });
                picture_place(ui, ctx, t, &mut m, 2, w, &mut pick, &mut dropped);
                note(ui, "Pictures from this computer are sent when the game is added; web addresses are fetched by the server, through your network routes.", t);
                let d = &mut m.draft;
                kit::say(ui, "Details", 14.0, BOLD, t.text);
                kit::labelled_field(ui, "Title (needed)", Field::new(&mut d.title).width(w));
                kit::labelled_field(ui, "Developers", Field::new(&mut d.developers).hint("Comma-separated").width(w));
                let half = ((w - 12.0) / 2.0).floor();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    kit::labelled(ui, "Status", |ui| kit::select(ui, "nexus-new-progress", &mut d.progress, &PROGRESS_SAID, half));
                    kit::labelled(ui, "Category", |ui| kit::select(ui, "nexus-new-category", &mut d.category, &CATEGORIES_SAID, half));
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    kit::labelled_field(ui, "Engine", Field::new(&mut d.engine).hint("Ren'Py, Unity, RPGM\u{2026}").width(half));
                    kit::labelled_field(ui, "Latest version", Field::new(&mut d.version).width(half));
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    kit::labelled_field(ui, "Installed version", Field::new(&mut d.your_version).width(half));
                    kit::labelled_field(ui, "Launch executable", Field::new(&mut d.launch).hint("Game.exe").width(half));
                });
                kit::labelled(ui, &rating_said(d.rating), |ui| kit::stars(ui, &mut d.rating));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    kit::checkbox(ui, &mut d.favourite, "Favorite");
                    kit::checkbox(ui, &mut d.disliked, "Disliked");
                });
                kit::caption(ui, "Description");
                kit::text_area(ui, &mut d.description, "What the game is", Some(w), 4);
                kit::caption(ui, "Tags");
                let r = Field::new(&mut d.tags).hint("Space-separated tags (use _ for spaces)").width(w).id(Id::unique("nexus-new-tags")).show(ui);
                suggest.under(ctx, &r, &mut d.tags, Sep::Space, false);
                kit::caption(ui, "Source pages (one per line)");
                kit::text_area(ui, &mut d.sources, "https://f95zone.to/threads/\u{2026}", Some(w), 2);
                kit::caption(ui, "Download URLs (one per line)");
                kit::text_area(ui, &mut d.links, "https://\u{2026}", Some(w), 2);
                kit::caption(ui, "Notes");
                kit::text_area(ui, &mut d.notes, "", Some(w), 2);
            });
            if let Some(e) = &m.error {
                wrapped(ui, e, 12.5, t.danger);
            }
            ui.horizontal(|ui| {
                add = ui.add(Button::new("Add game").primary().enabled(!m.draft.title.trim().is_empty() && !m.busy)).clicked();
                back = ui.add(Button::new("Back").enabled(!m.busy)).clicked();
                close = ui.add(Button::new("Cancel").enabled(!m.busy)).clicked();
                if m.busy {
                    note(ui, "Adding it and sending its pictures\u{2026}", t);
                }
            });
        });
        if let Some(slot) = pick {
            let owner = crate::choose::owner();
            self.run(ctx, move |_| {
                let chosen = if slot == 2 {
                    crate::choose::pictures(owner, "Choose pictures for the gallery")
                } else {
                    crate::choose::one(owner, if slot == 0 { "Choose the cover" } else { "Choose the banner" }, "Pictures", PICTURE_FILES).map(|p| p.into_iter().collect())
                };
                match chosen {
                    Ok(paths) if paths.is_empty() => Msg::Nothing,
                    Ok(paths) => Msg::ManualLoaded(slot, Ok(load_pictures(paths))),
                    Err(e) => Msg::ManualLoaded(slot, Err(e)),
                }
            });
        }
        if let Some((slot, mut paths)) = dropped {
            if slot < 2 {
                paths.truncate(1);
            }
            self.run(ctx, move |_| Msg::ManualLoaded(slot, Ok(load_pictures(paths))));
        }
        if add && !m.busy && !m.draft.title.trim().is_empty() {
            m.busy = true;
            m.error = None;
            let mut body = body_of(&draft_of(&Game::default()), &m.draft);
            body.title = Some(m.draft.title.trim().to_string());
            body.category = Some(CATEGORIES[m.draft.category].to_string());
            body.progress = Some(PROGRESS[m.draft.progress].to_string());
            let mut sends = Vec::new();
            for (slot, what) in SLOTS.iter().enumerate() {
                for pic in &m.pictures[slot] {
                    sends.push((
                        *what,
                        match pic {
                            NewPicture::File { bytes, .. } => Upload::Bytes(bytes.clone()),
                            NewPicture::Web(u) => Upload::Web(u.clone()),
                        },
                    ));
                }
            }
            self.run(ctx, move |c| Msg::ManualAdded(add_by_hand(c, &body, sends)));
        }
        if back {
            let url = m.draft.sources.lines().next().unwrap_or("").to_string();
            self.adding = Some(Adding { url, ..Default::default() });
        } else if !(close || (dismissed && !m.busy)) {
            self.manual = Some(m);
        }
    }

    /// Translate, or ask first when a game not started from Nexus runs.
    fn translate(&mut self, ctx: &Context, game: &Game, folder: &std::path::Path, over: bool) -> Result<(), String> {
        match crate::translate::outside_game() {
            Some(what) => {
                self.translate_ask = Some((game.clone(), folder.to_path_buf(), what, over));
                Ok(())
            }
            None => crate::translate::start(ctx, game, folder.to_path_buf(), over),
        }
    }

    fn dialogs(&mut self, ctx: &Context, t: &Tokens) {
        if let Some((game, folder)) = self.over_ask.take() {
            let ((yes, no), dismissed) = kit::dialog(ctx, Id::unique("nexus-translate-over"), 480.0, "Translate from the beginning?", |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;
                kit::paragraph(ui, "Every line is translated again, which can take hours for a big game. The translated copy you have stays playable as it is until the new translation is finished, then it is replaced.");
                note(ui, "The work done so far is set aside, not deleted. Characters you corrected yourself are kept.", t);
                ui.horizontal(|ui| (ui.add(Button::new("Start over").primary()).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
            });
            if yes && let Err(e) = self.translate(ctx, &game, &folder, true) {
                self.said = Some((e, true));
            }
            if !(yes || no || dismissed) {
                self.over_ask = Some((game, folder));
            }
        }
        if let Some((game, folder, what, over)) = self.translate_ask.take() {
            let ((yes, no), dismissed) = kit::dialog(ctx, Id::unique("nexus-translate-ask"), 460.0, "A game is running", |ui| {
                kit::paragraph(ui, &format!("{what} looks to be running, and it was not started from Nexus. Translating keeps the graphics card busy for a long while: the game may stutter, and the translation goes slowly. Translate anyway?"));
                ui.horizontal(|ui| (ui.add(Button::new("Translate anyway").primary()).clicked(), ui.add(Button::new("Cancel")).clicked())).inner
            });
            if yes && let Err(e) = crate::translate::start(ctx, &game, folder.clone(), over) {
                self.said = Some((e, true));
            }
            if !(yes || no || dismissed) {
                self.translate_ask = Some((game, folder, what, over));
            }
        }
        if let Some(mut a) = self.adding.take() {
            let mut by_hand = false;
            let ((add, cancel), dismissed) = kit::dialog(ctx, Id::unique("nexus-add"), 560.0, "Add game", |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                let r = kit::labelled_field(ui, "The game's page", Field::new(&mut a.url).hint("https://f95zone.to/threads/\u{2026}").width(520.0));
                if !a.busy {
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                note(ui, "F95zone, DLsite, itch.io, TFGamesSite or any other page. The server reads it, through your network routes, for the title, cover, screenshots, tags and downloads.", t);
                if let Some(e) = &a.error {
                    wrapped(ui, e, 12.5, t.danger);
                }
                let ok = looks_like_page(&a.url) && !a.busy;
                let again = a.deleted.as_deref() == Some(a.url.trim());
                ui.horizontal(|ui| {
                    let add = ui.add(Button::new(if again { "Add anyway" } else { "Add" }).primary().enabled(ok)).clicked() || (enter && ok && !again);
                    by_hand = ui.add(Button::new("Add manually\u{2026}").enabled(!a.busy)).clicked();
                    let cancel = ui.add(Button::new("Cancel")).clicked();
                    if a.busy {
                        note(ui, "Adding\u{2026}", t);
                    }
                    (add, cancel)
                })
                .inner
            });
            if add && looks_like_page(&a.url) && !a.busy {
                a.busy = true;
                a.error = None;
                let url = a.url.trim().to_string();
                let again = a.deleted.as_deref() == Some(url.as_str());
                self.run(ctx, move |c| Msg::AddedFrom(c.add_game_from_url(&url, again).map(Box::new).map_err(|e| e.to_string())));
            }
            if by_hand {
                self.manual = Some(Manual::new(&a.url));
            } else if !(cancel || (dismissed && !a.busy)) {
                self.adding = Some(a);
            }
        }
        self.manual_dialog(ctx, t);
        self.server_browser(ctx, t);
        self.uninstall_dialog(ctx);
        self.collections_dialog(ctx, t);
        self.card_menu(ctx);
    }

    /// Ask before uninstalling, looking for the game's saves meanwhile.
    fn ask_uninstall(&mut self, ctx: &Context, game: Game) {
        let id = game.id;
        self.uninstall_ask = Some((game.clone(), None));
        self.run(ctx, move |_| Msg::SavesFound(id, local::look_for_saves(&game).map(|f| (f.files(), f.bytes()))));
    }

    /// Asks before a game is removed here: its saves are kept, nothing else.
    fn uninstall_dialog(&mut self, ctx: &Context) {
        let Some((game, found)) = self.uninstall_ask.take() else { return };
        let t = kit::tokens(ctx);
        let head = if Scope::Nexus.covered(game.id as u32) { "Uninstall this game?".to_string() } else { format!("Uninstall \u{201c}{}\u{201d}?", game.title) };
        let ((yes, no), dismissed) = kit::dialog(ctx, Id::unique("nexus-uninstall"), 440.0, &head, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            kit::paragraph(ui, "The game is deleted from this PC. Only your save files are kept, and they are put back by themselves when you install it again.");
            match &found {
                None => note(ui, "Looking for save files\u{2026}", &t),
                Some(Ok((0, _))) => wrapped(ui, "No save files were found. If this game has saves, they are deleted with it.", 12.5, t.danger),
                Some(Ok((n, bytes))) => note(ui, &format!("{n} save file{} found ({}).", if *n == 1 { "" } else { "s" }, size(*bytes)), &t),
                Some(Err(e)) => wrapped(ui, &format!("The save files could not be read: {e}"), 12.5, t.danger),
            }
            if best_archive(&game).is_none() && game.folder.trim().is_empty() {
                note(ui, "The server has no copy of this game: to play it again you would have to get it again.", &t);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let yes = ui.add(Button::new("Uninstall").danger().enabled(matches!(found, Some(Ok(_))))).clicked();
                (yes, ui.add(Button::new("Cancel")).clicked())
            })
            .inner
        });
        if yes {
            local::uninstall(ctx, &self.client, &game);
        } else if !(no || dismissed) {
            self.uninstall_ask = Some((game, found));
        }
    }

    /// Open the Collections dialog, reading the collections afresh.
    fn collect(&mut self, ctx: &Context, dialog: Collecting) {
        self.collecting = Some(dialog);
        self.run(ctx, |c| Msg::Collections(c.game_collections().map_err(|e| e.to_string())));
    }

    /// The Collections dialog. For one game: a tick for each collection.
    /// For the games picked in the library: Add and Remove for each. The
    /// field makes a collection with the game or games in it.
    fn collections_dialog(&mut self, ctx: &Context, t: &Tokens) {
        let Some(mut c) = self.collecting.take() else { return };
        enum Act {
            Create(String),
            Put(String, bool),
        }
        let mut act = None;
        let head = match &c.game {
            Some((id, title, _)) => format!("Collections for \u{201c}{}\u{201d}", name_of(*id, title)),
            None => format!("Collections for {} game{}", commas(c.many.len() as u64), if c.many.len() == 1 { "" } else { "s" }),
        };
        let list = self.collections.clone();
        let ((close, enter), dismissed) = kit::dialog(ctx, Id::unique("nexus-collections"), 460.0, &head, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            match &c.game {
                Some(_) => note(ui, "Tick the collections this game is in. A game can be in any number of them.", t),
                None => note(ui, "Add puts every picked game in the collection; Remove takes them out of it. A game can be in any number of them.", t),
            }
            match &list {
                None => note(ui, "Loading\u{2026}", t),
                Some(l) if l.is_empty() => note(ui, "No collections yet. Name the first one below.", t),
                Some(l) => {
                    kit::scroll::area(ui, egui::ScrollArea::vertical().id_salt("nexus-collections-list").max_height(320.0).auto_shrink([false, true]), |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        for col in l {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let games = format!("{} game{}", col.games, if col.games == 1 { "" } else { "s" });
                                match &c.game {
                                    Some((_, _, tags)) => {
                                        let tag = collection_tag(&col.name);
                                        let mut on = tags.iter().any(|x| x.replace('_', " ") == tag);
                                        ui.add_enabled_ui(!c.busy, |ui| {
                                            if kit::checkbox(ui, &mut on, &col.name).changed() {
                                                act = Some(Act::Put(col.name.clone(), on));
                                            }
                                        });
                                        note(ui, &games, t);
                                    }
                                    None => {
                                        kit::say(ui, &col.name, 13.0, SEMIBOLD, t.text);
                                        note(ui, &games, t);
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if ui.add(Button::new("Remove").small().enabled(!c.busy)).on_hover_text("Take the picked games out of this collection").clicked() {
                                                act = Some(Act::Put(col.name.clone(), false));
                                            }
                                            if ui.add(Button::new("Add").small().primary().enabled(!c.busy)).on_hover_text("Put the picked games in this collection").clicked() {
                                                act = Some(Act::Put(col.name.clone(), true));
                                            }
                                        });
                                    }
                                }
                            });
                        }
                    });
                }
            }
            let r = kit::labelled_field(ui, "New collection", Field::new(&mut c.new).hint("Its name").width(428.0));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if let Some(e) = &c.error {
                wrapped(ui, e, 12.5, t.danger);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let ok = !c.new.trim().is_empty() && !c.busy;
                let make = ui.add(Button::new("Create and add").primary().enabled(ok)).clicked() || (enter && ok);
                if make {
                    act = Some(Act::Create(c.new.trim().to_string()));
                }
                let close = ui.add(Button::new("Close")).clicked();
                if c.busy {
                    note(ui, "Saving\u{2026}", t);
                }
                (close, enter)
            })
            .inner
        });
        let keep = !(close || (dismissed && !enter));
        if let Some(act) = act {
            c.busy = true;
            let (name, add) = match act {
                Act::Create(name) => (name, true),
                Act::Put(name, on) => (name, on),
            };
            match c.game.as_ref().map(|g| g.0) {
                Some(id) => self.run(ctx, move |cl| Msg::Collected(cl.collect_games(&name, &[id], add).and_then(|l| Ok((l, cl.game(id)?))).map_err(|e| e.to_string()))),
                None => {
                    let ids = c.many.clone();
                    self.run(ctx, move |cl| {
                        let n = ids.len();
                        let said = format!("{n} game{} {} \u{201c}{name}\u{201d}", if n == 1 { "" } else { "s" }, if add { "added to" } else { "taken out of" });
                        Msg::CollectedMany(cl.collect_games(&name, &ids, add).map(|l| (l, said)).map_err(|e| e.to_string()))
                    });
                }
            }
        }
        if keep {
            self.collecting = Some(c);
        }
    }

    // ------------------------------------------------------------ collections

    /// The Collections page: a field to make one, then every collection
    /// with how many games it has, Show games (the library filtered to it)
    /// and Delete (its games stay).
    fn collections_page(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        if !self.collections_asked {
            self.collections_asked = true;
            self.run(&ctx, |c| Msg::Collections(c.game_collections().map_err(|e| e.to_string())));
        }
        enum Act {
            Create(String),
            Show(String),
            Delete(String),
        }
        let mut act = None;
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            kit::say(ui, "Collections", 18.0, BOLD, t.text);
            let r = Field::new(&mut self.col.new).hint("New collection's name").width(260.0).id(Id::unique("nexus-collection-new")).show(ui);
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let ok = !self.col.new.trim().is_empty() && !self.col.busy;
            if ui.add(Button::new("Create").primary().enabled(ok)).clicked() || (enter && ok) {
                act = Some(Act::Create(self.col.new.trim().to_string()));
            }
        });
        if let Some(e) = &self.col.error {
            wrapped(ui, e, 12.5, t.danger);
        }
        note(ui, "A collection is a set of games you name. To fill one, press Select in the library, pick the games, then \u{201c}Add to collection\u{201d}; or use Collections on a game's page or its right-click menu. Deleting a collection leaves its games.", t);
        ui.add_space(8.0);
        let list = self.collections.clone();
        let busy = self.col.busy;
        let mut sure = self.col.sure.clone();
        kit::scroll::page(ui, "nexus-collections", |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            match &list {
                None => {
                    kit::empty(ui, "Loading collections\u{2026}");
                }
                Some(l) if l.is_empty() => {
                    kit::empty(ui, "No collections yet");
                }
                Some(l) => {
                    for col in l {
                        kit::card(ui, 14.0, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                kit::say(ui, &col.name, 14.0, SEMIBOLD, t.text);
                                note(ui, &format!("{} game{}", commas(col.games), if col.games == 1 { "" } else { "s" }), t);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let asked = sure.as_deref() == Some(col.name.as_str());
                                    if ui.add(Button::new(if asked { "Delete it?" } else { "Delete" }).small().danger().enabled(!busy)).on_hover_text("Delete the collection. Its games stay in Nexus.").clicked() {
                                        if asked {
                                            act = Some(Act::Delete(col.name.clone()));
                                        } else {
                                            sure = Some(col.name.clone());
                                        }
                                    }
                                    if ui.add(Button::new("Show games").small()).on_hover_text("The library, showing only this collection's games").clicked() {
                                        act = Some(Act::Show(col.name.clone()));
                                    }
                                });
                            });
                        });
                    }
                }
            }
            ui.add_space(40.0);
        });
        self.col.sure = sure;
        match act {
            Some(Act::Show(name)) => {
                // as a search term: spaces are underscores
                self.terms = collection_tag(&name).replace(' ', "_");
                self.library();
                self.search(&ctx);
            }
            Some(Act::Delete(name)) => {
                self.col.busy = true;
                self.run(&ctx, move |cl| Msg::Collections(cl.delete_game_collection(&name).map_err(|e| e.to_string())));
            }
            Some(Act::Create(name)) => {
                self.col.busy = true;
                self.run(&ctx, move |cl| Msg::Collections(cl.create_game_collection(&name).map_err(|e| e.to_string())));
            }
            None => {}
        }
    }

    // ------------------------------------------------------------ picking

    /// The bar over the library while games are being picked: how many,
    /// and what can be done with them together.
    fn pick_bar(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, shown: &[GameCard]) {
        let n = self.picked.len();
        let ids: Vec<u64> = self.picked.iter().copied().collect();
        let free = self.collecting.is_none() && self.adding.is_none() && self.manual.is_none();
        let mut done = free && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            kit::say(ui, &format!("{} selected", commas(n as u64)), 13.0, SEMIBOLD, t.text);
            if ui.add(Button::new("Select all").small()).on_hover_text("Every game the library shows now").clicked() {
                self.picked.extend(shown.iter().map(|g| g.id));
            }
            if ui.add(Button::new("Select none").small().enabled(n > 0)).clicked() {
                self.picked.clear();
                self.anchor = None;
            }
            if ui.add(Button::new("Add to collection\u{2026}").small().primary().enabled(n > 0)).on_hover_text("Put the picked games in a collection, or take them out of one").clicked() {
                self.collect(ctx, Collecting { many: ids.clone(), ..Default::default() });
            }
            for (label, on) in [("Add to favorites", true), ("Remove from favorites", false)] {
                if ui.add(Button::new(label).small().enabled(n > 0)).clicked() {
                    let (ids, body) = (ids.clone(), GameBody { favourite: Some(on), ..Default::default() });
                    self.run(ctx, move |c| {
                        let n = ids.len();
                        for id in ids {
                            if let Err(e) = c.edit_game(id, &body, Some(crate::shell::client_id())) {
                                return Msg::Batch(Err(e.to_string()));
                            }
                        }
                        Msg::Batch(Ok(format!("{n} game{} {}", if n == 1 { "" } else { "s" }, if on { "added to favorites" } else { "removed from favorites" })))
                    });
                }
            }
            if ui.add(Button::new("Done").small()).on_hover_text("Stop picking (Esc)").clicked() {
                done = true;
            }
        });
        if done {
            self.selecting = false;
            self.picked.clear();
            self.anchor = None;
        }
    }

    /// The right-click menu of a game card, while it is open: only the
    /// lines that fit the game as it stands.
    fn card_menu(&mut self, ctx: &Context) {
        let id = card_menu_id();
        let Some(g) = kit::about::<GameCard>(ctx, id).filter(|g| !hidden(g.id)) else { return };
        let title = name_of(g.id, &g.title);
        let here = !g.installed_on.is_empty() && g.installed_on.eq_ignore_ascii_case(&local::this_pc());
        let stored = g.archives > 0 || g.has_folder;
        let busy = local::busy_with(g.id);
        let playing = local::playing(g.id).is_some();
        #[derive(Clone, Copy)]
        enum Line {
            Play,
            Install,
            Uninstall,
            Upload,
            InstallFrom,
            Edit,
            Collect,
            Refetch,
            Local,
            Storage,
        }
        let mut lines: Vec<(Line, MenuItem)> = Vec::new();
        if here {
            lines.push((Line::Play, MenuItem::new("Play").icon(&kit::icon::PLAY).enabled(!busy && !playing)));
        } else if stored {
            lines.push((Line::Install, MenuItem::new("Install game").icon(&kit::icon::DOWNLOAD).enabled(!busy)));
        }
        if self.storage_on() {
            lines.push((Line::Upload, MenuItem::new(if stored { "Add files to storage\u{2026}" } else { "Add to storage\u{2026}" }).icon(&kit::icon::UPLOAD).enabled(!busy)));
        } else if !here && !stored {
            lines.push((Line::InstallFrom, MenuItem::new("Install from a folder or archive\u{2026}").icon(&kit::icon::DOWNLOAD).enabled(!busy)));
        }
        let mut more: Vec<(Line, MenuItem)> = vec![
            (Line::Edit, MenuItem::new("Edit game").icon(&kit::icon::EDIT)),
            (Line::Collect, MenuItem::new("Collections\u{2026}").icon(&kit::icon::FOLDER)),
            (Line::Refetch, MenuItem::new("Refresh metadata").icon(&kit::icon::REFRESH)),
        ];
        let mut folders: Vec<(Line, MenuItem)> = Vec::new();
        if here {
            folders.push((Line::Local, MenuItem::new("Open local game folder").icon(&kit::icon::FOLDER)));
        }
        if stored {
            folders.push((Line::Storage, MenuItem::new("Open storage folder").icon(&kit::icon::FOLDER)));
        }
        if here {
            more.push((Line::Uninstall, MenuItem::new("Uninstall game\u{2026}").icon(&kit::icon::TRASH_CAN).danger().enabled(!busy && !playing)));
        }
        let groups = [lines, folders, more];
        let mut acts: Vec<Vec<Line>> = Vec::new();
        let mut sections = Vec::new();
        for (n, group) in groups.into_iter().enumerate() {
            if group.is_empty() {
                continue;
            }
            let (a, items): (Vec<Line>, Vec<MenuItem>) = group.into_iter().unzip();
            acts.push(a);
            sections.push(MenuSection { title: (n == 0).then_some(title.as_str()), items });
        }
        let Some((s, i)) = kit::context_menu(ctx, id, &sections) else { return };
        let gid = g.id;
        match acts[s][i] {
            Line::Play => self.run(ctx, move |c| Msg::Quick(true, c.game(gid).map_err(|e| e.to_string()))),
            Line::Install => self.run(ctx, move |c| Msg::Quick(false, c.game(gid).map_err(|e| e.to_string()))),
            Line::Refetch => self.run(ctx, move |c| Msg::Queued(c.nexus_refetch(vec![gid]).map(|_| ()).map_err(|e| e.to_string()))),
            Line::Storage => self.run(ctx, move |c| Msg::Storage(c.game_place(gid).map_err(|e| e.to_string()))),
            line => {
                let act = match line {
                    Line::Uninstall => CardAct::Uninstall,
                    Line::Upload => CardAct::Upload,
                    Line::InstallFrom => CardAct::InstallFrom,
                    Line::Edit => CardAct::Edit,
                    Line::Collect => CardAct::Collect,
                    _ => CardAct::OpenLocal,
                };
                self.run(ctx, move |c| Msg::Menu(act, c.game(gid).map_err(|e| e.to_string())));
            }
        }
    }

    /// A line of a card's menu, now the game is read.
    fn menu_act(&mut self, ctx: &Context, act: CardAct, game: Game) {
        match act {
            CardAct::Uninstall => self.ask_uninstall(ctx, game),
            CardAct::Collect => self.collect(ctx, Collecting::of(&game)),
            CardAct::OpenLocal => match local::installed_here(&game) {
                Some(install) => {
                    if let Err(e) = show_folder(&local::home(std::path::Path::new(&install.folder)).to_string_lossy()) {
                        self.error = Some(e);
                    }
                }
                None => self.error = Some(format!("{} is not installed on this PC.", name_of(game.id, &game.title))),
            },
            CardAct::Upload | CardAct::InstallFrom | CardAct::Edit => {
                let mut o = open_of(game);
                match act {
                    CardAct::Upload => o.uploading = Some(UploadDialog::new(o.game.version.clone())),
                    CardAct::InstallFrom => o.uploading = Some(UploadDialog::install_here(o.game.version.clone())),
                    _ => o.editing = true,
                }
                (self.downloads_view, self.settings_view, self.collections_view) = (false, false, false);
                self.open = Some(o);
            }
        }
    }
}

/// How many save files an uninstall would keep, and their size.
type SavesFound = Result<(usize, u64), String>;

/// A game's page's side margins.
pub(crate) const EDGE: f32 = 28.0;
/// The play button's height.
pub(crate) const PLAY_H: f32 = 48.0;
/// The gap between the play button and the Uninstall button under it.
const UNDER_GAP: f32 = 10.0;

/// The picture across the top of a game's page: its banner, else its
/// first screenshot, else its cover (whichever is kept, not still a web
/// address).
fn banner_of(g: &Game) -> Option<String> {
    std::iter::once(g.banner.as_str())
        .chain(g.screenshots.iter().map(String::as_str))
        .chain(std::iter::once(g.cover.as_str()))
        .find(|n| !n.is_empty() && !n.contains("://"))
        .map(str::to_string)
}

/// A picture filling `rect`, cut to fit and never stretched; where it is
/// cut top and bottom, `toward_top` (0 the top, 0.5 the middle) says where
/// the part kept sits.
pub(crate) fn fill_cropped(painter: &Painter, rect: Rect, (texture, size): (TextureId, Vec2), toward_top: f32) {
    let want = rect.width() / rect.height().max(1.0);
    let has = size.x / size.y.max(1.0);
    let uv = if has > want {
        let w = want / has;
        Rect::from_min_max(pos2((1.0 - w) / 2.0, 0.0), pos2((1.0 + w) / 2.0, 1.0))
    } else {
        let h = has / want;
        let top = (1.0 - h) * toward_top;
        Rect::from_min_max(pos2(0.0, top), pos2(1.0, top + h))
    };
    painter.image(texture, rect, uv, Color32::WHITE);
}

/// From `top` to `bottom` down `rect`, eased, so no band shows where it
/// starts or ends. The colours are premultiplied, so mixing them is plain.
pub(crate) fn fade(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mix = |a: u8, b: u8, f: f32| (a as f32 + (b as f32 - a as f32) * f).round() as u8;
    let mut mesh = egui::Mesh::default();
    const STEPS: u32 = 24;
    for i in 0..=STEPS {
        let f = i as f32 / STEPS as f32;
        let eased = f * f * (3.0 - 2.0 * f);
        let c = Color32::from_rgba_premultiplied(mix(top.r(), bottom.r(), eased), mix(top.g(), bottom.g(), eased), mix(top.b(), bottom.b(), eased), mix(top.a(), bottom.a(), eased));
        let y = rect.top() + rect.height() * f;
        mesh.colored_vertex(pos2(rect.left(), y), c);
        mesh.colored_vertex(pos2(rect.right(), y), c);
        if i > 0 {
            let n = 2 * i;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n + 1, n);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn lighter(c: Color32, k: f32) -> Color32 {
    let up = |v: u8| (v as f32 * k).min(255.0) as u8;
    Color32::from_rgba_premultiplied(up(c.r()), up(c.g()), up(c.b()), c.a())
}

/// The large button on a game's page: the accent gradient, an icon and
/// a word in capitals; `share` fills it as a bar while something runs;
/// `dim` when there is nothing to press.
pub(crate) fn big_button(ui: &mut Ui, t: &Tokens, label: &str, icon: &kit::icon::Icon, enabled: bool, share: Option<f32>, dim: bool) -> egui::Response {
    let ctx = ui.ctx().clone();
    let colour = if dim { t.muted } else { Color32::WHITE };
    let text = kit::text::line(&ctx, label, 16.0, BOLD, colour, 1.2);
    let w = (text.size().x + 76.0).max(176.0).round();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, PLAY_H), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter_at(rect.expand(16.0));
    let lift = ctx.animate_bool_with_time(resp.id, enabled && resp.hovered(), 0.15);
    let r = PLAY_H / 2.0;
    if dim {
        p.rect_filled(rect, r, t.card_soft);
        p.rect_stroke(rect, r, egui::Stroke::new(1.0, t.line), egui::StrokeKind::Inside);
    } else {
        kit::paint::shadow(&p, rect, r, t.shadow[1]);
        let k = 1.0 + 0.14 * lift;
        kit::paint::gradient(&p, rect, r, 135.0, lighter(t.grad.0, k), lighter(t.grad.1, k));
        if let Some(s) = share {
            // what is left to do, darker
            let done = rect.left() + rect.width() * s.clamp(0.0, 1.0);
            let left = Rect::from_min_max(pos2(done, rect.top()), rect.max);
            let corners = if s <= 0.0 { egui::CornerRadius::same(r as u8) } else { egui::CornerRadius { nw: 0, sw: 0, ne: r as u8, se: r as u8 } };
            p.rect_filled(left, corners, Color32::from_black_alpha(110));
        }
        p.rect_stroke(rect, r, egui::Stroke::new(1.0, Color32::from_white_alpha(52)), egui::StrokeKind::Inside);
    }
    let icon = kit::icon::Icon { size: 17.0, ..*icon };
    let whole = icon.size + 10.0 + text.size().x;
    let x = rect.center().x - whole / 2.0;
    kit::icon::paint(&p, &icon, pos2(x + icon.size / 2.0, rect.center().y), colour);
    p.galley(pos2(x + icon.size + 10.0, rect.center().y - text.size().y / 2.0), text, colour);
    if enabled && resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// The Uninstall button under the play button: as big as it, quiet until
/// hovered, then red.
fn uninstall_button(ui: &mut Ui, t: &Tokens, w: f32, enabled: bool) -> egui::Response {
    let ctx = ui.ctx().clone();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, PLAY_H), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter_at(rect.expand(16.0));
    let hot = ctx.animate_bool_with_time(resp.id, enabled && resp.hovered(), 0.15);
    let r = PLAY_H / 2.0;
    let fill = t.card_soft.lerp_to_gamma(t.danger, hot);
    let edge = t.line.lerp_to_gamma(t.danger, hot);
    if hot > 0.0 {
        kit::paint::shadow(&p, rect, r, t.shadow[1]);
    }
    p.rect_filled(rect, r, fill);
    p.rect_stroke(rect, r, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    let colour = if !enabled { t.muted } else { t.text_soft.lerp_to_gamma(Color32::WHITE, hot) };
    let text = kit::text::line(&ctx, "UNINSTALL", 16.0, BOLD, colour, 1.2);
    let icon = kit::icon::Icon { size: 17.0, ..kit::icon::TRASH_CAN };
    let whole = icon.size + 10.0 + text.size().x;
    let x = rect.center().x - whole / 2.0;
    kit::icon::paint(&p, &icon, pos2(x + icon.size / 2.0, rect.center().y), colour);
    p.galley(pos2(x + icon.size + 10.0, rect.center().y - text.size().y / 2.0), text, colour);
    if enabled && resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// The play button of a game there are no files of, here or on the server.
pub(crate) struct NoFiles {
    pub label: &'static str,
    pub icon: &'static kit::icon::Icon,
    pub hint: &'static str,
    pub enabled: bool,
}

pub(crate) enum PlayPress {
    Nothing,
    Failed(String),
    /// Pressed with no files to play or download ([`NoFiles`]).
    NoFiles,
}

/// The large play button: Play when the game is on this PC, Download when
/// the server has its files (an archive, or `has_folder`), what is happening
/// to it while something is, else `none`. It does what it says, and gives
/// where it is.
pub(crate) fn play_or_get(ui: &mut Ui, ctx: &Context, t: &Tokens, client: &Client, game: &Game, has_folder: bool, none: &NoFiles) -> (Rect, PlayPress) {
    let id = game.id;
    let here = local::installed_here(game).is_some();
    let job = local::jobs().into_iter().find(|j| j.game == id && matches!(j.state, local::State::Queued | local::State::Running));
    let best = best_archive(game);
    let (label, icon, enabled, share) = match (&job, local::playing(id)) {
        (_, Some(since)) => (format!("PLAYING \u{b7} {} MIN", since.elapsed().as_secs() / 60), &kit::icon::PLAY, false, None),
        (Some(j), _) => {
            let share = (j.total > 0).then(|| j.done as f32 / j.total as f32);
            let word = j.what.to_uppercase();
            let icon = if j.what.contains("upload") { &kit::icon::UPLOAD } else { &kit::icon::DOWNLOAD };
            (share.map_or(word.clone(), |s| format!("{word} {:.0}%", s * 100.0)), icon, false, share)
        }
        (None, None) if local::updating(id).is_some() => ("UPDATING".to_string(), &kit::icon::REFRESH, false, None),
        (None, None) if here => ("PLAY".to_string(), &kit::icon::PLAY, true, None),
        (None, None) if best.is_some() || has_folder => ("DOWNLOAD GAME".to_string(), &kit::icon::DOWNLOAD, true, None),
        (None, None) => (none.label.to_string(), none.icon, none.enabled, None),
    };
    let idle = job.is_none() && local::playing(id).is_none() && local::updating(id).is_none();
    let nothing = idle && !here && best.is_none() && !has_folder;
    let resp = big_button(ui, t, &label, icon, enabled, share, nothing && !none.enabled);
    let rect = resp.rect;
    let resp = resp.on_hover_text(match () {
        _ if here && local::installed_here(game).is_some_and(|i| crate::translate::translated_copy(std::path::Path::new(&i.folder)).is_some()) => "Launch the translated copy",
        _ if here => "Launch game",
        _ if best.is_some() => "Download and unpack the latest archive from the server",
        _ if has_folder => "Copy the game's folder from the game library to this PC",
        _ => none.hint,
    });
    if !idle {
        ctx.request_repaint_after(Duration::from_millis(500));
    }
    if !resp.clicked() {
        return (rect, PlayPress::Nothing);
    }
    let done = if here {
        local::play(ctx, client, game)
    } else if let Some(a) = best {
        install_check().map(|()| local::install(ctx, client, game, a))
    } else if has_folder {
        install_check().map(|()| local::copy_from_nas(ctx, client, game))
    } else {
        return (rect, PlayPress::NoFiles);
    };
    (rect, done.map_or_else(PlayPress::Failed, |()| PlayPress::Nothing))
}

/// One of what you have done with a game: a small label over its value.
pub(crate) fn stat(ui: &mut Ui, t: &Tokens, label: &str, value: &str) {
    stat_tinted(ui, t, label, value, t.text_soft);
}

pub(crate) fn stat_tinted(ui: &mut Ui, t: &Tokens, label: &str, value: &str, value_color: Color32) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        kit::say(ui, label, 10.5, BOLD, t.muted);
        kit::say(ui, value, 13.5, SEMIBOLD, value_color);
    });
}

pub(crate) fn stat_divider(ui: &mut Ui, t: &Tokens) {
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, 28.0), Sense::hover());
    ui.painter().line_segment([rect.center_top(), rect.center_bottom()], egui::Stroke::new(1.0, t.line));
}

/// One key-value row in the read-only Details sidebar.
fn detail_row(ui: &mut Ui, t: &Tokens, label: &str, value: &str, value_color: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        kit::say(ui, label, 12.5, REGULAR, t.muted);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let max_w = ui.available_width().max(40.0);
            let g = kit::text::line(ui.ctx(), value, 12.5, SEMIBOLD, value_color, 1.3);
            let w = g.size().x.min(max_w);
            let (rect, resp) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
            paint_truncated(ui.painter(), value, 12.5, SEMIBOLD, value_color, rect.min, max_w);
            if g.size().x > max_w {
                resp.on_hover_text(value);
            }
        });
    });
}

/// Reusable gallery lightbox with left/right arrow overlays, top-right close
/// button, keyboard navigation, and clickable pagination dots where the active
/// dot extends into a pill. Returns the next index, or `None` when closed.
pub(crate) fn paint_gallery_lightbox(
    ctx: &Context,
    t: &Tokens,
    id: Id,
    title: &str,
    picture: Option<(TextureId, Vec2)>,
    place: usize,
    total: usize,
) -> Option<usize> {
    if total == 0 {
        return None;
    }
    let place = place.min(total - 1);
    let screen = ctx.content_rect();
    let width = (screen.width() * 0.86).min(1500.0);
    let head = if title.is_empty() {
        format!("{} / {}", place + 1, total)
    } else {
        format!("{title} \u{b7} {} / {}", place + 1, total)
    };
    let (next_state, dismissed) = kit::dialog(ctx, id, width, &head, |ui| {
        let mut target: Option<Option<usize>> = None;
        let room = vec2(ui.available_width(), (screen.height() * 0.72).max(240.0));
        let (stage, _) = ui.allocate_exact_size(room, Sense::hover());
        let p = ui.painter_at(stage);
        p.rect_filled(stage, 12.0, t.viewer_bg);
        match picture {
            Some((tex, size)) => {
                let scale = (room.x / size.x).min(room.y / size.y).min(2.0);
                let shown = Rect::from_center_size(stage.center(), size * scale);
                p.image(tex, shown, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            None => {
                let galley = kit::text::line(ctx, "Loading\u{2026}", 13.0, REGULAR, t.muted, 1.3);
                p.galley(stage.center() - galley.size() / 2.0, galley, t.muted);
            }
        }
        // Top-right close icon button
        let close_pos = pos2(stage.right() - 24.0, stage.top() + 24.0);
        let close_resp = ui.interact(Rect::from_center_size(close_pos, vec2(32.0, 32.0)), id.with("close"), Sense::click());
        let ch = ctx.animate_bool_with_time(id.with("close-h"), close_resp.hovered(), 0.12);
        p.circle_filled(close_pos, 15.0, Color32::from_rgba_unmultiplied(12, 13, 20, (165.0 + 60.0 * ch) as u8));
        p.circle_stroke(close_pos, 15.0, egui::Stroke::new(1.0, Color32::from_white_alpha((55.0 + 70.0 * ch) as u8)));
        kit::icon::paint(&p, &kit::icon::Icon { size: 10.0, ..kit::icon::CLOSE }, close_pos, Color32::WHITE);
        if close_resp.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if close_resp.clicked() {
            target = Some(None);
        }

        // Left & right navigation arrow buttons overlaid on the stage sides
        if total > 1 {
            let nav_arrow = |ui: &mut Ui, center: Pos2, icon: &kit::icon::Icon, enabled: bool, salt: &str| -> bool {
                let r = ui.interact(Rect::from_center_size(center, vec2(44.0, 44.0)), id.with(salt), if enabled { Sense::click() } else { Sense::hover() });
                let h = ctx.animate_bool_with_time(id.with((salt, "h")), enabled && r.hovered(), 0.12);
                let a = if enabled { 1.0 } else { 0.3 };
                let rad = 20.0 + 1.5 * h;
                p.circle_filled(center + vec2(0.0, 2.0), rad, Color32::from_black_alpha((a * 80.0) as u8));
                p.circle_filled(center, rad, Color32::from_rgba_unmultiplied(12, 13, 20, (a * (165.0 + 55.0 * h)) as u8));
                let rim = if h > 0.05 { kit::paint::lerp(Color32::from_white_alpha(65), t.accent, h) } else { Color32::from_white_alpha((a * 65.0) as u8) };
                p.circle_stroke(center, rad, egui::Stroke::new(1.2, rim));
                let glyph = kit::icon::Icon { size: 16.0, ..*icon };
                kit::icon::paint(&p, &glyph, center, Color32::WHITE.gamma_multiply(a));
                if enabled && r.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                enabled && r.clicked()
            };
            if nav_arrow(ui, pos2(stage.left() + 30.0, stage.center().y), &kit::icon::BACK, place > 0, "prev") {
                target = Some(Some(place - 1));
            }
            if nav_arrow(ui, pos2(stage.right() - 30.0, stage.center().y), &kit::icon::CHEVRON, place + 1 < total, "next") {
                target = Some(Some(place + 1));
            }
        }

        // Centered pagination dots below the image: active dot extends into a pill
        if total > 1 {
            ui.add_space(10.0);
            const MAX_DOTS: usize = 13;
            let (start, end) = if total <= MAX_DOTS {
                (0, total)
            } else {
                let half = MAX_DOTS / 2;
                let s = place.saturating_sub(half).min(total - MAX_DOTS);
                (s, s + MAX_DOTS)
            };
            let dot_h = 7.0f32;
            let gap = 7.0f32;
            let widths: Vec<f32> = (start..end)
                .map(|idx| {
                    let active = ctx.animate_bool_with_time(id.with(("dot", idx)), idx == place, 0.18);
                    dot_h + 17.0 * active
                })
                .collect();
            let row_w: f32 = widths.iter().sum::<f32>() + gap * (widths.len().saturating_sub(1) as f32);
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
            let mut x = bar.center().x - row_w * 0.5;
            let cy = bar.center().y;
            let dp = ui.painter();
            for (offset, w) in widths.iter().enumerate() {
                let idx = start + offset;
                let pill = Rect::from_min_size(pos2(x, cy - dot_h * 0.5), vec2(*w, dot_h));
                let hit = ui.interact(pill.expand2(vec2(3.0, 6.0)), id.with(("dot-hit", idx)), Sense::click());
                let active = idx == place;
                let h = ctx.animate_bool_with_time(id.with(("dot-h", idx)), hit.hovered(), 0.12);
                let col = if active {
                    t.accent
                } else {
                    kit::paint::lerp(t.line_strong, t.text_soft, h)
                };
                dp.rect_filled(pill, dot_h * 0.5, col);
                if hit.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if hit.clicked() {
                    target = Some(Some(idx));
                }
                x += *w + gap;
            }
        }

        ctx.input(|i| {
            if i.key_pressed(egui::Key::ArrowLeft) && place > 0 {
                target = Some(Some(place - 1));
            }
            if i.key_pressed(egui::Key::ArrowRight) && place + 1 < total {
                target = Some(Some(place + 1));
            }
        });
        target
    });
    if dismissed {
        None
    } else {
        match next_state {
            Some(chosen) => chosen,
            None => Some(place),
        }
    }
}

/// The circular favourite button next to PLAY on a game's page: glows with
/// the multicolored pastel shimmer when active.
/// A round pen over a picture: opens its chooser.
fn pen_button(ui: &mut Ui, t: &Tokens, rect: Rect, id: Id) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    let hover = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.14);
    let p = ui.painter_at(rect.expand(2.0));
    let r = rect.width() / 2.0;
    p.circle_filled(rect.center(), r, Color32::from_black_alpha(150 + (60.0 * hover) as u8));
    p.circle_stroke(rect.center(), r - 0.5, egui::Stroke::new(1.2, kit::paint::lerp(Color32::from_white_alpha(70), t.accent, hover)));
    let glyph = kit::icon::Icon { size: 16.0, ..kit::icon::EDIT };
    kit::icon::paint(&p, &glyph, rect.center(), Color32::WHITE);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub(crate) fn hero_fav_button(ui: &mut Ui, t: &Tokens, active: bool, seed: f32) -> egui::Response {
    let ctx = ui.ctx().clone();
    let dark = t.mode == kit::Mode::Dark;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::click());
    let hover = ctx.animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.14);
    let p = ui.painter_at(rect.expand(16.0));
    let r = rect.width() / 2.0;
    if active {
        kit::paint::shimmer_glow(&p, rect, r, 10.0 + 3.0 * hover, 0.78 + 0.22 * hover, seed, dark);
    }
    let fill = if active {
        kit::paint::lerp(t.card, t.card_hover, hover)
    } else {
        kit::paint::lerp(t.card_soft, t.card_hover, hover)
    };
    p.circle_filled(rect.center(), r, fill);
    if active {
        kit::paint::shimmer_border(&p, rect.shrink(0.5), r - 0.5, 1.6, 0.9, seed, dark);
    } else {
        let edge = kit::paint::lerp(t.line, t.line_strong, hover);
        p.circle_stroke(rect.center(), r, egui::Stroke::new(1.2, edge));
    }
    let heart_col = if active {
        let time = ctx.input(|i| i.time) as f32;
        kit::shimmer(vec2(seed * 23.0, 8.0), time, dark)
    } else {
        kit::paint::lerp(t.muted, t.text, hover)
    };
    let glyph = if active { kit::icon::Icon { size: 19.0, ..kit::icon::HEART_FILLED } } else { kit::icon::Icon { size: 19.0, ..kit::icon::HEART } };
    kit::icon::paint(&p, &glyph, rect.center() + vec2(0.0, 0.5), heart_col);
    if resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(if active { "Remove from favorites" } else { "Add to favorites" })
}

/// Two versions by their numbers in turn (0.10 after 0.9.1); `Equal`
/// when either has none.
fn version_order(a: &str, b: &str) -> std::cmp::Ordering {
    let numbers = |v: &str| -> Vec<u64> { v.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).filter_map(|p| p.parse().ok()).collect() };
    let (x, y) = (numbers(a), numbers(b));
    if x.is_empty() || y.is_empty() { std::cmp::Ordering::Equal } else { x.cmp(&y) }
}

/// The archive a quick install takes: the newest version; of the same
/// version, your copy (it holds your saves), then the latest added.
fn best_archive(g: &Game) -> Option<&GameArchive> {
    g.archives.iter().filter(|a| a.kind != local::SAVES).max_by(|a, b| {
        version_order(&a.version, &b.version).then((a.kind == "your-copy").cmp(&(b.kind == "your-copy"))).then(a.added_ms.cmp(&b.added_ms))
    })
}

/// Installing needs a games folder on this PC.
fn install_check() -> Result<(), String> {
    if local::settings().games.trim().is_empty() {
        Err("Set where games install on this PC first, in Nexus settings.".into())
    } else {
        Ok(())
    }
}

/// A cover filled from its foot up to `share` in `colour` (a translation's
/// stage and how far it is), a bright line at the fill's top and the
/// percentage in the middle (`words` fades it, for the hover button). With
/// no share yet (work of unknown length) the whole cover breathes in the colour.
fn paint_card_progress(painter: &Painter, ctx: &Context, inner: Rect, game: u64, colour: Color32, share: Option<f32>, words: f32) {
    const R: f32 = 12.0;
    let tint = |a: f32| Color32::from_rgba_unmultiplied(colour.r(), colour.g(), colour.b(), (a.clamp(0.0, 1.0) * 255.0) as u8);
    let Some(share) = share else {
        let beat = (ctx.input(|i| i.time) * 2.2).sin() as f32 * 0.5 + 0.5;
        painter.rect_filled(inner, R, tint(0.14 + 0.2 * beat));
        ctx.request_repaint_after(Duration::from_millis(33));
        return;
    };
    ctx.request_repaint_after(Duration::from_millis(500));
    let share = kit::paint::transition(ctx, Id::unique(("nexus-card-progress", game)), share.clamp(0.0, 1.0), 0.4, kit::paint::EASE);
    let h = inner.height() * share;
    if h >= 1.0 {
        let fill = Rect::from_min_max(pos2(inner.left(), inner.bottom() - h), inner.max);
        // round at the foot like the cover; at the top only as it reaches the cover's top
        let foot = R.min(h) as u8;
        let top = (R - (fill.top() - inner.top())).clamp(0.0, R) as u8;
        painter.rect_filled(fill, egui::CornerRadius { nw: top, ne: top, sw: foot, se: foot }, tint(0.5));
        if top == 0 {
            painter.hline(fill.x_range(), fill.top(), egui::Stroke::new(2.0, colour));
        }
    }
    if words > 0.01 {
        let g = kit::text::line(ctx, &format!("{:.0}%", share * 100.0), 17.0, BOLD, Color32::WHITE, 1.1);
        let at = inner.center() - g.size() / 2.0;
        painter.galley_with_override_text_color(at + vec2(0.0, 1.5), g.clone(), Color32::from_black_alpha((words * 170.0) as u8));
        painter.galley_with_override_text_color(at, g, Color32::WHITE.gamma_multiply(words));
    }
}

/// What a cover's quick button does: Play when downloaded on this PC,
/// Download when not yet downloaded.
#[derive(Clone, Copy, PartialEq)]
enum Knob {
    /// Downloaded / installed on this PC: play it.
    Play,
    /// Not on this PC yet, archive ready on the server: install it.
    Install,
    /// Not on this PC or the server yet: open its page to download a release.
    Fetch,
    /// As `Fetch`, with storage on: its files are still to be uploaded to
    /// storage, so the arrow points up.
    Send,
    /// Being installed, copied or packed up: how far, if known.
    Busy(Option<f32>),
    /// Running now.
    Playing,
}

/// The sleek circular Play / Download button on a cover. Shown on hover of
/// the card (Play when downloaded, Download when not) and stays visible while
/// installing or running.
fn paint_knob(painter: &Painter, t: &Tokens, centre: Pos2, base_r: f32, knob: Knob, visible: f32, press: f32) {
    let ctx = painter.ctx();
    let time = ctx.input(|i| i.time) as f32;
    let alpha = visible.clamp(0.0, 1.0);
    let r = base_r * (0.86 + 0.14 * alpha + 0.08 * press);
    let disc = Rect::from_center_size(centre, Vec2::splat(r * 2.0));
    let lively = knob == Knob::Playing || (alpha > 0.15 && matches!(knob, Knob::Play | Knob::Install | Knob::Fetch | Knob::Send));
    if lively {
        let strength = if knob == Knob::Playing { 0.9 } else { alpha * (0.45 + 0.55 * press) };
        for k in 0..2 {
            let phase = (time * 0.65 + k as f32 * 0.5).fract();
            let reach = r * (1.0 + 0.65 * phase);
            let a = ((1.0 - phase) * (1.0 - phase) * strength * 145.0) as u8;
            painter.circle_stroke(centre, reach, egui::Stroke::new(1.6, t.accent.gamma_multiply_u8(a)));
        }
        if !ctx.input(|i| i.viewport().minimized.unwrap_or(false)) {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }
    // Grounded soft shadow
    painter.circle_filled(centre + vec2(0.0, 2.5), r + 1.5, Color32::from_black_alpha((alpha * 95.0) as u8));
    match knob {
        Knob::Play | Knob::Playing | Knob::Install | Knob::Fetch | Knob::Send => {
            let k = 1.0 + 0.14 * press;
            match knob {
                Knob::Play | Knob::Playing | Knob::Install => {
                    let from = lighter(t.grad.0, k).gamma_multiply(alpha);
                    let to = lighter(t.grad.1, k).gamma_multiply(alpha);
                    kit::paint::gradient(painter, disc, r, 135.0, from, to);
                }
                Knob::Fetch | Knob::Send => {
                    // Frosted dark glass that fills Nexus green when hovering the button itself
                    painter.circle_filled(centre, r, Color32::from_rgba_unmultiplied(12, 14, 20, (alpha * (1.0 - press * 0.5) * 205.0) as u8));
                    if press > 0.01 {
                        let from = lighter(t.grad.0, k).gamma_multiply(alpha * press);
                        let to = lighter(t.grad.1, k).gamma_multiply(alpha * press);
                        kit::paint::gradient(painter, disc, r, 135.0, from, to);
                    }
                }
                Knob::Busy(_) => {}
            }
            painter.circle_stroke(centre, r, egui::Stroke::new(1.2, Color32::from_white_alpha((alpha * 88.0) as u8)));
            let ink = Color32::WHITE.gamma_multiply(alpha);
            match knob {
                Knob::Play | Knob::Playing => {
                    let icon = kit::icon::Icon { size: (r * 0.95).round(), ..kit::icon::PLAY };
                    kit::icon::paint(painter, &icon, centre + vec2(r * 0.07, 0.0), ink);
                }
                Knob::Install | Knob::Fetch | Knob::Send => {
                    let lift = (time * 4.5).sin() * 1.2 * press;
                    let icon = kit::icon::Icon { size: (r * 0.92).round(), ..if knob == Knob::Send { kit::icon::UPLOAD } else { kit::icon::DOWNLOAD } };
                    kit::icon::paint(painter, &icon, centre + vec2(0.0, lift), ink);
                }
                Knob::Busy(_) => {}
            }
        }
        Knob::Busy(share) => {
            painter.circle_filled(centre, r, Color32::from_rgba_unmultiplied(12, 13, 20, (alpha * 215.0) as u8));
            painter.circle_stroke(centre, r, egui::Stroke::new(1.2, Color32::from_white_alpha((alpha * 50.0) as u8)));
            let track = r - 4.0;
            painter.circle_stroke(centre, track, egui::Stroke::new(2.8, Color32::from_white_alpha((alpha * 42.0) as u8)));
            let (from, sweep) = match share {
                Some(s) => (-std::f32::consts::FRAC_PI_2, s.clamp(0.0, 1.0) * std::f32::consts::TAU),
                None => (time * 3.8, std::f32::consts::FRAC_PI_2 * 1.1),
            };
            let points: Vec<Pos2> = (0..=40).map(|i| from + sweep * i as f32 / 40.0).map(|a| centre + vec2(a.cos(), a.sin()) * track).collect();
            let arc_col = t.accent.gamma_multiply(alpha);
            if let (Some(&first), Some(&last)) = (points.first(), points.last()) {
                painter.circle_filled(first, 1.4, arc_col);
                painter.circle_filled(last, 1.4, arc_col);
            }
            painter.add(egui::Shape::line(points, egui::Stroke::new(2.8, arc_col)));
            if let Some(s) = share {
                let galley = kit::text::line(ctx, &format!("{:.0}%", s * 100.0), (r * 0.42).max(10.0), BOLD, Color32::WHITE, 1.1);
                painter.galley(centre - galley.size() / 2.0, galley, Color32::WHITE);
            }
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }
}

/// Format an engine slug nicely for compact cover pills.
pub(crate) fn pretty_engine(raw: &str) -> String {
    match raw.trim().to_lowercase().as_str() {
        "renpy" | "ren'py" => "Ren'Py".into(),
        "rpgm" | "rpgmaker" | "rpg maker" => "RPGM".into(),
        "unity" => "Unity".into(),
        "unreal" | "ue4" | "ue5" | "unreal engine" => "Unreal".into(),
        "html" | "twine" | "web" => "HTML".into(),
        "wolf" | "wolf rpg" => "Wolf".into(),
        "godot" => "Godot".into(),
        "qsp" => "QSP".into(),
        "rags" => "RAGS".into(),
        "flash" => "Flash".into(),
        "java" => "Java".into(),
        _ => raw.trim().to_string(),
    }
}

/// Compact playtime for card captions (`4.2h`, `35m`, or empty if never played).
fn short_hours(seconds: u64) -> String {
    match seconds {
        0 => String::new(),
        s if s < 3600 => format!("{}m", s.div_ceil(60)),
        s => format!("{:.1}h", s as f64 / 3600.0),
    }
}

/// Single-line text truncated with an ellipsis (`…`) when wider than `max_w`.
pub(crate) fn paint_truncated(painter: &Painter, text: &str, size: f32, weight: f32, color: Color32, at: Pos2, max_w: f32) {
    let ctx = painter.ctx();
    if max_w <= 4.0 || text.is_empty() {
        return;
    }
    let full = kit::text::line(ctx, text, size, weight, color, 1.3);
    if full.size().x <= max_w {
        painter.galley(at, full, color);
        return;
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let probe: String = chars[..mid].iter().collect::<String>().trim_end().to_string() + "\u{2026}";
        if kit::text::line(ctx, &probe, size, weight, color, 1.3).size().x <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let shown = if lo == 0 {
        "\u{2026}".to_string()
    } else {
        format!("{}\u{2026}", chars[..lo].iter().collect::<String>().trim_end())
    };
    let g = kit::text::line(ctx, &shown, size, weight, color, 1.3);
    painter.with_clip_rect(Rect::from_min_size(at, vec2(max_w, g.size().y + 2.0))).galley(at, g, color);
}

/// Intentional coverless card art: subtle deterministic atmospheric gradient
/// derived from the game's title, faint gamepad watermark, and crisp title.
pub(crate) fn paint_placeholder_cover(painter: &Painter, ctx: &Context, t: &Tokens, inner: Rect, title: &str, developer: &str) {
    let hue = kit::tag_hue(title) as f32;
    let dark = t.mode == kit::Mode::Dark;
    let (top, bot) = if dark {
        (kit::hsl(hue, 0.34, 0.21), kit::hsl((hue + 38.0) % 360.0, 0.28, 0.12))
    } else {
        (kit::hsl(hue, 0.32, 0.88), kit::hsl((hue + 38.0) % 360.0, 0.26, 0.80))
    };
    kit::paint::gradient(painter, inner, 12.0, 145.0, top, bot);
    let mark = kit::icon::Icon { size: (inner.width() * 0.24).clamp(32.0, 44.0).round(), stroke: Some(1.6), ..kit::icon::GAMEPAD };
    let mark_col = if dark { Color32::from_white_alpha(38) } else { Color32::from_black_alpha(34) };
    kit::icon::paint(painter, &mark, pos2(inner.center().x, inner.top() + 34.0), mark_col);
    let g = kit::text::wrapped(ctx, title, 14.0, BOLD, t.text, 1.2, (inner.width() - 24.0).max(40.0));
    let title_y = (inner.top() + 62.0).min(inner.center().y - 30.0 - g.size().y);
    let at = pos2(inner.center().x - g.size().x / 2.0, title_y.max(inner.top() + 52.0));
    painter.galley(at, g.clone(), t.text);
    if !developer.is_empty() && at.y + g.size().y + 18.0 < inner.center().y - 24.0 {
        let dev = kit::text::line(ctx, developer, 11.5, REGULAR, t.muted, 1.2);
        let dx = inner.center().x - (dev.size().x.min(inner.width() - 20.0)) / 2.0;
        paint_truncated(painter, developer, 11.5, REGULAR, t.muted, pos2(dx, at.y + g.size().y + 4.0), inner.width() - 20.0);
    }
}

/// Crisp top-right favourite badge: frosted dark-glass circle with a clean
/// filled shimmer-tinted heart when favourited, or an outlined heart on hover.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_fav_badge(painter: &Painter, ctx: &Context, center: Pos2, active: bool, show: f32, hover: f32, seed: f32, dark: bool) {
    let a = show.clamp(0.0, 1.0);
    let r = 12.5 + 1.0 * hover;
    painter.circle_filled(center + vec2(0.0, 1.5), r, Color32::from_black_alpha((a * 75.0) as u8));
    painter.circle_filled(center, r, Color32::from_rgba_unmultiplied(12, 13, 20, (a * (178.0 + 42.0 * hover)) as u8));
    let time = ctx.input(|i| i.time) as f32;
    let shimmer_col = kit::shimmer(vec2(seed * 29.0, 11.0), time, true);
    let rim = if active {
        shimmer_col.gamma_multiply(a * (0.75 + 0.25 * hover))
    } else {
        Color32::from_white_alpha((a * (65.0 + 85.0 * hover)) as u8)
    };
    painter.circle_stroke(center, r, egui::Stroke::new(1.2, rim));
    if active {
        let heart = kit::icon::Icon { size: 13.0 + 0.8 * hover, ..kit::icon::HEART_FILLED };
        let col = if dark { shimmer_col } else { kit::paint::lerp(kit::tokens::hex(0xff5b8d), shimmer_col, 0.45) };
        kit::icon::paint(painter, &heart, center + vec2(0.0, 0.5), col.gamma_multiply(a));
    } else {
        let heart = kit::icon::Icon { size: 13.0 + 0.8 * hover, stroke: Some(2.0), ..kit::icon::HEART };
        let col = Color32::WHITE.gamma_multiply(a * (0.82 + 0.18 * hover));
        kit::icon::paint(painter, &heart, center + vec2(0.0, 0.5), col);
    }
}

/// Top-left gradient status pill (`UPDATE` or `PLAYING`).
fn paint_status_pill(painter: &Painter, ctx: &Context, t: &Tokens, at: Pos2, label: &str) -> f32 {
    let g = kit::text::line(ctx, label, 10.0, BOLD, Color32::WHITE, 1.1);
    let pill = Rect::from_min_size(at, vec2(g.size().x + 14.0, g.size().y + 7.0));
    let r = pill.height() / 2.0;
    painter.rect_filled(pill.translate(vec2(0.0, 1.5)), r, Color32::from_black_alpha(95));
    kit::paint::gradient(painter, pill, r, 135.0, t.grad.0, t.grad.1);
    painter.rect_stroke(pill, r, egui::Stroke::new(1.0, Color32::from_white_alpha(60)), egui::StrokeKind::Inside);
    kit::text::in_middle(painter, pill, pill.left() + 7.0, g, Color32::WHITE);
    pill.right()
}

/// Frosted pill outlined in the accent ("ready", "cheats"); returns its right edge.
fn paint_accent_pill(painter: &Painter, ctx: &Context, t: &Tokens, bottom_left: Pos2, label: &str) -> f32 {
    let g = kit::text::line(ctx, label, 10.0, SEMIBOLD, Color32::WHITE, 1.1);
    let size = vec2(g.size().x + 14.0, 19.0);
    let pill = Rect::from_min_size(pos2(bottom_left.x, bottom_left.y - size.y), size);
    let r = size.y / 2.0;
    painter.rect_filled(pill, r, Color32::from_rgba_unmultiplied(10, 12, 18, 195));
    painter.rect_stroke(pill, r, egui::Stroke::new(1.0, t.accent.gamma_multiply(0.55)), egui::StrokeKind::Inside);
    kit::text::in_middle(painter, pill, pill.left() + 7.0, g, Color32::WHITE);
    pill.right()
}

/// Compact frosted dark-glass pill anchored at `bottom_left` (for engine badge).
fn paint_glass_pill(painter: &Painter, ctx: &Context, bottom_left: Pos2, label: &str, max_w: f32) {
    let g = kit::text::line(ctx, label, 10.0, SEMIBOLD, Color32::from_white_alpha(230), 1.1);
    let w = (g.size().x + 12.0).min(max_w);
    let pill = Rect::from_min_size(pos2(bottom_left.x, bottom_left.y - 19.0), vec2(w, 19.0));
    let r = pill.height() / 2.0;
    painter.rect_filled(pill, r, Color32::from_rgba_unmultiplied(10, 12, 18, 185));
    painter.rect_stroke(pill, r, egui::Stroke::new(1.0, Color32::from_white_alpha(38)), egui::StrokeKind::Inside);
    if w < g.size().x + 12.0 {
        paint_truncated(painter, label, 10.0, SEMIBOLD, Color32::from_white_alpha(235), pos2(pill.left() + 6.0, pill.center().y - 6.5), (w - 12.0).max(8.0));
    } else {
        kit::text::in_middle(painter, pill, pill.left() + 6.0, g, Color32::WHITE);
    }
}

fn rating_said(rating: f32) -> String {
    if rating > 0.0 { format!("Rating: {rating:.1} / 5") } else { "Rating: Unrated".into() }
}

/// Compact frosted dark-glass rating badge anchored at `bottom_right` with crisp gold star.
pub(crate) fn paint_rating_pill(painter: &Painter, ctx: &Context, bottom_right: Pos2, rating: f32) {
    let text = format!("{rating:.1}");
    let g = kit::text::line(ctx, &text, 10.5, BOLD, Color32::WHITE, 1.1);
    let size = vec2(g.size().x + 22.0, 19.0);
    let pill = Rect::from_min_size(pos2(bottom_right.x - size.x, bottom_right.y - size.y), size);
    let r = size.y / 2.0;
    painter.rect_filled(pill, r, Color32::from_rgba_unmultiplied(10, 12, 18, 195));
    painter.rect_stroke(pill, r, egui::Stroke::new(1.0, Color32::from_white_alpha(38)), egui::StrokeKind::Inside);
    let star = kit::icon::Icon { size: 10.5, ..kit::icon::STAR_FILLED };
    kit::icon::paint(painter, &star, pos2(pill.left() + 9.5, pill.center().y), kit::tokens::hex(0xffd166));
    kit::text::in_middle(painter, pill, pill.left() + 16.5, g, Color32::WHITE);
}

/// Site-tinted pill chip for itch.io, DLsite, F95zone, TFGamesSite, etc.
/// Follows Hyrust's `tag_chip` look (14% wash + 38% border) with a tiny external-link icon.
pub(crate) fn paint_site_chip(ui: &mut Ui, t: &Tokens, site: &str, label: &str) -> egui::Response {
    let dark = t.mode == kit::Mode::Dark;
    let ink = match site.to_lowercase().as_str() {
        s if s.contains("itch") => if dark { kit::tokens::hex(0xff7b7b) } else { kit::tokens::hex(0xc93535) },
        s if s.contains("dlsite") => if dark { kit::tokens::hex(0x6ea8ff) } else { kit::tokens::hex(0x2158b8) },
        s if s.contains("f95") => if dark { kit::tokens::hex(0xff758f) } else { kit::tokens::hex(0xc22b4d) },
        s if s.contains("tfgames") => if dark { kit::tokens::hex(0xffc062) } else { kit::tokens::hex(0xb36b00) },
        _ => t.accent,
    };
    let g = kit::text::line(ui.ctx(), label, 11.5, SEMIBOLD, ink, 1.2);
    let size = vec2(g.size().x + 28.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let h = kit::paint::fade(ui.ctx(), resp.id.with("h"), resp.hovered(), kit::paint::QUICK);
    let fill = kit::tokens::mix(ink, 0.14 + 0.10 * h, Color32::TRANSPARENT);
    let edge = kit::tokens::mix(ink, 0.38 + 0.25 * h, Color32::TRANSPARENT);
    let p = ui.painter();
    p.rect(rect, kit::paint::corner(rect.height() / 2.0), fill, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    kit::text::in_middle(p, rect, rect.left() + 9.0, g, ink);
    let ext = kit::icon::Icon { size: 10.5, ..kit::icon::EXTERNAL };
    kit::icon::paint(p, &ext, pos2(rect.right() - 10.5, rect.center().y), ink.gamma_multiply(0.85));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// The site offers a newer version than yours (as the server's `newer`).
fn hyrust_has_update(g: &Game) -> bool {
    let numbers = |v: &str| -> Vec<u64> { v.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).filter_map(|p| p.parse().ok()).collect() };
    let norm = |v: &str| v.trim().trim_start_matches(['v', 'V']).to_lowercase();
    if g.version.trim().is_empty() || g.your_version.trim().is_empty() {
        return false;
    }
    let (x, y) = (numbers(&g.version), numbers(&g.your_version));
    if x.is_empty() || y.is_empty() { norm(&g.version) != norm(&g.your_version) } else { x > y }
}

/// When a day was, said short (UTC; the sites give days, not hours).
pub(crate) fn day(ms: u64) -> String {
    let days = (ms / 86_400_000) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// A speed graph: the last minute's speeds, the newest on the right, with a
/// soft Nexus-accent area fill and current/peak readouts.
fn speed_graph(ui: &mut Ui, t: &Tokens, history: &[f32], width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 56.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(rect, 10.0, t.card_soft, egui::Stroke::new(1.0, t.line), egui::StrokeKind::Inside);
    for frac in [0.33, 0.66] {
        let y = rect.top() + rect.height() * frac;
        painter.line_segment([pos2(rect.left() + 1.0, y), pos2(rect.right() - 1.0, y)], egui::Stroke::new(1.0, t.line.gamma_multiply(0.45)));
    }
    let top = history.iter().copied().fold(1.0f32, f32::max);
    let now = history.last().copied().unwrap_or(0.0);
    if history.len() >= 2 {
        let step = (rect.width() - 4.0) / (history.len() - 1).max(1) as f32;
        let points: Vec<egui::Pos2> = history
            .iter()
            .enumerate()
            .map(|(i, v)| pos2(rect.left() + 2.0 + i as f32 * step, rect.bottom() - 4.0 - (v / top) * (rect.height() - 22.0)))
            .collect();
        let mut fill = egui::Mesh::default();
        let top_col = t.accent.gamma_multiply(0.32);
        let bot_col = Color32::TRANSPARENT;
        for (i, &pt) in points.iter().enumerate() {
            fill.colored_vertex(pt, top_col);
            fill.colored_vertex(pos2(pt.x, rect.bottom() - 1.0), bot_col);
            if i > 0 {
                let n = (i * 2) as u32;
                fill.add_triangle(n - 2, n - 1, n);
                fill.add_triangle(n - 1, n + 1, n);
            }
        }
        painter.add(egui::Shape::mesh(fill));
        painter.add(egui::Shape::line(points, egui::Stroke::new(2.0, t.accent)));
    }
    let peak = kit::text::line(ui.ctx(), &format!("peak {}/s", size(top as u64)), 10.5, SEMIBOLD, t.muted, 1.2);
    painter.galley(rect.left_top() + vec2(8.0, 5.0), peak, t.muted);
    let cur = kit::text::line(ui.ctx(), &format!("{}/s", size(now as u64)), 10.5, BOLD, t.accent, 1.2);
    painter.galley(pos2(rect.right() - 8.0 - cur.size().x, rect.top() + 5.0), cur, t.accent);
}

impl NexusPage {
    // ------------------------------------------------------------ game page: updates

    fn updates_card(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, o: &mut Open, width: f32) {
        let storage = self.storage_on();
        let id = o.game.id;
        let running: Vec<NexusTask> = self.tasks.iter().filter(|k| k.games.contains(&id) && matches!(k.state, NexusTaskState::Queued | NexusTaskState::Running | NexusTaskState::Waiting)).cloned().collect();
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                kit::say(ui, "Releases & Downloads", 14.0, BOLD, t.text);
                let checking = running.iter().any(|k| k.kind == NexusTaskKind::Check);
                let can = !o.game.sources.is_empty() && !checking;
                if ui.add(Button::new(if checking { "Checking\u{2026}" } else { "Check for updates" }).small().enabled(can)).on_hover_text("Check source URLs for newer versions and download links").clicked() {
                    self.run(ctx, move |c| Msg::Said(c.nexus_check(vec![id]).map(|k| queued(&k)).map_err(|e| e.to_string())));
                }
                if !o.game.sources.is_empty()
                    && ui
                        .add(Button::new(if checking { "Refetching\u{2026}" } else { "Refetch images & metadata" }).small().icon(&kit::icon::REFRESH).enabled(can))
                        .on_hover_text("Re-download cover, banner, screenshots, and metadata from source URLs")
                        .clicked()
                {
                    self.run(ctx, move |c| Msg::Said(c.nexus_refetch(vec![id]).map(|k| queued(&k)).map_err(|e| e.to_string())));
                }
            });
            if o.game.sources.is_empty() {
                note(ui, "Add a source URL (click Edit) to check F95zone, itch.io, DLsite, or TFGamesSite for updates.", t);
            }
            for k in &running {
                let Some((title, message)) = task_said(k) else { continue };
                let line = if message.is_empty() { format!("{title} ({:?})", k.state).to_lowercase() } else { format!("{title}: {message}") };
                wrapped(ui, &line, 12.5, t.text_soft);
                if k.kind == NexusTaskKind::Download && k.total > 0 {
                    kit::progress(ui, Some(k.done as f32 / k.total as f32), Some((width - 32.0).min(420.0)));
                }
            }
            if let Some((said, bad)) = &self.said {
                wrapped(ui, said, 12.5, if *bad { t.danger } else { t.text_soft });
            }
            for (i, r) in o.game.releases.iter().take(6).enumerate() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    kit::say(ui, if r.version.is_empty() { "Release" } else { &r.version }, 13.0, SEMIBOLD, t.text);
                    if let Some(d) = r.date_ms {
                        kit::say(ui, &day(d), 12.0, REGULAR, t.muted);
                    }
                    if i == 0 && crate::nexus::hyrust_has_update(&o.game) {
                        kit::chip(ui, "Update available", Chip::Active, false);
                    }
                });
                if !r.notes.is_empty() {
                    let notes: String = r.notes.chars().take(400).collect();
                    note(ui, &notes, t);
                }
                for l in &r.links {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        kit::chip(ui, &l.platform, Chip::Plain, false);
                        let label = if l.label.is_empty() { l.host.clone() } else { l.label.clone() };
                        kit::say(ui, &label, 12.5, REGULAR, t.text_soft).on_hover_text(&l.url);
                        if l.how == "nas" {
                            if ui.add(Button::new("Download to server").small()).clicked() {
                                let (version, url) = (r.version.clone(), l.url.clone());
                                self.run(ctx, move |c| Msg::Said(c.nexus_download(id, &version, &url).map(|k| queued(&k)).map_err(|e| e.to_string())));
                            }
                        } else if ui.add(Button::new("Open in browser").small()).on_hover_text("Download manually in your browser, then upload the file below").clicked() {
                            ctx.open_url(egui::OpenUrl::new_tab(&l.url));
                        }
                    });
                }
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                kit::say(ui, "Game files", 13.0, SEMIBOLD, t.text);
            });
            match o.place.clone() {
                _ if !storage && !o.game.folder.trim().is_empty() && o.place.as_ref().is_some_and(|p| p.exists) => {
                    note(ui, "Storage is off; this game still has a folder in the game library.", t)
                }
                _ if !storage => note(ui, "Storage is off: games install on this PC from a folder or archive you pick, and nothing is kept on the server.", t),
                None => note(ui, "Looking for the game's files\u{2026}", t),
                Some(p) if p.exists => {
                    let sized = if o.game.size_bytes > 0 { format!(" ({})", size(o.game.size_bytes)) } else { String::new() };
                    note(ui, &format!("In {}{sized}", p.path), t);
                }
                Some(p) if p.assigned => wrapped(ui, &format!("Does not exist in {}", p.path), 12.5, t.danger),
                Some(p) if best_archive(&o.game).is_none() => note(ui, &format!("No game files in {} yet.", p.library), t),
                Some(_) => {}
            }
            if let Some(p) = o.place.clone().filter(|p| p.assigned && storage) {
                let busy = local::busy_with(id);
                if ui
                    .add(Button::new(&format!("Re-upload to {}", p.path)).small().icon(&kit::icon::UPLOAD).enabled(!busy))
                    .on_hover_text("Upload the game's files again, over what is there")
                    .clicked()
                {
                    let mut u = UploadDialog::new(o.game.version.clone());
                    u.replace = true;
                    o.uploading = Some(u);
                }
            }
            let games_folder = !local::settings().games.is_empty();
            let mut remove = None;
            for a in o.game.archives.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let saves = a.kind == local::SAVES;
                    let what = match a.kind.as_str() {
                        local::SAVES => "Your saves",
                        "your-copy" => "Backup",
                        _ => "Release",
                    };
                    kit::chip(ui, what, if what == "Release" { Chip::Plain } else { Chip::Active }, false);
                    kit::say(ui, &a.name, 12.5, SEMIBOLD, t.text);
                    kit::say(ui, &format!("{} \u{b7} {}", if a.version.is_empty() { "Unknown version" } else { &a.version }, size(a.size_bytes)), 12.0, REGULAR, t.muted);
                    let busy = local::busy_with(id);
                    if saves {
                        note(ui, "put back when you install the game", t);
                    } else if ui.add(Button::new("Install").small().primary().enabled(games_folder && !busy)).on_hover_text(if games_folder { "Download and unpack into your local games folder" } else { "Set where games install on this PC first, in Nexus settings" }).clicked() {
                        local::install(ctx, &self.client, &o.game, &a);
                    }
                    let key = format!("archive:{}", a.name);
                    if o.confirm.as_deref() == Some(key.as_str()) {
                        if ui.add(Button::new("Confirm delete").small().danger()).clicked() {
                            remove = Some(a.name.clone());
                            o.confirm = None;
                        }
                        if ui.add(Button::new("Cancel").small()).clicked() {
                            o.confirm = None;
                        }
                    } else if ui.add(Button::new("Delete").small()).clicked() {
                        o.confirm = Some(key);
                    }
                });
            }
            if let Some(name) = remove {
                self.run(ctx, move |c| Msg::GameNow(c.delete_game_archive(id, &name).map_err(|e| e.to_string())));
            }
        });
    }

    // ------------------------------------------------------------ game page: this PC

    fn this_pc_card(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, o: &mut Open) {
        let id = o.game.id;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "Local Install", 14.0, BOLD, t.text);
            for j in local::jobs().iter().filter(|j| j.game == id && !matches!(j.state, local::State::Done)) {
                let line = match j.state {
                    local::State::Queued => format!("{}: Queued", j.what),
                    local::State::Running => format!("{}: {}{}", j.what, j.step, if j.speed > 0 { format!(" \u{b7} {}/s", size(j.speed)) } else { String::new() }),
                    _ => format!("{}: {}", j.what, j.message),
                };
                wrapped(ui, &line, 12.5, if j.state == local::State::Failed { t.danger } else { t.text_soft });
                if j.state == local::State::Running {
                    let share = (j.total > 0).then(|| j.done as f32 / j.total as f32);
                    kit::progress(ui, share, Some(420.0));
                }
            }
            if let Some(done) = local::jobs().iter().rev().find(|j| j.game == id && j.state == local::State::Done) {
                note(ui, &format!("{}: {}", done.what, done.message), t);
            }
            match local::installed_here(&o.game).cloned() {
                Some(install) => {
                    note(ui, &format!("Version {} \u{b7} {}", if install.version.is_empty() { "unknown" } else { &install.version }, install.folder), t);
                    if crate::nexus_update::has(ctx, std::path::Path::new(&install.folder)).cheats {
                        note(ui, "Cheats: press Alt+C in the game", t);
                    }
                    if let Some(said) = local::updating(id).or_else(|| local::update_said(id)) {
                        note(ui, &said, t);
                    }
                    if !install.saves.is_empty() {
                        note(ui, &format!("Save folders: {}", install.saves.join(", ")), t);
                    }
                    if let Some(copy) = crate::translate::translated_copy(std::path::Path::new(&install.folder)) {
                        note(ui, &format!("Translated copy (its own saves), which Play starts: {}", copy.display()), t);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let can = !local::busy_with(id) && local::playing(id).is_none() && crate::translate::busy_with() != Some(id);
                            if ui.add(Button::new("Play original").icon(&kit::icon::PLAY).enabled(can)).on_hover_text("Start the game as it came, not translated. It has its own saves.").clicked()
                                && let Err(e) = local::play_original(ctx, &self.client, &o.game)
                            {
                                o.error = Some(e);
                            }
                            let report = crate::translate::work_of(id).join("report.txt");
                            if report.is_file() && ui.add(Button::new("Translation report")).clicked() {
                                ctx.open_url(egui::OpenUrl::new_tab(format!("file:///{}", report.to_string_lossy().replace('\\', "/"))));
                            }
                        });
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let busy = local::busy_with(id);
                        // Play is the big button at the top of the page
                        if let Some(since) = local::playing(id) {
                            kit::chip(ui, &format!("Playing ({} min)", since.elapsed().as_secs() / 60), Chip::Active, false);
                            ctx.request_repaint_after(Duration::from_secs(10));
                        }
                        // the game's own updater, for when Play does not run it
                        if crate::nexus_update::has(ctx, std::path::Path::new(&install.folder)).updater
                            && ui.add(Button::new("Update game").icon(&kit::icon::REFRESH).enabled(!busy && local::playing(id).is_none())).on_hover_text("Run the updater that came with the game (GameUpdate.bat)").clicked()
                            && let Err(e) = local::update(ctx, &self.client, &o.game, false)
                        {
                            o.error = Some(e);
                        }
                        // asks first, in the same box as the button under Play
                        if ui.add(Button::new("Uninstall").enabled(!busy && local::playing(id).is_none())).clicked() {
                            self.ask_uninstall(ctx, o.game.clone());
                        }
                    });
                }
                None => {
                    if let Some(other) = &o.game.install {
                        note(ui, &format!("Installed on {} (v{}).", other.pc, other.version), t);
                    } else {
                        note(ui, "Not installed on this PC.", t);
                    }
                    if !o.game.folder.is_empty() {
                        let ok = !local::settings().games.is_empty() && !local::busy_with(id);
                        let from = o.place.as_ref().map_or(o.game.folder.clone(), |p| p.path.clone());
                        if ui.add(Button::new("Copy from the game library").enabled(ok)).on_hover_text(from).clicked() {
                            local::copy_from_nas(ctx, &self.client, &o.game);
                        }
                    }
                }
            }
        });
    }

    // ------------------------------------------------------------ downloads

    fn settings_page(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        if !self.sharing_asked {
            self.sharing_asked = true;
            self.run(&ctx, |c| Msg::Sharing(c.nexus_sharing().map_err(|e| e.to_string()), false));
        }
        if !self.deleted_asked {
            self.deleted_asked = true;
            self.run(&ctx, |c| Msg::DeletedList(c.deleted_games().map_err(|e| e.to_string())));
        }
        ui.add_space(10.0);
        kit::say(ui, "Settings", 18.0, BOLD, t.text);
        if let Some((said, bad)) = &self.said {
            wrapped(ui, said, 12.5, if *bad { t.danger } else { t.text_soft });
        }
        ui.add_space(8.0);
        let width = ui.available_width();
        kit::scroll::page(ui, "nexus-settings", |ui| {
            ui.spacing_mut().item_spacing.y = 14.0;
            self.stream_card.ui(ui, t, &mut self.stream_suggest);
            self.settings_cards(ui, &ctx, t, width);
            ui.add_space(40.0);
        });
    }

    fn downloads_page(&mut self, ui: &mut Ui, t: &Tokens) {
        let ctx = ui.ctx().clone();
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            kit::say(ui, "Downloads", 18.0, BOLD, t.text);
            if ui.add(Button::new("Check all for updates")).on_hover_text("Check source URLs for all games").clicked() {
                self.run(&ctx, |c| Msg::Said(c.nexus_check(Vec::new()).map(|k| queued(&k)).map_err(|e| e.to_string())));
            }
            if ui.add(Button::new("Clear finished")).clicked() {
                local::clear_finished();
                let done: Vec<u64> = self.tasks.iter().filter(|k| matches!(k.state, NexusTaskState::Done | NexusTaskState::Cancelled)).map(|k| k.id).collect();
                self.run(&ctx, move |c| {
                    for id in done {
                        let _ = c.remove_nexus_task(id);
                    }
                    Msg::Said(Ok("Cleared.".into()))
                });
            }
        });
        if let Some((said, bad)) = &self.said {
            wrapped(ui, said, 12.5, if *bad { t.danger } else { t.text_soft });
        }
        ui.add_space(8.0);
        let width = ui.available_width();
        kit::scroll::page(ui, "nexus-downloads", |ui| {
            ui.spacing_mut().item_spacing.y = 14.0;
            let jobs: Vec<local::Job> = local::jobs().into_iter().filter(|j| !hidden(j.game)).collect();
            // each named as stream mode lets it be, one about hidden games left out
            let tasks: Vec<NexusTask> = self.tasks.iter().filter_map(|k| task_said(k).map(|(title, message)| NexusTask { title, message, ..k.clone() })).collect();
            let running: Vec<&NexusTask> = tasks.iter().filter(|k| k.state == NexusTaskState::Running).collect();
            let local_running: Vec<&local::Job> = jobs.iter().filter(|j| j.state == local::State::Running).collect();
            let mut press: Option<(u64, &'static str)> = None;
            let mut cancel_local = None;
            kit::card(ui, 16.0, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                kit::say(ui, "Active", 14.0, BOLD, t.text);
                if running.is_empty() && local_running.is_empty() {
                    note(ui, "No active downloads or checks.", t);
                }
                for k in &running {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        kit::chip(ui, if k.kind == NexusTaskKind::Check { "Update check" } else { "Server download" }, Chip::Plain, false);
                        kit::say(ui, &k.title, 13.0, SEMIBOLD, t.text);
                        if ui.add(Button::new("Pause").small()).clicked() {
                            press = Some((k.id, "pause"));
                        }
                        if ui.add(Button::new("Cancel").small()).clicked() {
                            press = Some((k.id, "cancel"));
                        }
                    });
                    let line = match k.kind {
                        NexusTaskKind::Check => format!("{} / {} checked \u{b7} {}", k.done, k.total, k.message),
                        NexusTaskKind::Download => format!("{} / {} \u{b7} {}/s \u{b7} {}", size(k.done), if k.total > 0 { size(k.total) } else { "?".into() }, size(k.speed), k.message),
                    };
                    note(ui, &line, t);
                    kit::progress(ui, (k.total > 0).then(|| k.done as f32 / k.total as f32), Some((width - 40.0).min(640.0)));
                    if let Some(h) = self.speeds.get(&k.id) {
                        speed_graph(ui, t, h, (width - 40.0).min(640.0));
                    }
                }
                for j in &local_running {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        kit::chip(ui, "Local", Chip::Active, false);
                        kit::say(ui, &job_said(j), 13.0, SEMIBOLD, t.text);
                        if ui.add(Button::new("Cancel").small()).clicked() {
                            cancel_local = Some(j.id);
                        }
                    });
                    note(ui, &format!("{} \u{b7} {} / {} \u{b7} {}/s", j.step, size(j.done), if j.total > 0 { size(j.total) } else { "?".into() }, size(j.speed)), t);
                    kit::progress(ui, (j.total > 0).then(|| j.done as f32 / j.total as f32), Some((width - 40.0).min(640.0)));
                    speed_graph(ui, t, &j.history, (width - 40.0).min(640.0));
                }
            });
            let waiting: Vec<&NexusTask> = tasks.iter().filter(|k| matches!(k.state, NexusTaskState::Queued | NexusTaskState::Paused | NexusTaskState::Waiting)).collect();
            let local_waiting: Vec<&local::Job> = jobs.iter().filter(|j| j.state == local::State::Queued).collect();
            kit::card(ui, 16.0, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                kit::say(ui, "Queued", 14.0, BOLD, t.text);
                if waiting.is_empty() && local_waiting.is_empty() {
                    note(ui, "Queue is empty.", t);
                }
                for k in &waiting {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let state = match k.state {
                            NexusTaskState::Paused => "Paused",
                            NexusTaskState::Waiting => "Action needed",
                            _ => "Queued",
                        };
                        kit::chip(ui, state, if k.state == NexusTaskState::Waiting { Chip::Active } else { Chip::Plain }, false);
                        kit::say(ui, &k.title, 12.5, SEMIBOLD, t.text);
                        if k.state == NexusTaskState::Queued {
                            if ui.add(Button::new("Move to top").small()).clicked() {
                                press = Some((k.id, "first"));
                            }
                            if ui.add(Button::new("Pause").small()).clicked() {
                                press = Some((k.id, "pause"));
                            }
                        } else if k.state == NexusTaskState::Paused && ui.add(Button::new("Resume").small()).clicked() {
                            press = Some((k.id, "resume"));
                        }
                        if k.state == NexusTaskState::Waiting
                            && let Some(l) = &k.link
                            && ui.add(Button::new("Open in browser").small()).clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab(&l.url));
                        }
                        if ui.add(Button::new("Cancel").small()).clicked() {
                            press = Some((k.id, "cancel"));
                        }
                    });
                    if !k.message.is_empty() {
                        note(ui, &k.message, t);
                    }
                }
                for j in &local_waiting {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        kit::chip(ui, "Local", Chip::Plain, false);
                        kit::say(ui, &job_said(j), 12.5, SEMIBOLD, t.text);
                        if ui.add(Button::new("Cancel").small()).clicked() {
                            cancel_local = Some(j.id);
                        }
                    });
                }
            });
            let finished: Vec<&NexusTask> = tasks.iter().filter(|k| matches!(k.state, NexusTaskState::Done | NexusTaskState::Failed | NexusTaskState::Cancelled)).collect();
            let local_finished: Vec<&local::Job> = jobs.iter().filter(|j| matches!(j.state, local::State::Done | local::State::Failed | local::State::Cancelled)).collect();
            if !finished.is_empty() || !local_finished.is_empty() {
                kit::card(ui, 16.0, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    kit::say(ui, "Completed", 14.0, BOLD, t.text);
                    for k in finished.iter().rev().take(40) {
                        let bad = k.state == NexusTaskState::Failed;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            kit::say(ui, &k.title, 12.5, SEMIBOLD, if bad { t.danger } else { t.text });
                            if bad && ui.add(Button::new("Retry").small()).clicked() {
                                press = Some((k.id, "resume"));
                            }
                        });
                        if !k.message.is_empty() {
                            wrapped(ui, &k.message, 12.0, if bad { t.danger } else { t.muted });
                        }
                    }
                    for j in local_finished.iter().rev() {
                        let bad = j.state == local::State::Failed;
                        kit::say(ui, &job_said(j), 12.5, SEMIBOLD, if bad { t.danger } else { t.text });
                        if !veiled(j.game) {
                            wrapped(ui, &j.message, 12.0, if bad { t.danger } else { t.muted });
                        }
                    }
                });
            }
            if let Some((id, what)) = press {
                self.run(&ctx, move |c| Msg::Said(c.nexus_task(id, what).map(|_| format!("{what}: done")).map_err(|e| e.to_string())));
            }
            if let Some(id) = cancel_local {
                local::cancel(id);
            }
            ui.add_space(40.0);
        });
    }

    /// Opens the way to choose a folder: Explorer for this PC, and for the
    /// server's folders too when the server runs on this PC; otherwise the
    /// server's own folders, listed by it.
    fn browse(&mut self, ctx: &Context, which: Where, start: &str) {
        if which == Where::ThisPc || crate::config::is_this_computer(&self.client.server()) {
            let owner = crate::choose::owner();
            let (tx, ctx) = (self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Msg::FolderChosen(which, crate::choose::folder(owner, which.title())));
                ctx.request_repaint();
            });
        } else {
            self.browsing = Some((which, crate::library::Picker::new(4, start)));
        }
    }

    /// The server's folders, while one is being chosen for a path.
    fn server_browser(&mut self, ctx: &Context, t: &Tokens) {
        let Some((which, picker)) = &mut self.browsing else { return };
        let which = *which;
        let mut ask = None;
        let ((pick, cancel), dismissed) = kit::dialog(ctx, Id::unique("nexus-server-folders"), 560.0, which.title(), |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            let look = which == Where::Storage;
            note(ui, if look { "The game's folder on the computer the Hyrust server runs on." } else { "Folders on the computer the Hyrust server runs on." }, t);
            ask = picker.ui(ui, t, hyrust_api_types::FolderKind::Folder, false).0;
            let shown = picker.shown().map(str::to_string);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if look {
                    return (None, ui.add(Button::new("Close")).clicked());
                }
                let pick = ui.add(Button::new("Use this folder").primary().enabled(shown.is_some())).clicked();
                let cancel = ui.add(Button::new("Cancel")).clicked();
                (pick.then_some(shown).flatten(), cancel)
            })
            .inner
        });
        if let Some(path) = ask {
            self.run(ctx, move |c| {
                let got = c.folders(&path).map_err(|e| e.to_string());
                Msg::ServerFolders(path, got)
            });
        }
        if let Some(path) = pick {
            match which {
                Where::ThisPc => self.games_folder = path,
                Where::Library => self.settings_draft.library = path,
                Where::Archives => self.settings_draft.archives = path,
                Where::Images => self.settings_draft.images = path,
                Where::Storage => {}
            }
            self.browsing = None;
        } else if cancel || dismissed {
            self.browsing = None;
        }
    }

    fn settings_cards(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens, width: f32) {
        let w = (width - 40.0).min(560.0);
        let mut browse = None;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "This PC", 14.0, BOLD, t.text);
            let saved = local::settings().games;
            let mut save = false;
            let changed = self.games_folder.trim() != saved;
            if path_row(ui, "Where games install on this PC", &mut self.games_folder, "D:\\Games", w - 200.0, |ui| {
                save = ui.add(Button::new("Save").primary().enabled(changed)).clicked();
            }) {
                browse = Some((Where::ThisPc, self.games_folder.clone()));
            }
            if save {
                self.said = Some(match local::save_settings(&local::Settings { games: self.games_folder.clone(), ..local::settings() }) {
                    Ok(()) => ("Saved where games install on this PC.".into(), false),
                    Err(e) => (e, true),
                });
            }
            note(ui, "Each game installs to its own subfolder. In-progress downloads use .nexus-work.", t);
            let mut s = local::settings();
            if kit::checkbox(ui, &mut s.update_before_play, "Update a game before it starts, when it has an updater of its own").changed()
                && let Err(e) = local::save_settings(&s)
            {
                self.said = Some((e, true));
            }
            note(ui, "Some translated games come with a GameUpdate.bat. With this on, Play runs it first, then starts the game. It downloads from the address the translators put in the game, so leave it off if you do not trust them.", t);
            let mut s = local::settings();
            if kit::checkbox(ui, &mut s.cheats, "Cheat panel in RPG Maker MV and MZ games (Alt+C in the game)").changed()
                && let Err(e) = local::save_settings(&s)
            {
                self.said = Some((e, true));
            }
            note(ui, "No clip, health, items, stats, variables and more. Play adds one script to the game's files, or starts a packed game with it; with this off, the next Play takes it out again.", t);
        });
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "Translating RPG Maker games", 14.0, BOLD, t.text);
            let saved = local::settings();
            let changed = self.translate_model.trim() != saved.translate_model || self.translate_language.trim() != saved.translate_language;
            kit::labelled_field(ui, "Ollama model", Field::new(&mut self.translate_model).hint(crate::translate::MODEL).width(w - 32.0));
            kit::labelled_field(ui, "Into", Field::new(&mut self.translate_language).hint("English").width(w - 32.0));
            if ui.add(Button::new("Save").primary().enabled(changed)).clicked() {
                let s = local::Settings { translate_model: self.translate_model.clone(), translate_language: self.translate_language.clone(), ..local::settings() };
                self.said = Some(match local::save_settings(&s) {
                    Ok(()) => ("Saved the translation settings.".into(), false),
                    Err(e) => (e, true),
                });
            }
            note(ui, "Translate, on an RPG Maker MV or MZ game installed on this PC, reads its text, works out who is who scene by scene, and translates it with this model through Ollama on this PC (started when needed). The translation goes into a copy beside the game; nothing is sent anywhere.", t);
        });
        let Some(kept) = self.settings.clone() else {
            kit::card(ui, 16.0, |ui| note(ui, "Loading server settings\u{2026}", t));
            return;
        };
        let d = &mut self.settings_draft;
        let mut save = false;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "Server", 14.0, BOLD, t.text);
            let mut keep = !d.storage_off;
            kit::checkbox(ui, &mut keep, "Keep game files in storage on the server");
            d.storage_off = !keep;
            if d.storage_off {
                note(ui, "Off: for when there is no server or NAS to keep games on. Games are installed straight onto this PC from a folder or archive you pick, and uninstalling deletes them here, keeping only your save files. Press Save to apply.", t);
            } else {
                note(ui, "Games are kept in the game library on the server, and installed on a PC from there. Uninstalling keeps only your save files. Turn this off if there is no server or NAS to keep them on.", t);
            }
            ui.separator();
            note(ui, "Folders on the computer the Hyrust server runs on. Press Browse to choose one, or type its full path. Left empty, the default shown under it is used.", t);
            let storage_off = d.storage_off;
            let rows: [(Where, &str, &mut String, &str, String); 3] = [
                (Where::Library, "Game library", &mut d.library, &kept.library_in_use, format!("The games' files, one folder each. In use: {}", kept.library_in_use)),
                (Where::Archives, "Archives", &mut d.archives, &kept.archives_in_use, format!("Downloaded releases and your save files. In use: {}", kept.archives_in_use)),
                (Where::Images, "Cover images", &mut d.images, &kept.images_in_use, format!("Covers, banners and screenshots; changed, the pictures kept move there. In use: {}", kept.images_in_use)),
            ];
            for (which, label, value, in_use, said) in rows {
                // with storage off, only the pictures' folder is still used
                if storage_off && which != Where::Images {
                    continue;
                }
                if path_row(ui, label, value, in_use, w - 110.0, |_| {}) {
                    let start = if value.trim().is_empty() { in_use.to_string() } else { value.trim().to_string() };
                    browse = Some((which, start));
                }
                note(ui, &said, t);
            }
            ui.separator();
            kit::labelled_field(ui, "Check for updates every (hours, empty: only when asked)", Field::new(&mut d.hours).hint("Off").width(120.0));
            kit::labelled_field(
                ui,
                if kept.itch_key_saved { "itch.io API key (saved; enter a new key to replace)" } else { "itch.io API key" },
                Field::new(&mut d.itch).password().width(w),
            );
            if kept.itch_key_saved {
                kit::checkbox(ui, &mut d.forget_itch, "Clear saved itch.io API key");
            }
            kit::labelled_field(ui, "Ollama URL (reserved)", Field::new(&mut d.ollama).hint("http://localhost:11434").width(w));
            kit::labelled_field(ui, "Ollama model (reserved)", Field::new(&mut d.model).width(240.0));
            save = ui.add(Button::new("Save").primary()).clicked();
        });
        if let Some((which, start)) = browse {
            self.browse(ctx, which, &start);
        }
        let d = &mut self.settings_draft;
        if save {
            let hours = d.hours.trim().parse::<u32>().unwrap_or(0);
            let body = NexusSettings {
                check_every_hours: hours,
                itch_api_key: d.itch.trim().to_string(),
                itch_key_saved: kept.itch_key_saved,
                forget_itch_key: d.forget_itch,
                archives: d.archives.trim().to_string(),
                library: d.library.trim().to_string(),
                images: d.images.trim().to_string(),
                ollama: d.ollama.trim().to_string(),
                ollama_model: d.model.trim().to_string(),
                storage_off: d.storage_off,
                ..Default::default()
            };
            self.run(ctx, move |c| Msg::Settings(c.set_nexus_settings(&body).map_err(|e| e.to_string())));
            self.said = Some(("Saving\u{2026}".into(), false));
        }
        self.sharing_card(ui, ctx, t);
        self.deleted_card(ui, ctx, t);
    }

    /// The games you deleted: each can be added again from its page, marked
    /// as bad (Nexus then refuses to add it again unasked) or forgotten.
    fn deleted_card(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens) {
        let mut again: Option<String> = None;
        let mut forget: Option<u64> = None;
        let mut mark: Option<(u64, bool)> = None;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "Deleted games", 14.0, BOLD, t.text);
            note(ui, "Games you deleted. Any of them can be added again, unless you marked it as bad: Nexus refuses to add a bad game from its page, a friend's library or an import. \u{201c}Add again\u{201d} makes a new page for the game from its address (its files do not come back); \u{201c}Forget\u{201d} drops it from this list, bad or not.", t);
            let Some(list) = &self.deleted else {
                note(ui, "Loading\u{2026}", t);
                return;
            };
            if list.is_empty() {
                note(ui, "No deleted games.", t);
            }
            // a deleted game is in no stream list: with stream mode on, none is named
            let veiled = Scope::Nexus.mode().on();
            for d in list {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    kit::say(ui, if veiled { "Deleted game" } else { d.title.as_str() }, 13.0, SEMIBOLD, t.text);
                    let mut facts = Vec::new();
                    if !veiled && !d.developers.is_empty() {
                        facts.push(d.developers.join(", "));
                    }
                    for s in d.sources.iter().take(3) {
                        facts.push(if s.id.is_empty() || veiled { s.site.clone() } else { format!("{} \u{b7} {}", s.site, s.id) });
                    }
                    facts.push(format!("deleted {}", day(d.deleted_ms)));
                    if d.bad {
                        kit::say(ui, "bad", 12.0, BOLD, t.danger);
                    }
                    note(ui, &facts.join("  \u{b7}  "), t);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(Button::new("Forget").small()).on_hover_text("Drop it from this list. Nothing comes back; it can then be added as any other game.").clicked() {
                            forget = Some(d.id);
                        }
                        let (label, hint) = if d.bad { ("Not bad", "Let it be added again like any other game") } else { ("Mark as bad", "Refuse to add it again: from its page, a friend's library or an import") };
                        if ui.add(Button::new(label).small()).on_hover_text(hint).clicked() {
                            mark = Some((d.id, !d.bad));
                        }
                        if let Some(s) = d.sources.first()
                            && ui.add(Button::new("Add again").small()).on_hover_text("Add the game again from its page. Its files do not come back.").clicked()
                        {
                            again = Some(s.url.clone());
                        }
                    });
                });
            }
        });
        if let Some(id) = forget {
            self.run(ctx, move |c| Msg::DeletedList(c.forget_deleted_game(id).and_then(|_| c.deleted_games()).map_err(|e| e.to_string())));
        }
        if let Some((id, bad)) = mark {
            self.run(ctx, move |c| Msg::DeletedList(c.mark_deleted_game(id, bad).and_then(|_| c.deleted_games()).map_err(|e| e.to_string())));
        }
        if let Some(url) = again {
            self.run(ctx, move |c| Msg::AddedFrom(c.add_game_from_url(&url, true).map(Box::new).map_err(|e| e.to_string())));
        }
    }

    fn sharing_card(&mut self, ui: &mut Ui, ctx: &Context, t: &Tokens) {
        let Some(kept) = self.sharing.clone() else {
            kit::card(ui, 16.0, |ui| note(ui, "Loading sharing settings\u{2026}", t));
            return;
        };
        while self.pickers.len() < 5 {
            let client = self.client.clone();
            self.pickers.push(crate::shared_games::PeoplePicker::new(move |like| client.nexus_people(like).map_err(|e| e.to_string())));
        }
        let mut save = false;
        let d = &mut self.sharing_draft;
        let pickers = &mut self.pickers;
        kit::card(ui, 16.0, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            kit::say(ui, "Booru Sharing", 14.0, BOLD, t.text);
            note(ui, "Choose who can view your game library and personal metadata on the booru. Archives, installs, playtime, notes, and saves are never shared.", t);
            let parts: [(&str, &str, &mut hyrust_api_types::Audience); 5] = [
                ("library", "Game library", &mut d.library),
                ("bad", "Disliked warning", &mut d.bad),
                ("rating", "Ratings", &mut d.rating),
                ("favourite", "Favorites", &mut d.favourite),
                ("progress", "Play status", &mut d.progress),
            ];
            for (i, (id, label, a)) in parts.into_iter().enumerate() {
                if i > 0 {
                    ui.separator();
                }
                kit::say(ui, label, 13.0, BOLD, t.text);
                crate::shared_games::audience_ui(ui, t, id, a, &mut pickers[i]);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                save = ui.add(Button::new("Save").primary().enabled(*d != kept)).clicked();
                if *d != kept && ui.add(Button::new("Cancel")).clicked() {
                    *d = kept.clone();
                }
            });
        });
        if save {
            let body = self.sharing_draft.clone();
            self.run(ctx, move |c| Msg::Sharing(c.set_nexus_sharing(&body).map_err(|e| e.to_string()), true));
        }
    }
}

#[cfg(test)]
mod place_tests {
    use super::*;

    #[test]
    fn games_are_listed_by_where_their_files_are() {
        let pc = "DESK";
        let here = places_of(&GameCard { installed_on: "desk".into(), ..Default::default() }, pc);
        let both = places_of(&GameCard { installed_on: "DESK".into(), archives: 1, ..Default::default() }, pc);
        let nas = places_of(&GameCard { has_folder: true, ..Default::default() }, pc);
        // installed on another PC only: no files here or on the NAS
        let other = places_of(&GameCard { installed: true, installed_on: "LAPTOP".into(), ..Default::default() }, pc);
        assert_eq!([here, both, nas, other], [[true, false, false], [true, true, false], [false, true, false], [false, false, true]]);
        let listed = |chosen| [here, both, nas, other].map(|p| in_places(chosen, p));
        assert_eq!(listed([false; 3]), [true; 4], "none chosen lists all");
        assert_eq!(listed([true, false, false]), [true, true, false, false]);
        assert_eq!(listed([false, true, false]), [false, true, true, false]);
        assert_eq!(listed([true, false, true]), [true, true, false, true]);
        assert_eq!(listed([true; 3]), [true; 4]);
    }
}
