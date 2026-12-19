//! Nexus on this PC: installing games from their archives on the NAS (or
//! by copying their folder from the game library there), playing them
//! (timed, the time sent to the server), and uninstalling them: the save
//! files alone are sent to the server (see `nexus_saves`), read back and
//! compared, and then the game is deleted here. Installing it again puts
//! the saves back. The game's own files are never backed up.
//!
//! The work runs one job at a time on a thread of its own, so it carries on
//! while other pages show; the Downloads page shows it beside the server's
//! queue. Nothing from an archive is ever run while installing: Play is a
//! press of its own.
//!
//! Where games go on this PC is kept in `nexus.toml` in the app's data
//! folder (a text field on the Downloads page; never a native dialog).

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::Context;
use hyrust_api_types::{Game, GameArchive, GameInstall, GameInstallBody};
use hyrust_client::Client;
use hyrust_core::games;
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::nexus_saves::{self as saves, untokenise};

/// At most this much unpacked from one archive.
const MOST_BYTES: u64 = games::LARGEST_GAME;
/// At most this many files from one archive.
const MOST_FILES: u64 = 1_000_000;
/// Speed samples kept per job, one each half second: a minute.
const HISTORY: usize = 120;
/// Downloads in progress and games being deleted wait here, under the games folder.
const WORK_DIR: &str = ".nexus-work";
/// The kind of archive that holds a game's saves and nothing else.
pub const SAVES: &str = "saves";
/// The saves list inside a "your copy" zip (whole games, kept by
/// uninstalls before 2026-12-16; they can still be installed).
const SAVES_LIST: &str = "nexus-saves.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    /// Where games are installed on this PC.
    #[serde(default)]
    pub games: String,
    /// The Ollama model that translates RPG Maker games (empty: the
    /// default, [`crate::translate::MODEL`]).
    #[serde(default)]
    pub translate_model: String,
    /// The language they are translated into (empty: English).
    #[serde(default)]
    pub translate_language: String,
    /// Run a game's own updater ([`crate::nexus_update`]) when Play is
    /// pressed, before the game starts. Off until the person ticks it.
    #[serde(default)]
    pub update_before_play: bool,
    /// Put the cheat panel ([`crate::nexus_cheats`]) in RPG Maker MV and MZ
    /// games when Play is pressed. Off until the person ticks it.
    #[serde(default)]
    pub cheats: bool,
}

fn settings_path() -> PathBuf {
    crate::config::data_dir().join("nexus.toml")
}

pub fn settings() -> Settings {
    fs::read_to_string(settings_path()).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_settings(s: &Settings) -> Result<(), String> {
    let games = s.games.trim();
    if !games.is_empty() && !Path::new(games).is_absolute() {
        return Err("the games folder is a full path, e.g. D:\\Games".into());
    }
    let text = toml::to_string(&Settings { games: games.to_string(), translate_model: s.translate_model.trim().to_string(), translate_language: s.translate_language.trim().to_string(), update_before_play: s.update_before_play, cheats: s.cheats }).map_err(|e| e.to_string())?;
    let path = settings_path();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    fs::write(path, text).map_err(|e| e.to_string())?;
    crate::nexus_update::look_again();
    Ok(())
}

/// This PC's name, as installs record it.
pub fn this_pc() -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "this pc".into())
}

/// The game is installed on this PC.
pub fn installed_here(g: &Game) -> Option<&GameInstall> {
    g.install.as_ref().filter(|i| i.pc.eq_ignore_ascii_case(&this_pc()))
}

// ------------------------------------------------------------ jobs

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone)]
pub struct Job {
    pub id: u64,
    pub game: u64,
    pub title: String,
    /// What it does, said short: "install", "copy from the game library", "uninstall".
    pub what: &'static str,
    pub state: State,
    /// The step it is on: "downloading", "unpacking", "packing", ...
    pub step: String,
    pub done: u64,
    pub total: u64,
    pub speed: u64,
    pub message: String,
    pub history: Vec<f32>,
    /// When it was added or its state last changed (ms since 1970).
    pub updated_ms: u64,
    cancel: Arc<AtomicBool>,
}


enum Work {
    Install { game: Game, archive: GameArchive },
    Copy { game: Game },
    Uninstall { game: Game },
    UploadToNas { game: Game, source: PathBuf, version: String, replace: bool },
    InstallFrom { game: Game, source: PathBuf, version: String },
}

#[derive(Default)]
struct Inner {
    jobs: Vec<Job>,
    queue: VecDeque<(u64, Client, Work)>,
    worker: bool,
    next: u64,
    ctx: Option<Context>,
    /// Games being played: when they started.
    playing: HashMap<u64, Instant>,
    /// Games whose own updater is running, and what it says.
    updating: HashMap<u64, String>,
    /// What came of a game's last update.
    update_said: HashMap<u64, String>,
    /// Games that did not start, for the page to say: id, title, why.
    not_started: Vec<(u64, String, String)>,
}

fn inner() -> &'static Mutex<Inner> {
    static INNER: OnceLock<Mutex<Inner>> = OnceLock::new();
    INNER.get_or_init(Mutex::default)
}

fn lock() -> std::sync::MutexGuard<'static, Inner> {
    inner().lock().unwrap_or_else(|p| p.into_inner())
}

pub fn jobs() -> Vec<Job> {
    lock().jobs.clone()
}

pub fn busy_with(game: u64) -> bool {
    let i = lock();
    i.updating.contains_key(&game) || i.jobs.iter().any(|j| j.game == game && matches!(j.state, State::Queued | State::Running))
}

/// The game's own updater is running: what it last said.
pub fn updating(game: u64) -> Option<String> {
    lock().updating.get(&game).cloned()
}

/// What came of the game's last update since Hyrust was opened.
pub fn update_said(game: u64) -> Option<String> {
    lock().update_said.get(&game).cloned()
}

/// Games that did not start since this was last asked: id, title, why.
pub fn take_not_started() -> Vec<(u64, String, String)> {
    std::mem::take(&mut lock().not_started)
}

/// Any game started from Nexus is running.
pub fn any_playing() -> bool {
    !lock().playing.is_empty()
}

pub fn playing(game: u64) -> Option<Instant> {
    lock().playing.get(&game).copied()
}

pub fn cancel(id: u64) {
    let mut i = lock();
    if let Some(j) = i.jobs.iter_mut().find(|j| j.id == id) {
        j.cancel.store(true, Ordering::SeqCst);
        if j.state == State::Queued {
            j.state = State::Cancelled;
            j.message = "cancelled".into();
            j.updated_ms = now_ms();
        }
    }
    i.queue.retain(|(qid, ..)| *qid != id);
}

/// Finished jobs off the list.
pub fn clear_finished() {
    lock().jobs.retain(|j| matches!(j.state, State::Queued | State::Running));
}

fn add(ctx: &Context, client: &Client, game: &Game, what: &'static str, work: Work) {
    let mut i = lock();
    i.next += 1;
    let id = i.next;
    i.jobs.push(Job {
        id,
        game: game.id,
        title: game.title.clone(),
        what,
        state: State::Queued,
        step: "waiting".into(),
        done: 0,
        total: 0,
        speed: 0,
        message: String::new(),
        history: Vec::new(),
        updated_ms: now_ms(),
        cancel: Arc::new(AtomicBool::new(false)),
    });
    i.queue.push_back((id, client.clone(), work));
    i.ctx = Some(ctx.clone());
    if !i.worker {
        i.worker = true;
        std::thread::spawn(worker);
    }
}

pub fn install(ctx: &Context, client: &Client, game: &Game, archive: &GameArchive) {
    add(ctx, client, game, "install", Work::Install { game: game.clone(), archive: archive.clone() });
}

pub fn copy_from_nas(ctx: &Context, client: &Client, game: &Game) {
    add(ctx, client, game, "copy from the game library", Work::Copy { game: game.clone() });
}

pub fn uninstall(ctx: &Context, client: &Client, game: &Game) {
    add(ctx, client, game, "uninstall", Work::Uninstall { game: game.clone() });
}

/// Install from a folder or archive on this PC, with no copy kept in
/// storage (storage is off): a folder is copied into the games folder
/// (or used where it is when it is in it already), an archive unpacked.
pub fn install_from(ctx: &Context, client: &Client, game: &Game, source: PathBuf, version: String) {
    add(ctx, client, game, "install", Work::InstallFrom { game: game.clone(), source, version });
}

/// Upload a local folder, or auto-unpack a `.zip` / `.7z` / `.rar` archive,
/// directly into the game's NAS library folder in the background.
pub fn upload_to_nas(ctx: &Context, client: &Client, game: &Game, source: PathBuf, version: String, replace: bool) {
    add(ctx, client, game, "upload", Work::UploadToNas { game: game.clone(), source, version, replace });
}

/// Summary of a user-selected folder or archive before uploading to the NAS.
#[derive(Clone, Debug)]
pub enum UploadSourceInfo {
    Folder { files: usize, bytes: u64 },
    Archive { label: &'static str, bytes: u64 },
}

/// Inspect a local path to confirm it is a folder or a supported archive
/// (ZIP, 7-Zip, RAR) with a game in it. `patch`: the game has files already,
/// so what is added may be a part of one.
pub fn inspect_upload_source(path: &Path, patch: bool) -> Result<UploadSourceInfo, String> {
    if path.is_dir() {
        let files = game_files(path, patch)?;
        let bytes = files.iter().map(|f| f.2).sum();
        return Ok(UploadSourceInfo::Folder { files: files.len(), bytes });
    }
    if path.is_file() {
        let bytes = fs::metadata(path).map(|m| m.len()).map_err(|e| e.to_string())?;
        let label = match kind_of(path)? {
            Kind::Zip => "ZIP archive",
            Kind::SevenZ => "7-Zip archive",
            Kind::Rar => "RAR archive",
        };
        check_archive(path, patch)?;
        return Ok(UploadSourceInfo::Archive { label, bytes });
    }
    Err(format!("Path does not exist: {}", path.display()))
}

fn worker() {
    loop {
        let next = {
            let mut i = lock();
            match i.queue.pop_front() {
                Some(n) => n,
                None => {
                    i.worker = false;
                    return;
                }
            }
        };
        let (id, client, work) = next;
        let cancel = {
            let mut i = lock();
            let Some(j) = i.jobs.iter_mut().find(|j| j.id == id) else { continue };
            j.state = State::Running;
            j.updated_ms = now_ms();
            j.cancel.clone()
        };
        let mut p = Progress { id, cancel, since: Instant::now(), at_last: 0, done: 0 };
        let outcome = match work {
            Work::Install { game, archive } => run_install(&client, &game, &archive, &mut p),
            Work::Copy { game } => run_copy(&client, &game, &mut p),
            Work::Uninstall { game } => run_uninstall(&client, &game, &mut p),
            Work::UploadToNas { game, source, version, replace } => run_upload_to_nas(&client, &game, &source, &version, replace, &mut p),
            Work::InstallFrom { game, source, version } => run_install_from(&client, &game, &source, &version, &mut p),
        };
        let mut i = lock();
        if let Some(j) = i.jobs.iter_mut().find(|j| j.id == id) {
            j.speed = 0;
            j.updated_ms = now_ms();
            match outcome {
                Ok(said) => (j.state, j.message, j.step) = (State::Done, said, "done".into()),
                Err(e) if p.cancel.load(Ordering::SeqCst) => (j.state, j.message, j.step) = (State::Cancelled, format!("cancelled: {e}"), "cancelled".into()),
                Err(e) => (j.state, j.message, j.step) = (State::Failed, e, "failed".into()),
            }
        }
        if let Some(ctx) = &i.ctx {
            ctx.request_repaint();
        }
    }
}

/// A job's progress, written to the shared list about twice a second.
struct Progress {
    id: u64,
    cancel: Arc<AtomicBool>,
    since: Instant,
    at_last: u64,
    done: u64,
}

impl Progress {
    fn step(&mut self, step: &str, done: u64, total: u64) {
        self.done = done;
        self.at_last = done;
        self.since = Instant::now();
        let mut i = lock();
        if let Some(j) = i.jobs.iter_mut().find(|j| j.id == self.id) {
            (j.step, j.done, j.total, j.speed) = (step.to_string(), done, total, 0);
        }
        if let Some(ctx) = &i.ctx {
            ctx.request_repaint();
        }
    }

    fn add(&mut self, n: u64) -> Result<(), String> {
        self.done += n;
        if self.cancel.load(Ordering::SeqCst) {
            return Err("stopped".into());
        }
        let gap = self.since.elapsed();
        if gap >= Duration::from_millis(500) {
            let speed = (self.done.saturating_sub(self.at_last)) as f64 / gap.as_secs_f64();
            (self.since, self.at_last) = (Instant::now(), self.done);
            let mut i = lock();
            if let Some(j) = i.jobs.iter_mut().find(|j| j.id == self.id) {
                j.done = self.done;
                j.speed = speed as u64;
                j.history.push(speed as f32);
                if j.history.len() > HISTORY {
                    j.history.remove(0);
                }
            }
            if let Some(ctx) = &i.ctx {
                ctx.request_repaint();
            }
        }
        Ok(())
    }
}

/// Copy `from` to `to`, counting.
fn pump(from: &mut dyn Read, to: &mut dyn Write, p: &mut Progress) -> Result<u64, String> {
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0u64;
    loop {
        let got = from.read(&mut buf).map_err(|e| format!("reading: {e}"))?;
        if got == 0 {
            return Ok(n);
        }
        to.write_all(&buf[..got]).map_err(|e| format!("writing: {e}"))?;
        n += got as u64;
        p.add(got as u64)?;
    }
}

fn sha256_file(path: &Path, p: &mut Progress) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        p.add(n as u64)?;
    }
    Ok(hex(&h.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn games_root() -> Result<PathBuf, String> {
    let s = settings();
    if s.games.trim().is_empty() {
        return Err("set where games go on this PC first (Nexus > downloads > games folder)".into());
    }
    let root = PathBuf::from(s.games.trim());
    fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    Ok(root)
}

/// A folder name from a title.
pub fn folder_name(title: &str) -> String {
    let name: String = title.chars().map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '(' | ')' | '[' | ']' | '\'') { c } else { '_' }).collect();
    let name = name.trim().trim_matches('.').chars().take(100).collect::<String>();
    if name.is_empty() { "game".into() } else { name }
}

/// A folder under `root` not yet there: `name`, `name 2`, ...
fn free_folder(root: &Path, name: &str) -> PathBuf {
    let empty = |p: &Path| fs::read_dir(p).map(|mut d| d.next().is_none()).unwrap_or(true);
    let first = root.join(name);
    if !first.exists() || empty(&first) {
        return first;
    }
    (2..).map(|n| root.join(format!("{name} {n}"))).find(|p| !p.exists()).unwrap_or(first)
}

/// A path from an archive, made safe to join under the folder: no root,
/// no drive, no `..`. None when it would leave.
pub fn safe_rel(name: &str) -> Option<PathBuf> {
    let name = name.replace('\\', "/");
    if name.starts_with('/') || name.contains(':') || name.contains('\0') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            p => out.push(p),
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

// ------------------------------------------------------------ unpacking

#[derive(Debug, PartialEq)]
enum Kind {
    Zip,
    SevenZ,
    Rar,
}

fn kind_of(path: &Path) -> Result<Kind, String> {
    let mut head = [0u8; 8];
    let n = File::open(path).and_then(|mut f| f.read(&mut head)).map_err(|e| e.to_string())?;
    let head = &head[..n];
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        Ok(Kind::Zip)
    } else if head.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        Ok(Kind::SevenZ)
    } else if head.starts_with(b"Rar!\x1A\x07") {
        Ok(Kind::Rar)
    } else {
        Err("not a zip, 7z or RAR archive (an installer .exe is run by hand: open its folder)".into())
    }
}

/// Folders no one means as a game's: a drive, Windows', all the programs,
/// a person's own.
fn too_broad(path: &Path) -> bool {
    let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if real.parent().is_none() {
        return true;
    }
    let same = |v: &str| std::env::var_os(v).and_then(|d| fs::canonicalize(d).ok()).is_some_and(|d| d == real);
    let windows = std::env::var_os("SystemRoot").and_then(|d| fs::canonicalize(d).ok()).is_some_and(|d| real.starts_with(d));
    windows || ["ProgramFiles", "ProgramFiles(x86)", "ProgramData", "USERPROFILE", "APPDATA", "LOCALAPPDATA"].iter().any(|v| same(v))
}

/// The files of a folder picked as a game's, or why it is none. The look
/// stops at what no game reaches, so a wrong folder is told quickly.
fn game_files(dir: &Path, patch: bool) -> Result<Vec<FileUnder>, String> {
    if too_broad(dir) {
        return Err(format!("{} is not one game's folder: choose the folder the game is in", dir.display()));
    }
    let files = files_within(dir, MOST_FILES, MOST_BYTES).ok_or_else(|| format!("{} holds more than any game here (over {} GB or a million files)", dir.display(), MOST_BYTES >> 30))?;
    if files.is_empty() {
        return Err("That folder is empty.".into());
    }
    if !patch && games::recognise(files.iter().map(|f| f.1.as_str())).is_none() {
        return Err(format!("{}: {}", dir.display(), games::NOT_A_GAME));
    }
    Ok(files)
}

/// What an archive holds, without unpacking it: its files' paths and sizes.
fn listing(archive: &Path) -> Result<Vec<(String, u64)>, String> {
    let mut out = Vec::new();
    match kind_of(archive)? {
        Kind::Zip => {
            let mut z = zip::ZipArchive::new(BufReader::new(File::open(archive).map_err(|e| e.to_string())?)).map_err(|e| format!("the zip could not be read: {e}"))?;
            for i in 0..z.len() {
                let f = z.by_index_raw(i).map_err(|e| format!("the zip could not be read: {e}"))?;
                if !f.is_dir() {
                    out.push((f.name().map_err(|e| format!("the zip could not be read: {e}"))?.into_owned(), f.size()));
                }
            }
        }
        Kind::SevenZ => {
            let a = sevenz_rust2::Archive::open(archive).map_err(|e| format!("the 7z could not be read: {e}"))?;
            out.extend(a.files.iter().filter(|e| !e.is_directory()).map(|e| (e.name().to_string(), e.size())));
        }
        Kind::Rar => {
            for e in unrar::Archive::new(archive).open_for_listing().map_err(|e| format!("the RAR could not be read: {e}"))? {
                let e = e.map_err(|e| format!("the RAR could not be read: {e}"))?;
                if !e.is_directory() {
                    out.push((e.filename.to_string_lossy().into_owned(), e.unpacked_size));
                }
            }
        }
    }
    Ok(out)
}

/// Whether an archive picked as a game holds one, told from its list of
/// files before anything is unpacked.
fn check_archive(archive: &Path, patch: bool) -> Result<(), String> {
    let files = listing(archive)?;
    let mut limits = Limits { bytes: 0, files: 0 };
    files.iter().try_for_each(|(_, size)| limits.take(*size))?;
    if !patch && games::recognise(files.iter().map(|f| f.0.as_str())).is_none() {
        return Err(games::NOT_A_GAME.into());
    }
    Ok(())
}

struct Limits {
    bytes: u64,
    files: u64,
}

impl Limits {
    fn take(&mut self, size: u64) -> Result<(), String> {
        self.files += 1;
        self.bytes = self.bytes.saturating_add(size);
        if self.files > MOST_FILES || self.bytes > MOST_BYTES {
            return Err("the archive unpacks to more than Nexus allows (a million files or 50 GB)".into());
        }
        Ok(())
    }
}

fn write_entry(dest: &Path, rel: &Path, from: &mut dyn Read, p: &mut Progress) -> Result<(), String> {
    let path = dest.join(rel);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut out = BufWriter::new(File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?);
    pump(from, &mut out, p)?;
    out.flush().map_err(|e| e.to_string())
}

/// Unpack an archive into `dest`, which it makes.
fn unpack(archive: &Path, dest: &Path, p: &mut Progress) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let mut limits = Limits { bytes: 0, files: 0 };
    match kind_of(archive)? {
        Kind::Zip => {
            let mut z = zip::ZipArchive::new(BufReader::new(File::open(archive).map_err(|e| e.to_string())?)).map_err(|e| format!("the zip could not be read: {e}"))?;
            let total: u64 = (0..z.len()).filter_map(|i| z.by_index_raw(i).ok().map(|f| f.size())).sum();
            p.step("unpacking", 0, total);
            for i in 0..z.len() {
                let mut f = z.by_index(i).map_err(|e| format!("the zip could not be read: {e}"))?;
                if f.is_symlink() {
                    continue;
                }
                let Some(rel) = f.enclosed_name().and_then(|n| safe_rel(&n.to_string_lossy())) else { continue };
                if f.is_dir() {
                    fs::create_dir_all(dest.join(&rel)).map_err(|e| e.to_string())?;
                    continue;
                }
                limits.take(f.size())?;
                // no more than it says: a zip made to fill the disk lies
                let says = f.size();
                write_entry(dest, &rel, &mut (&mut f).take(says.saturating_add(1)), p)?;
                if fs::metadata(dest.join(&rel)).is_ok_and(|m| m.len() > says) {
                    return Err("the zip holds more than it says, so it was not unpacked".into());
                }
            }
        }
        Kind::SevenZ => {
            let file = File::open(archive).map_err(|e| e.to_string())?;
            let total = file.metadata().map(|m| m.len()).unwrap_or(0);
            p.step("unpacking", 0, total);
            let mut failed: Option<String> = None;
            let got = sevenz_rust2::decompress_with_extract_fn(BufReader::new(file), dest, |entry, reader, _| {
                let Some(rel) = safe_rel(entry.name()) else { return Ok(true) };
                if entry.is_directory() {
                    fs::create_dir_all(dest.join(&rel))?;
                    return Ok(true);
                }
                if let Err(e) = limits.take(entry.size()).and_then(|()| write_entry(dest, &rel, reader, p)) {
                    failed = Some(e.clone());
                    return Err(sevenz_rust2::Error::from(io::Error::other(e)));
                }
                Ok(true)
            });
            if let Some(e) = failed {
                return Err(e);
            }
            got.map_err(|e| format!("the 7z could not be read: {e}"))?;
        }
        Kind::Rar => {
            let total = fs::metadata(archive).map(|m| m.len()).unwrap_or(0);
            p.step("unpacking", 0, total);
            let mut open = unrar::Archive::new(archive).open_for_processing().map_err(|e| format!("the RAR could not be read: {e}"))?;
            while let Some(header) = open.read_header().map_err(|e| format!("the RAR could not be read: {e}"))? {
                let entry = header.entry();
                let rel = safe_rel(&entry.filename.to_string_lossy());
                let size = entry.unpacked_size;
                let is_dir = entry.is_directory();
                open = match rel {
                    None => header.skip(),
                    Some(rel) if is_dir => {
                        fs::create_dir_all(dest.join(&rel)).map_err(|e| e.to_string())?;
                        header.skip()
                    }
                    Some(rel) => {
                        limits.take(size)?;
                        let path = dest.join(&rel);
                        if let Some(dir) = path.parent() {
                            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                        }
                        let next = header.extract_to(&path);
                        // the RAR's own size, as it goes: UnRAR writes the file itself
                        p.add(size.min(total.max(1)))?;
                        next
                    }
                }
                .map_err(|e| format!("the RAR could not be read: {e}"))?;
            }
        }
    }
    Ok(())
}

/// An archive that holds one folder and nothing else: that folder.
fn single_top(dest: &Path) -> PathBuf {
    let entries: Vec<_> = fs::read_dir(dest).map(|d| d.flatten().collect()).unwrap_or_default();
    match entries.as_slice() {
        [one] if one.file_type().is_ok_and(|t| t.is_dir()) => one.path(),
        _ => dest.to_path_buf(),
    }
}

// ------------------------------------------------------------ saves

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Save folders outside the game's folder that belong to it: Ren'Py's
/// under `%APPDATA%\RenPy\<save_directory>` (from the game's options), and
/// Unity's under `LocalLow\<company>\<product>` (from `<x>_Data\app.info`).
pub fn find_saves(folder: &Path) -> Vec<String> {
    let folder = &home(folder);
    let mut out = Vec::new();
    // Ren'Py
    let game = folder.join("game");
    if game.is_dir() {
        for entry in fs::read_dir(&game).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "rpy")
                && let Ok(text) = fs::read_to_string(&path)
            {
                for line in text.lines() {
                    let l = line.trim();
                    if let Some(rest) = l.strip_prefix("define config.save_directory").or_else(|| l.strip_prefix("config.save_directory")) {
                        let name = rest.trim_start_matches([' ', '=']).trim().trim_matches(['"', '\'']);
                        if !name.is_empty() && name != "None"
                            && let (Some(rel), Some(appdata)) = (safe_rel(name), env_dir("APPDATA"))
                        {
                            let dir = appdata.join("RenPy").join(rel);
                            if dir.is_dir() {
                                out.push(dir.to_string_lossy().into_owned());
                            }
                        }
                    }
                }
            }
        }
    }
    // Unity
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with("_Data")
            && let Ok(info) = fs::read_to_string(entry.path().join("app.info"))
        {
            let mut lines = info.lines().map(str::trim);
            if let (Some(company), Some(product)) = (lines.next(), lines.next())
                && let (Some(c), Some(p), Some(profile)) = (safe_rel(company), safe_rel(product), env_dir("USERPROFILE"))
            {
                let dir = profile.join("AppData").join("LocalLow").join(c).join(p);
                if dir.is_dir() {
                    out.push(dir.to_string_lossy().into_owned());
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[derive(Serialize, Deserialize)]
struct SavedPlace {
    /// Its folder inside the zip: `saves/<n>`.
    n: usize,
    /// Where it was, `%APPDATA%\...` style.
    path: String,
}

/// Put a copy's saves back where they were, where nothing is there now.
fn restore_saves(unpacked: &Path) -> Vec<String> {
    let mut back = Vec::new();
    let Ok(text) = fs::read_to_string(unpacked.join(SAVES_LIST)) else { return back };
    let Ok(places) = serde_json::from_str::<Vec<SavedPlace>>(&text) else { return back };
    for place in places {
        let from = unpacked.join("saves").join(place.n.to_string());
        let Some(to) = untokenise(&place.path) else { continue };
        if !from.is_dir() || to.exists() {
            continue;
        }
        if let Some(parent) = to.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if fs::rename(&from, &to).is_ok() || copy_tree(&from, &to).is_ok() {
            back.push(to.to_string_lossy().into_owned());
        }
    }
    back
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)?.flatten() {
        let kind = e.file_type()?;
        if kind.is_dir() {
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        } else if kind.is_file() {
            fs::copy(e.path(), to.join(e.file_name()))?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------ the jobs

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Whether a folder may be deleted here: inside the games folder, not it,
/// and not a drive or a home.
fn deletable(folder: &Path, root: &Path) -> bool {
    let normal = |p: &Path| p.components().filter(|c| !matches!(c, Component::CurDir)).collect::<PathBuf>();
    let (f, r) = (normal(folder), normal(root));
    f != r && f.starts_with(&r) && f.components().count() >= 3 && !f.components().any(|c| matches!(c, Component::ParentDir)) && f.is_dir()
}

fn run_install(client: &Client, game: &Game, archive: &GameArchive, p: &mut Progress) -> Result<String, String> {
    let root = games_root()?;
    let work = root.join(WORK_DIR);
    fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let part = work.join(format!("{}-{}", game.id, crate::nexus_local::folder_name(&archive.name)));
    // carry on from what came before
    let start = fs::metadata(&part).map(|m| m.len()).unwrap_or(0).min(archive.size_bytes);
    p.step("downloading", start, archive.size_bytes);
    if start < archive.size_bytes || archive.size_bytes == 0 {
        let mut from = client.game_archive_from(game.id, &archive.name, start).map_err(|e| e.to_string())?;
        // from nothing: a fresh file; else carried on at its end (a file opened
        // to append cannot be cut short on Windows)
        let out = if start == 0 { File::create(&part) } else { fs::OpenOptions::new().append(true).open(&part) }.map_err(|e| format!("{}: {e}", part.display()))?;
        let mut out = BufWriter::new(out);
        pump(&mut from, &mut out, p)?;
        out.flush().map_err(|e| e.to_string())?;
    }
    if !archive.sha256.is_empty() {
        let size = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        p.step("checking", 0, size);
        let got = sha256_file(&part, p)?;
        if got != archive.sha256 {
            let _ = fs::remove_file(&part);
            return Err("the download did not match the server's copy (it was deleted here: press install again)".into());
        }
    }
    let previous = installed_here(game).map(|i| (PathBuf::from(&i.folder), i.at_ms)).filter(|(f, _)| f.is_dir());
    // fetched before anything is unpacked: without them there is no install
    let mut fetched = if previous.is_none() { fetch_saves(client, game, &work)? } else { None };
    let name = folder_name(&game.title);
    let dest = if previous.is_some() { free_folder(&root, &format!("{name} {}", folder_name(&archive.version))) } else { free_folder(&root, &name) };
    if let Err(e) = unpack(&part, &dest, p) {
        // half an install is no install
        if deletable(&dest, &root) {
            let _ = fs::remove_dir_all(&dest);
        }
        return Err(e);
    }
    let mut folder = single_top(&dest);
    if archive.kind == "your-copy" {
        // whichever saves are later win
        if fetched.as_ref().is_some_and(|f| f.1 > archive.added_ms) {
            let inner = folder.join("game");
            if let Err(e) = put_saves_back(game, fetched.take(), if inner.is_dir() { &inner } else { &folder }) {
                if deletable(&dest, &root) {
                    let _ = fs::remove_dir_all(&dest);
                }
                return Err(e);
            }
        } else if let Some((zip, _)) = fetched.take() {
            let _ = fs::remove_file(zip);
        }
        restore_saves(&folder);
        let _ = fs::remove_file(folder.join(SAVES_LIST));
        let saves = folder.join("saves");
        if saves.is_dir() && deletable(&saves, &root) {
            let _ = fs::remove_dir_all(&saves);
        }
        if folder.join("game").is_dir() {
            folder = folder.join("game");
        }
    }
    // an update: the saves kept in the old folder come along, then it goes
    let (at_ms, said) = match put_saves_back(game, fetched, &folder) {
        Ok(got) => got,
        Err(e) => {
            if deletable(&dest, &root) {
                let _ = fs::remove_dir_all(&dest);
            }
            return Err(e);
        }
    };
    if let Some((old, since)) = previous {
        let zip = work.join(format!("{}-carried.zip", game.id));
        let carried = saves::find(&old, since, Vec::new(), None).and_then(|f| {
            saves::pack(&f, &zip)?;
            saves::restore(&zip, &folder, &crate::translate::waiting_saves(game.id))
        });
        let _ = fs::remove_file(&zip);
        if let Err(e) = carried {
            // the old version stays, and stays the one installed
            if deletable(&dest, &root) {
                let _ = fs::remove_dir_all(&dest);
            }
            return Err(format!("the saves of the version you have could not be carried over, so it was left as it is: {e}"));
        }
        if deletable(&old, &root) && old != folder {
            let _ = fs::remove_dir_all(&old);
        }
    }
    let saves = find_saves(&folder);
    let install = GameInstall { version: archive.version.clone(), folder: folder.to_string_lossy().into_owned(), pc: this_pc(), saves, at_ms };
    client.set_game_install(game.id, &GameInstallBody { install: Some(install), set_your_version: !archive.version.is_empty() }).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&part);
    Ok(format!("installed in {}{said}", folder.display()))
}

fn run_copy(client: &Client, game: &Game, p: &mut Progress) -> Result<String, String> {
    let root = games_root()?;
    let files = client.game_folder(game.id).map_err(|e| e.to_string())?;
    let total: u64 = files.iter().map(|f| f.size).sum();
    let here = installed_here(game).map(|i| PathBuf::from(&i.folder)).filter(|f| f.is_dir() && deletable(f, &root));
    let work = root.join(WORK_DIR);
    fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let fetched = if here.is_none() { fetch_saves(client, game, &work)? } else { None };
    let dest = match here {
        Some(f) => f,
        None => free_folder(&root, &folder_name(&game.title)),
    };
    p.step("copying from the game library", 0, total);
    for f in &files {
        let Some(rel) = safe_rel(&f.path) else { continue };
        let path = dest.join(&rel);
        if fs::metadata(&path).is_ok_and(|m| m.len() == f.size) {
            p.add(f.size)?;
            continue;
        }
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let part = PathBuf::from(format!("{}.nexus-part", path.to_string_lossy()));
        let start = fs::metadata(&part).map(|m| m.len()).unwrap_or(0).min(f.size);
        p.add(start)?;
        let mut from = client.game_folder_file_from(game.id, &f.path, start).map_err(|e| e.to_string())?;
        let mut out = BufWriter::new(fs::OpenOptions::new().create(true).append(true).open(&part).map_err(|e| e.to_string())?);
        pump(&mut from, &mut out, p)?;
        out.flush().map_err(|e| e.to_string())?;
        drop(out);
        fs::rename(&part, &path).map_err(|e| e.to_string())?;
    }
    let (at_ms, said) = put_saves_back(game, fetched, &dest).inspect_err(|_| {
        if deletable(&dest, &root) {
            let _ = fs::remove_dir_all(&dest);
        }
    })?;
    let version = if game.your_version.is_empty() { game.version.clone() } else { game.your_version.clone() };
    let install = GameInstall { version, folder: dest.to_string_lossy().into_owned(), pc: this_pc(), saves: find_saves(&dest), at_ms };
    client.set_game_install(game.id, &GameInstallBody { install: Some(install), set_your_version: false }).map_err(|e| e.to_string())?;
    Ok(format!("copied {} files to {}{said}", files.len(), dest.display()))
}

/// A file under a folder: where it is, its path inside the folder, its size.
type FileUnder = (PathBuf, String, u64);

/// Every file under `dir`, with its path inside it.
fn files_under(dir: &Path) -> Vec<FileUnder> {
    files_within(dir, u64::MAX, u64::MAX).unwrap_or_default()
}

/// The same, or nothing once there are more than `files` or `bytes`.
fn files_within(dir: &Path, files: u64, bytes: u64) -> Option<Vec<FileUnder>> {
    let mut out = Vec::new();
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(kind) = e.file_type() else { continue };
            let path = e.path();
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                let rel = path.strip_prefix(dir).unwrap_or(&path).components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                total = total.saturating_add(size);
                out.push((path, rel, size));
                if out.len() as u64 > files || total > bytes {
                    return None;
                }
            }
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    Some(out)
}

/// A "your copy" zip, as uninstalls made them before 2026-12-16: for the
/// test that they still install.
#[cfg(test)]
fn pack(folder: &Path, saves: &[String], to: &Path, p: &mut Progress) -> Result<(), String> {
    let game_files = files_under(folder);
    let save_files: Vec<(usize, Vec<FileUnder>)> = saves.iter().enumerate().map(|(n, s)| (n, files_under(Path::new(s)))).collect();
    let total: u64 = game_files.iter().map(|f| f.2).sum::<u64>() + save_files.iter().flat_map(|(_, f)| f.iter().map(|x| x.2)).sum::<u64>();
    p.step("packing your copy", 0, total);
    let mut z = zip::ZipWriter::new(BufWriter::new(File::create(to).map_err(|e| e.to_string())?));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
    let put = |z: &mut zip::ZipWriter<BufWriter<File>>, path: &Path, name: String, p: &mut Progress| -> Result<(), String> {
        z.start_file(name, opts).map_err(|e| e.to_string())?;
        let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        pump(&mut f, z, p).map(|_| ())
    };
    for (path, rel, _) in &game_files {
        put(&mut z, path, format!("game/{rel}"), p)?;
    }
    let mut places = Vec::new();
    for (n, files) in &save_files {
        places.push(SavedPlace { n: *n, path: saves[*n].clone() });
        for (path, rel, _) in files {
            put(&mut z, path, format!("saves/{n}/{rel}"), p)?;
        }
    }
    z.start_file(SAVES_LIST, opts).map_err(|e| e.to_string())?;
    z.write_all(serde_json::to_string_pretty(&places).unwrap_or_default().as_bytes()).map_err(|e| e.to_string())?;
    let mut w = z.finish().map_err(|e| e.to_string())?;
    w.flush().map_err(|e| e.to_string())
}

/// A reader that counts what it gives.
struct Counted<R> {
    inner: R,
    p: Arc<Mutex<Progress>>,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.p.lock().unwrap_or_else(|e| e.into_inner()).add(n as u64).map_err(io::Error::other)?;
        Ok(n)
    }
}

/// Delete the folders a game was in that it leaves empty inside the games folder.
fn delete_empty_above(dir: &Path, root: &Path) {
    let mut up = Some(dir.to_path_buf());
    while let Some(dir) = up.filter(|d| deletable(d, root)) {
        if fs::remove_dir(&dir).is_err() {
            break;
        }
        up = dir.parent().map(Path::to_path_buf);
    }
}

fn run_install_from(client: &Client, game: &Game, source: &Path, version: &str, p: &mut Progress) -> Result<String, String> {
    // told before anything is copied, unpacked or fetched
    if source.is_dir() {
        game_files(source, false)?;
    } else {
        check_archive(source, false)?;
    }
    let root = games_root()?;
    let work = root.join(WORK_DIR);
    fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let here = installed_here(game).is_some_and(|i| Path::new(&i.folder).is_dir());
    let mut fetched = if here { None } else { fetch_saves(client, game, &work)? };
    let folder = if source.is_dir() && deletable(source, &root) {
        // saves it has already are the ones being played
        if saves::find(source, 0, Vec::new(), None)?.files() > 0
            && let Some((zip, _)) = fetched.take()
        {
            let _ = fs::remove_file(zip);
        }
        // already in the games folder: used where it is
        source.to_path_buf()
    } else {
        let dest = free_folder(&root, &folder_name(&game.title));
        let done = if source.is_dir() {
            let files = files_under(source);
            if files.is_empty() {
                return Err("that folder is empty".into());
            }
            p.step("copying", 0, files.iter().map(|f| f.2).sum());
            fs::create_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            files.iter().try_for_each(|(path, rel, _)| {
                let rel = safe_rel(rel).ok_or_else(|| format!("a file name that cannot be copied: {rel}"))?;
                let mut from = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
                write_entry(&dest, &rel, &mut from, p)
            })
        } else {
            unpack(source, &dest, p)
        };
        if let Err(e) = done {
            // half an install is no install
            if deletable(&dest, &root) {
                let _ = fs::remove_dir_all(&dest);
            }
            return Err(e);
        }
        single_top(&dest)
    };
    let (at_ms, said) = put_saves_back(game, fetched, &folder).inspect_err(|_| {
        // what was copied here goes; a folder used where it is stays
        if !source.starts_with(&folder) && deletable(&folder, &root) {
            let _ = fs::remove_dir_all(&folder);
        }
    })?;
    let saves = find_saves(&folder);
    let install = GameInstall { version: version.to_string(), folder: folder.to_string_lossy().into_owned(), pc: this_pc(), saves, at_ms };
    client.set_game_install(game.id, &GameInstallBody { install: Some(install), set_your_version: !version.is_empty() }).map_err(|e| e.to_string())?;
    Ok(format!("installed in {}{said}", folder.display()))
}

/// What there is to keep of a game installed here: its saves, and nothing else.
pub fn look_for_saves(game: &Game) -> Result<saves::Found, String> {
    let install = installed_here(game).ok_or("it is not installed on this PC")?;
    let folder = PathBuf::from(&install.folder);
    let mut known = install.saves.clone();
    for s in find_saves(&folder) {
        if !known.contains(&s) {
            known.push(s);
        }
    }
    // the translated copy's saves, or where they wait for it to be made again
    let copy = crate::translate::translated_copy(&folder).unwrap_or_else(|| crate::translate::waiting_saves(game.id));
    saves::find(&folder, install.at_ms, saves::outside(&folder, &known), Some(&copy))
}

/// Uninstall: the saves alone are sent to the server and read back, then
/// the game, its translated copy and its save folders go from this PC.
fn run_uninstall(client: &Client, game: &Game, p: &mut Progress) -> Result<String, String> {
    let root = games_root()?;
    let install = installed_here(game).ok_or("it is not installed on this PC")?.clone();
    if crate::translate::busy_with() == Some(game.id) {
        return Err("it is being translated: stop that first".into());
    }
    let folder = PathBuf::from(&install.folder);
    if !folder.is_dir() {
        // gone already: only the record is left to clear
        client.set_game_install(game.id, &GameInstallBody { install: None, set_your_version: false }).map_err(|e| e.to_string())?;
        return Ok("its folder was already gone; marked uninstalled".into());
    }
    p.step("looking for saves", 0, 0);
    let found = look_for_saves(game)?;
    let work = root.join(WORK_DIR);
    fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    // none found: what the server has from before stays
    if found.files() > 0 {
        let zip_path = work.join(format!("{}-saves.zip", game.id));
        let version = if install.version.is_empty() { game.your_version.clone() } else { install.version.clone() };
        let sent = saves::pack(&found, &zip_path).and_then(|()| send_saves(client, game, &version, &zip_path, p));
        let _ = fs::remove_file(&zip_path);
        sent?;
    }
    // only now: out of the way in one move each, which fails whole while
    // the game is open, so a game is never left half deleted
    p.step("deleting the game here", 0, 0);
    let copy = crate::translate::translated_copy(&folder);
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut left = Vec::new();
    for (n, dir) in std::iter::once(folder.clone()).chain(copy).enumerate() {
        if !deletable(&dir, &root) {
            left.push(dir.display().to_string());
            continue;
        }
        let aside = work.join(format!("gone-{}-{n}-{}", game.id, now_ms()));
        if let Err(e) = fs::rename(&dir, &aside) {
            for (from, to) in moved.iter().rev() {
                let _ = fs::rename(to, from);
            }
            return Err(format!("{} is in use, so nothing was deleted: close the game and try again ({e})", dir.display()));
        }
        moved.push((dir, aside));
    }
    client.set_game_install(game.id, &GameInstallBody { install: None, set_your_version: false }).map_err(|e| e.to_string())?;
    for (_, aside) in &moved {
        if fs::remove_dir_all(aside).is_err() {
            left.push(aside.display().to_string());
        }
    }
    if let Some(up) = folder.parent() {
        delete_empty_above(up, &root);
    }
    for o in found.outside.iter().filter(|o| o.ours) {
        if fs::remove_dir_all(&o.path).is_err() {
            left.push(o.path.display().to_string());
        }
    }
    let waiting = crate::translate::waiting_saves(game.id);
    if waiting.is_dir() {
        let _ = fs::remove_dir_all(&waiting);
    }
    let kept = match found.files() {
        0 => "removed from this PC; no saves were found".to_string(),
        n => format!("removed from this PC; {n} save file{} kept on the server", if n == 1 { "" } else { "s" }),
    };
    Ok(if left.is_empty() { kept } else { format!("{kept}; left in place: {}", left.join(", ")) })
}

/// Delete a game everywhere: its install on this PC (its translated copy
/// and the saves kept beside it too), then, on the server, its files, its
/// saves and its page (`Client::delete_game`; `bad` marks it as a bad game,
/// not to be added again). Nothing is kept. The folders
/// here are moved aside first and put back when the server refuses, so a
/// game is deleted whole or not at all. The answer: what could not be
/// deleted here, in words (empty: all gone).
pub fn delete_everywhere(client: &Client, game: &Game, bad: bool) -> Result<String, String> {
    if busy_with(game.id) || playing(game.id).is_some() {
        return Err("it is being played or worked on: let that end first".into());
    }
    if crate::translate::busy_with() == Some(game.id) {
        return Err("it is being translated: stop that first".into());
    }
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut after: Vec<PathBuf> = Vec::new();
    let mut left = Vec::new();
    let mut top = None;
    if let Some(install) = installed_here(game) {
        let folder = PathBuf::from(&install.folder);
        if folder.is_dir() {
            let root = games_root()?;
            let work = root.join(WORK_DIR);
            fs::create_dir_all(&work).map_err(|e| e.to_string())?;
            if let Ok(found) = look_for_saves(game) {
                after.extend(found.outside.iter().filter(|o| o.ours).map(|o| o.path.clone()));
            }
            let copy = crate::translate::translated_copy(&folder);
            for (n, dir) in std::iter::once(folder.clone()).chain(copy).enumerate() {
                if !deletable(&dir, &root) {
                    left.push(dir.display().to_string());
                    continue;
                }
                let aside = work.join(format!("gone-{}-{n}-{}", game.id, now_ms()));
                if let Err(e) = fs::rename(&dir, &aside) {
                    for (from, to) in moved.iter().rev() {
                        let _ = fs::rename(to, from);
                    }
                    return Err(format!("{} is in use, so nothing was deleted: close the game and try again ({e})", dir.display()));
                }
                moved.push((dir, aside));
            }
            top = folder.parent().map(|up| (up.to_path_buf(), root));
        }
    }
    if let Err(e) = client.delete_game(game.id, bad) {
        for (from, to) in moved.iter().rev() {
            let _ = fs::rename(to, from);
        }
        return Err(e.to_string());
    }
    for (_, aside) in &moved {
        if fs::remove_dir_all(aside).is_err() {
            left.push(aside.display().to_string());
        }
    }
    if let Some((up, root)) = top {
        delete_empty_above(&up, &root);
    }
    for dir in after {
        if fs::remove_dir_all(&dir).is_err() {
            left.push(dir.display().to_string());
        }
    }
    let waiting = crate::translate::waiting_saves(game.id);
    if waiting.is_dir() {
        let _ = fs::remove_dir_all(&waiting);
    }
    Ok(left.join(", "))
}

/// Send a game's saves to the server, where they replace the last ones, and
/// read them back: an error unless they are there byte for byte.
fn send_saves(client: &Client, game: &Game, version: &str, zip_path: &Path, p: &mut Progress) -> Result<(), String> {
    let size = fs::metadata(zip_path).map_err(|e| e.to_string())?.len();
    let here = sha256_file(zip_path, p)?;
    p.step("saving your saves", 0, size);
    let name = format!("{} - saves.zip", folder_name(&game.title));
    let shared = Arc::new(Mutex::new(Progress { id: p.id, cancel: p.cancel.clone(), since: Instant::now(), at_last: 0, done: 0 }));
    let body = Counted { inner: BufReader::new(File::open(zip_path).map_err(|e| e.to_string())?), p: shared };
    let after = client.put_game_archive(game.id, &name, version, SAVES, "uninstall", body, size).map_err(|e| format!("the saves could not be sent, so nothing was deleted: {e}"))?;
    let kept = after.archives.iter().find(|a| a.kind == SAVES).ok_or("the server did not keep the saves: nothing was deleted")?;
    let mut back = client.game_archive_from(game.id, &kept.name, 0).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    back.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if hex(&sha2::Sha256::digest(&bytes)) != here {
        return Err("the saves read back from the server were not the same: nothing was deleted".into());
    }
    Ok(())
}

/// A game's saves on the server, fetched and checked: the zip, and when
/// they were kept. `None` when it has none.
fn fetch_saves(client: &Client, game: &Game, work: &Path) -> Result<Option<(PathBuf, u64)>, String> {
    // as it is now: the page's may be from before the uninstall
    let now = client.game(game.id).map_err(|e| e.to_string())?;
    let Some(kept) = now.archives.iter().find(|a| a.kind == SAVES) else { return Ok(None) };
    let zip = work.join(format!("{}-saves-back.zip", game.id));
    let mut from = client.game_archive_from(game.id, &kept.name, 0).map_err(|e| format!("your saves could not be fetched: {e}"))?;
    let mut bytes = Vec::new();
    from.read_to_end(&mut bytes).map_err(|e| format!("your saves could not be fetched: {e}"))?;
    if hex(&sha2::Sha256::digest(&bytes)) != kept.sha256 {
        return Err("your saves did not arrive whole: try again".into());
    }
    fs::write(&zip, bytes).map_err(|e| format!("{}: {e}", zip.display()))?;
    Ok(Some((zip, kept.added_ms)))
}

/// Put fetched saves into a game just installed. Gives when that began (the
/// install's time: whatever is written after it is the player's) and what
/// to say.
fn put_saves_back(game: &Game, fetched: Option<(PathBuf, u64)>, folder: &Path) -> Result<(u64, String), String> {
    // the unpacked files are older than this
    std::thread::sleep(Duration::from_millis(20));
    let at = now_ms();
    let Some((zip, _)) = fetched else { return Ok((at, String::new())) };
    let got = saves::restore(&zip, folder, &crate::translate::waiting_saves(game.id));
    let _ = fs::remove_file(&zip);
    let n = got.map_err(|e| format!("your saves could not be put back (they are still on the server): {e}"))?;
    Ok((at, format!("; {n} save file{} put back", if n == 1 { "" } else { "s" })))
}

/// Framed binary stream (`HYRF01\0\0`) of a local folder's files for `PUT /nexus/games/{id}/folder`.
struct FolderBundleReader {
    files: Vec<FileUnder>,
    index: usize,
    phase: BundlePhase,
}

enum BundlePhase {
    Header { buf: Vec<u8>, pos: usize },
    File { file: File, remaining: u64 },
    Trailer { buf: [u8; 4], pos: usize },
    Done,
}

impl FolderBundleReader {
    fn new(files: Vec<FileUnder>) -> (Self, u64) {
        let mut total = 8u64 + 4u64;
        for (_, rel, size) in &files {
            total += 4 + rel.len() as u64 + 8 + *size;
        }
        let reader = Self {
            files,
            index: 0,
            phase: BundlePhase::Header { buf: b"HYRF01\0\0".to_vec(), pos: 0 },
        };
        (reader, total)
    }

    fn advance_next(&mut self) {
        if self.index < self.files.len() {
            let (_, rel, size) = &self.files[self.index];
            let mut hdr = Vec::with_capacity(4 + rel.len() + 8);
            hdr.extend_from_slice(&(rel.len() as u32).to_le_bytes());
            hdr.extend_from_slice(rel.as_bytes());
            hdr.extend_from_slice(&size.to_le_bytes());
            self.phase = BundlePhase::Header { buf: hdr, pos: 0 };
        } else {
            self.phase = BundlePhase::Trailer { buf: [0u8; 4], pos: 0 };
        }
    }
}

impl Read for FolderBundleReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            match &mut self.phase {
                BundlePhase::Header { buf, pos } => {
                    if *pos < buf.len() {
                        let take = (buf.len() - *pos).min(out.len());
                        out[..take].copy_from_slice(&buf[*pos..*pos + take]);
                        *pos += take;
                        return Ok(take);
                    }
                    // Header finished: either magic header (index == 0, buf.len() == 8 and starts with HYRF01)
                    // or per-file header for files[index].
                    if buf.len() == 8 && buf.as_slice() == b"HYRF01\0\0" && self.index == 0 {
                        self.advance_next();
                    } else {
                        let (path, _, size) = &self.files[self.index];
                        let file = File::open(path)?;
                        self.phase = BundlePhase::File { file, remaining: *size };
                    }
                }
                BundlePhase::File { file, remaining } => {
                    if *remaining == 0 {
                        self.index += 1;
                        self.advance_next();
                        continue;
                    }
                    let want = (out.len() as u64).min(*remaining) as usize;
                    let n = file.read(&mut out[..want])?;
                    if n == 0 {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "A source file shrank while uploading."));
                    }
                    *remaining -= n as u64;
                    return Ok(n);
                }
                BundlePhase::Trailer { buf, pos } => {
                    if *pos < buf.len() {
                        let take = (buf.len() - *pos).min(out.len());
                        out[..take].copy_from_slice(&buf[*pos..*pos + take]);
                        *pos += take;
                        return Ok(take);
                    }
                    self.phase = BundlePhase::Done;
                }
                BundlePhase::Done => return Ok(0),
            }
        }
    }
}

struct TempDirGuard(Option<PathBuf>);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

fn run_upload_to_nas(client: &Client, game: &Game, source: &Path, version: &str, replace: bool, p: &mut Progress) -> Result<String, String> {
    if !source.exists() {
        return Err(format!("Source not found: {}", source.display()));
    }
    inspect_upload_source(source, !replace && !game.folder.is_empty())?;
    let mut _guard = TempDirGuard(None);
    let upload_root = if source.is_dir() {
        source.to_path_buf()
    } else if source.is_file() {
        // Validate zip / 7z / rar and unpack into a temporary staging folder first.
        let _ = kind_of(source)?;
        let stage_parent = match settings().games.trim() {
            "" => std::env::temp_dir(),
            g if Path::new(g).is_dir() => PathBuf::from(g).join(WORK_DIR),
            _ => std::env::temp_dir(),
        };
        let stage = stage_parent.join(format!("hyrust-upload-{}-{}", game.id, now_ms()));
        _guard = TempDirGuard(Some(stage.clone()));
        unpack(source, &stage, p)?;
        single_top(&stage)
    } else {
        return Err("Select a folder or a .zip, .7z, or .rar archive.".into());
    };
    p.step("scanning files", 0, 0);
    let files = files_under(&upload_root);
    if files.is_empty() {
        return Err("No files found to upload.".into());
    }
    let file_count = files.len();
    let payload_bytes: u64 = files.iter().map(|f| f.2).sum();
    let (bundle, stream_len) = FolderBundleReader::new(files);
    p.step("uploading", 0, stream_len);
    let shared = Arc::new(Mutex::new(Progress { id: p.id, cancel: p.cancel.clone(), since: Instant::now(), at_last: 0, done: 0 }));
    let counted = Counted { inner: bundle, p: shared };
    let after = client.put_game_folder(game.id, version, replace, counted, stream_len).map_err(|e| e.to_string())?;
    let shown_size = if payload_bytes >= 1 << 30 {
        format!("{:.1} GB", payload_bytes as f64 / (1u64 << 30) as f64)
    } else {
        format!("{:.1} MB", payload_bytes as f64 / (1u64 << 20) as f64)
    };
    Ok(format!("Uploaded {file_count} files ({shown_size}) to {}", after.folder))
}

// ------------------------------------------------------------ playing

/// How many folders down a game's program is looked for: archives often
/// hold the game in a folder of its own beside a readme.
const PROGRAM_DEPTH: usize = 3;

/// Programs that come with a game and never start it.
fn is_helper(stem: &str) -> bool {
    const STARTS: [&str; 18] = [
        "unitycrashhandler", "unins", "python", "dxsetup", "dxwebsetup", "vc_redist", "vcredist", "notification_helper", "crashpad", "crashreport", "zsync", "renpy", "setup", "install", "config", "patch", "ffmpeg", "7z",
    ];
    let stem = stem.to_lowercase();
    STARTS.iter().any(|h| stem.starts_with(h))
}

/// Folders that belong to an engine, where no game's own program is.
fn is_engine_dir(name: &str) -> bool {
    let name = name.to_lowercase();
    name.ends_with("_data") || name.starts_with('.') || matches!(name.as_str(), "www" | "lib" | "renpy" | "engine" | "locales" | "swiftshader" | "redist" | "_commonredist" | "redistributables" | "node_modules" | "save" | "saves" | "__macosx")
}

/// `folder` and the folders below it a game may be in, nearest first.
fn places_below(folder: &Path) -> Vec<PathBuf> {
    let mut out = vec![folder.to_path_buf()];
    let mut from = 0;
    for _ in 0..PROGRAM_DEPTH {
        let until = out.len();
        for n in from..until {
            let mut below: Vec<PathBuf> = fs::read_dir(&out[n])
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && !is_engine_dir(&e.file_name().to_string_lossy()))
                .map(|e| e.path())
                .collect();
            below.sort();
            out.extend(below);
        }
        from = until;
    }
    out
}

/// The files with one of `kinds` as their extension right inside `dir`.
fn files_of(dir: &Path, kind: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case(kind))).collect();
    out.sort();
    out
}

/// The program in `dir` that is the game: the one its engine's files name
/// (Ren'Py's `<name>.py`, Unity's `<name>_Data`), else `Game.exe`, else the
/// biggest that is not a helper.
fn program_in(dir: &Path) -> Option<PathBuf> {
    let stem = |p: &PathBuf| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let exes: Vec<PathBuf> = files_of(dir, "exe").into_iter().filter(|p| !is_helper(&stem(p))).collect();
    exes.iter()
        .find(|p| dir.join(format!("{}.py", stem(p))).is_file() || dir.join(format!("{}_Data", stem(p))).is_dir())
        .or_else(|| exes.iter().find(|p| stem(p).eq_ignore_ascii_case("game")))
        .or_else(|| exes.iter().max_by_key(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(0)))
        .cloned()
}

/// The file that starts the game installed in `folder`: the game's own
/// `launch`, else the nearest program, else (a web game) the nearest page.
pub fn launcher(game: &Game, folder: &Path) -> Option<PathBuf> {
    let places = places_below(folder);
    if let Some(rel) = Some(game.launch.trim()).filter(|l| !l.is_empty()).and_then(safe_rel)
        && let Some(path) = places.iter().map(|p| p.join(&rel)).find(|p| p.is_file())
    {
        return Some(path);
    }
    places.iter().find_map(|p| program_in(p)).or_else(|| {
        places.iter().find_map(|p| {
            let index = p.join("index.html");
            let mut pages = files_of(p, "html");
            if index.is_file() { Some(index) } else if pages.len() == 1 { pages.pop() } else { None }
        })
    })
}

/// The folder the game itself is in: `folder`, or the one below it that
/// holds its program when the archive had other files beside the game.
pub fn home(folder: &Path) -> PathBuf {
    places_below(folder).into_iter().find(|p| program_in(p).is_some()).unwrap_or_else(|| folder.to_path_buf())
}

/// Start the game as it is best played: its translated copy when it has
/// one, else the game itself ([`play_original`]).
pub fn play(ctx: &Context, client: &Client, game: &Game) -> Result<(), String> {
    let install = installed_here(game).ok_or("it is not installed on this PC")?;
    match crate::translate::translated_copy(Path::new(&install.folder)) {
        Some(copy) => play_from(ctx, client, game, &copy),
        None => play_original(ctx, client, game),
    }
}

/// Start the game itself, time it, and tell the server how long it was
/// played. With the setting on, the game's own updater runs first when it
/// has one.
pub fn play_original(ctx: &Context, client: &Client, game: &Game) -> Result<(), String> {
    let install = installed_here(game).ok_or("it is not installed on this PC")?;
    let folder = PathBuf::from(&install.folder);
    if settings().update_before_play && crate::nexus_update::updater(&folder).is_some() {
        return update(ctx, client, game, true);
    }
    play_from(ctx, client, game, &folder)
}

/// Run the game's own updater, then start the game if `then_play`. A failed
/// update does not stop the game, unless it left the game half changed.
pub fn update(ctx: &Context, client: &Client, game: &Game, then_play: bool) -> Result<(), String> {
    let install = installed_here(game).ok_or("it is not installed on this PC")?;
    let folder = PathBuf::from(&install.folder);
    if playing(game.id).is_some() {
        return Err("it is already running".into());
    }
    if busy_with(game.id) || crate::translate::busy_with() == Some(game.id) {
        return Err("wait for the game's files to finish changing".into());
    }
    let script = crate::nexus_update::updater(&folder).ok_or("this game has no updater of its own")?;
    lock().updating.insert(game.id, "checking for an update".into());
    let (ctx, client, game) = (ctx.clone(), client.clone(), game.clone());
    std::thread::spawn(move || {
        let got = crate::nexus_update::run(&script, |line| {
            lock().updating.insert(game.id, line.to_string());
            ctx.request_repaint();
        });
        let (said, whole) = match got {
            Ok(said) => (said, true),
            Err(e) => (format!("the game could not be updated: {}", e.why), e.whole),
        };
        {
            let mut i = lock();
            i.updating.remove(&game.id);
            i.update_said.insert(game.id, said.clone());
        }
        let failed = if !whole {
            Some(format!("{said}. It was not started, because the update left it half changed: press Play to finish putting it right"))
        } else if then_play {
            play_from(&ctx, &client, &game, &folder).err()
        } else {
            None
        };
        if let Some(why) = failed {
            lock().not_started.push((game.id, game.title.clone(), why));
        }
        ctx.request_repaint();
    });
    Ok(())
}

/// Start the game from `folder` (its install, or its translated copy).
pub fn play_from(ctx: &Context, client: &Client, game: &Game, folder: &Path) -> Result<(), String> {
    let folder = folder.to_path_buf();
    let exe = launcher(game, &folder).ok_or_else(|| format!("no program to start was found in {}: press Edit and put its name in \u{201c}Launch executable\u{201d}", folder.display()))?;
    if playing(game.id).is_some() {
        return Err("it is already running".into());
    }
    // the game starts without it when it cannot be put in
    let cheats = crate::nexus_cheats::set(&folder, settings().cheats).unwrap_or_else(|e| {
        lock().update_said.insert(game.id, format!("the cheat panel could not be changed in this game: {e}"));
        None
    });
    let mut child = if exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("html")) {
        // a web game: the PC's own browser
        ctx.open_url(eframe::egui::OpenUrl::new_tab(format!("file:///{}", exe.to_string_lossy().replace('\\', "/"))));
        return Ok(());
    } else {
        std::process::Command::new(&exe).args(cheats).current_dir(exe.parent().unwrap_or(&folder)).spawn().map_err(|e| format!("{}: {e}", exe.display()))?
    };
    let started = Instant::now();
    lock().playing.insert(game.id, started);
    let (client, ctx, id) = (client.clone(), ctx.clone(), game.id);
    std::thread::spawn(move || {
        let _ = child.wait();
        let seconds = started.elapsed().as_secs();
        lock().playing.remove(&id);
        if seconds >= 30 {
            let _ = client.game_played(id, seconds);
        }
        ctx.request_repaint();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress() -> Progress {
        Progress { id: 0, cancel: Arc::new(AtomicBool::new(false)), since: Instant::now(), at_last: 0, done: 0 }
    }

    #[test]
    fn archive_paths_cannot_leave_the_folder() {
        assert_eq!(safe_rel("Game/game/script.rpy"), Some(PathBuf::from("Game").join("game").join("script.rpy")));
        assert_eq!(safe_rel("a\\b.txt"), Some(PathBuf::from("a").join("b.txt")));
        for bad in ["../evil.exe", "a/../../evil", "/etc/passwd", "C:\\Windows\\x", "C:x", ""] {
            assert_eq!(safe_rel(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_zip_is_unpacked_and_packed_back() {
        let dir = tempfile_dir("nexus-local-zip");
        let src = dir.join("src");
        fs::create_dir_all(src.join("Lanterns").join("game")).unwrap();
        fs::write(src.join("Lanterns").join("Lanterns.exe"), b"MZ not really").unwrap();
        fs::write(src.join("Lanterns").join("Lanterns.py"), b"# renpy").unwrap();
        fs::write(src.join("Lanterns").join("game").join("script.rpy"), b"label start:\n").unwrap();
        // pack it the way an uninstall does, then unpack it the way an install does
        let zip_path = dir.join("copy.zip");
        pack(&src.join("Lanterns"), &[], &zip_path, &mut progress()).unwrap();
        assert_eq!(kind_of(&zip_path).unwrap(), Kind::Zip);
        let dest = dir.join("out");
        unpack(&zip_path, &dest, &mut progress()).unwrap();
        // a copy holds game/ beside its saves list: the game is in game/
        assert_eq!(single_top(&dest), dest);
        let folder = dest.join("game");
        assert_eq!(fs::read(folder.join("game").join("script.rpy")).unwrap(), b"label start:\n");
        let g = Game { launch: String::new(), ..Default::default() };
        assert_eq!(launcher(&g, &folder).unwrap().file_name().unwrap(), "Lanterns.exe");
        // an archive with a readme beside the game's folder
        let wrapped = dir.join("wrapped");
        let put = |rel: &str, size: usize| {
            let to = wrapped.join(rel);
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::write(to, vec![0u8; size]).unwrap();
        };
        put("readme.txt", 5);
        put("Harbour v2/Game.exe", 10);
        put("Harbour v2/notification_helper.exe", 90);
        put("Harbour v2/www/index.html", 5);
        assert_eq!(launcher(&g, &wrapped).unwrap(), wrapped.join("Harbour v2").join("Game.exe"));
        assert_eq!(home(&wrapped), wrapped.join("Harbour v2"));
        // a setting left from another version of it does not stop it; one that names a program there is used
        assert!(launcher(&Game { launch: "Old.exe".into(), ..Default::default() }, &wrapped).unwrap().ends_with("Game.exe"));
        put("Harbour v2/Harbour.exe", 5);
        assert!(launcher(&Game { launch: "Harbour.exe".into(), ..Default::default() }, &wrapped).unwrap().ends_with("Harbour.exe"));
        // a program at the top is the game, whatever is below it
        put("Top.exe", 1);
        assert_eq!(home(&wrapped), wrapped);
        assert!(fs::read_to_string(dest.join(SAVES_LIST)).unwrap().starts_with('['));
        // a zip that tries to climb out writes nothing outside
        let evil = dir.join("evil.zip");
        {
            let mut z = zip::ZipWriter::new(File::create(&evil).unwrap());
            z.start_file("../outside.txt", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"x").unwrap();
            z.finish().unwrap();
        }
        let dest2 = dir.join("out2");
        unpack(&evil, &dest2, &mut progress()).unwrap();
        assert!(!dir.join("outside.txt").exists());
        assert!(kind_of(&dir.join("src").join("Lanterns").join("Lanterns.py")).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_folders_inside_the_games_folder_are_deleted() {
        let dir = tempfile_dir("nexus-local-del");
        let root = dir.join("Games");
        fs::create_dir_all(root.join("Lanterns")).unwrap();
        assert!(deletable(&root.join("Lanterns"), &root));
        assert!(!deletable(&root, &root));
        assert!(!deletable(&dir, &root));
        assert!(!deletable(&root.join("Lanterns").join("..").join(".."), &root));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn folder_bundle_stream_matches_declared_length() {
        let dir = tempfile_dir("nexus-local-bundle");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), b"hello").unwrap();
        fs::write(dir.join("sub").join("b.bin"), b"0123456789").unwrap();
        let files = files_under(&dir);
        let (mut reader, declared) = FolderBundleReader::new(files);
        let mut buf = Vec::new();
        reader.read_to_end(&mut buf).unwrap();
        assert_eq!(buf.len() as u64, declared);
        assert_eq!(&buf[..8], b"HYRF01\0\0");
        assert_eq!(&buf[buf.len() - 4..], &[0, 0, 0, 0]);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A new, uniquely named folder for a test.
    #[test]
    fn only_a_game_is_taken_for_one() {
        let base = tempfile_dir("only-games");
        let game = base.join("game");
        fs::create_dir_all(game.join("www/js")).unwrap();
        fs::write(game.join("Game.exe"), b"MZ").unwrap();
        fs::write(game.join("www/js/rpg_core.js"), b"//").unwrap();
        assert!(matches!(inspect_upload_source(&game, false), Ok(UploadSourceInfo::Folder { files: 2, .. })));
        let pictures = base.join("pictures");
        fs::create_dir_all(&pictures).unwrap();
        fs::write(pictures.join("a.png"), b"x").unwrap();
        assert!(inspect_upload_source(&pictures, false).unwrap_err().contains("does not look like a game"));
        // a patch for a game that is there may be only pictures
        assert!(inspect_upload_source(&pictures, true).is_ok());
        // a drive, Windows and a person's own folder are never a game, patch or not
        for dir in [std::env::var("SystemDrive").unwrap() + "\\", std::env::var("SystemRoot").unwrap(), std::env::var("USERPROFILE").unwrap()] {
            assert!(inspect_upload_source(Path::new(&dir), true).unwrap_err().contains("not one game's folder"), "{dir}");
        }
        // an archive is told by its list, before it is unpacked
        let zip = |name: &str, files: &[&str]| {
            let path = base.join(name);
            let mut z = zip::ZipWriter::new(File::create(&path).unwrap());
            for f in files {
                z.start_file(*f, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(b"x").unwrap();
            }
            z.finish().unwrap();
            path
        };
        assert!(inspect_upload_source(&zip("g.zip", &["Story/Story.exe", "Story/game/script.rpyc"]), false).is_ok());
        assert!(inspect_upload_source(&zip("p.zip", &["a.png", "notes.txt"]), false).is_err());
        assert!(files_within(&game, 1, u64::MAX).is_none() && files_within(&game, 9, 3).is_none() && files_within(&game, 9, 99).is_some());
        fs::remove_dir_all(&base).unwrap();
    }

    fn tempfile_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("{name}-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&d).unwrap();
        d
    }
}
