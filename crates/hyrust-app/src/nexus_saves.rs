//! A game's save files: finding them, packing them alone into a small zip
//! when the game is uninstalled, and putting them back when it is installed
//! again. The game's own files are never kept (the owner's rule: nothing
//! but the saves).
//!
//! Where saves are looked for:
//! - inside the game's folder, by what save files and folders are called
//!   (`save/`, `game/saves/`, `*.rpgsave`, `Save01.rvdata2`...), and anything
//!   else the game wrote there since it was installed;
//! - the places outside it that engines use (Ren'Py, Unity, Unreal, Godot,
//!   GameMaker);
//! - the translated copy beside it, which has saves of its own.

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

/// The list inside the zip: what each `outside/<n>` folder was.
const LIST: &str = "nexus-saves.json";
/// A file the game wrote that is not known for a save is kept up to this size.
const MOST_OTHER: u64 = 64 * 1024 * 1024;

/// One file to keep: where it is, its name in the zip, its size.
type Item = (PathBuf, String, u64);

/// A folder of saves outside the game's folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Outside {
    pub path: PathBuf,
    /// Only this game's, for certain: it goes with the game. Others stay.
    pub ours: bool,
}

/// Everything there is to keep of a game.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub(crate) items: Vec<Item>,
    pub outside: Vec<Outside>,
}

impl Found {
    pub fn files(&self) -> usize {
        self.items.len()
    }

    pub fn bytes(&self) -> u64 {
        self.items.iter().map(|i| i.2).sum()
    }
}

fn lower(rel: &str) -> String {
    rel.replace('\\', "/").to_lowercase()
}

/// Is a file inside a game's folder a save, by what it is called?
pub fn is_save(rel: &str) -> bool {
    let rel = lower(rel);
    let mut parts: Vec<&str> = rel.split('/').collect();
    let Some(name) = parts.pop() else { return false };
    if parts.iter().any(|d| matches!(*d, "save" | "saves" | "savedata" | "save_data" | "save data" | "savegame" | "savegames" | "saved games" | "savefiles")) {
        return true;
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    match ext {
        "rpgsave" | "rmmzsave" | "lsd" | "sav" | "save" => true,
        // RPG Maker XP, VX, VX Ace: Save01.rvdata2 beside the game
        "rxdata" | "rvdata" | "rvdata2" | "dat" | "bin" => parts.is_empty() && stem.starts_with("save"),
        _ => false,
    }
}

/// Is a file never worth keeping though the game wrote it: programs, the
/// engine's own compiled files, logs and caches?
fn is_noise(rel: &str) -> bool {
    let rel = lower(rel);
    let mut parts: Vec<&str> = rel.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    if parts.iter().any(|d| d.contains("cache") || matches!(*d, "logs" | "log" | "tmp" | "temp" | "crashes" | "crashpad" | "__pycache__" | "gameupdate" | crate::nexus_cheats::MOD)) {
        return true;
    }
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    matches!(ext, "exe" | "dll" | "so" | "pyd" | "pyc" | "pyo" | "rpyc" | "rpymc" | "rpa" | "pak" | "pck" | "log" | "tmp" | "dmp" | "nexus-part") || matches!(name, "log.txt" | "traceback.txt" | "errors.txt" | "index.html" | crate::nexus_cheats::FILE)
}

/// Every file under `dir`, with its path inside it, its size and when it
/// last changed. Links are not followed.
pub(crate) fn walk(dir: &Path) -> Result<Vec<(PathBuf, String, u64, SystemTime)>, String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        // a folder that cannot be read may hold saves: say so, never skip it
        let said = |e: std::io::Error| format!("{}: {e}", d.display());
        for e in fs::read_dir(&d).map_err(said)? {
            let e = e.map_err(said)?;
            let kind = e.file_type().map_err(said)?;
            let path = e.path();
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                let meta = e.metadata().map_err(said)?;
                let rel = path.strip_prefix(dir).unwrap_or(&path).components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
                out.push((path, rel, meta.len(), meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
            }
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(out)
}

/// `home`'s path inside `folder`, with a slash after it; nothing when they
/// are the same folder.
fn inside(folder: &Path, home: &Path) -> String {
    home.strip_prefix(folder).map(|r| r.components().map(|c| format!("{}/", c.as_os_str().to_string_lossy())).collect()).unwrap_or_default()
}

/// What to keep of the game in `folder`, installed at `since_ms`, with the
/// save folders outside it and its translated copy's folder (or where that
/// copy's saves wait for it).
pub fn find(folder: &Path, since_ms: u64, outside: Vec<Outside>, translated: Option<&Path>) -> Result<Found, String> {
    let since = SystemTime::UNIX_EPOCH + Duration::from_millis(since_ms);
    let mut items = Vec::new();
    if folder.is_dir() {
        // named from the game's own folder, so they fit the same game
        // packed another way; what is beside that folder, from the top
        let home = super::nexus_local::home(folder);
        let inner = inside(folder, &home);
        // what the game's own updater wrote is the game, not the player's
        let updated = crate::nexus_update::written(&home);
        for (path, rel, size, changed) in walk(folder)? {
            let (top, rel) = match rel.strip_prefix(&inner) {
                Some(rest) => ("game", rest),
                None => ("beside", rel.as_str()),
            };
            if is_save(rel) || (since_ms > 0 && changed >= since && size <= MOST_OTHER && !is_noise(rel) && !updated.holds(rel, size, changed)) {
                items.push((path, format!("{top}/{rel}"), size));
            }
        }
    }
    // all of the copy was written by the translation: by name alone
    if let Some(copy) = translated.filter(|c| c.is_dir()) {
        for (path, rel, size, _) in walk(copy)? {
            if is_save(&rel) {
                items.push((path, format!("translated/{rel}"), size));
            }
        }
    }
    let mut places = Vec::new();
    for place in outside {
        if !place.path.is_dir() {
            continue;
        }
        let n = places.len();
        for (path, rel, size, _) in walk(&place.path)? {
            if !is_noise(&rel) {
                items.push((path, format!("outside/{n}/{rel}"), size));
            }
        }
        places.push(place);
    }
    Ok(Found { items, outside: places })
}

#[derive(Serialize, Deserialize)]
struct Place {
    /// Its folder inside the zip: `outside/<n>`.
    n: usize,
    /// Where it was, `%APPDATA%\...` style.
    path: String,
}

/// Pack what was found into a zip at `to`.
pub fn pack(found: &Found, to: &Path) -> Result<(), String> {
    let mut z = zip::ZipWriter::new(BufWriter::new(File::create(to).map_err(|e| format!("{}: {e}", to.display()))?));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
    for (path, name, size) in &found.items {
        z.start_file(name.as_str(), opts).map_err(|e| e.to_string())?;
        let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let copied = std::io::copy(&mut f, &mut z).map_err(|e| format!("{}: {e}", path.display()))?;
        if copied < *size {
            return Err(format!("{} was cut short while it was read", path.display()));
        }
    }
    let places: Vec<Place> = found.outside.iter().enumerate().map(|(n, o)| Place { n, path: tokenise(&o.path.to_string_lossy()) }).collect();
    z.start_file(LIST, opts).map_err(|e| e.to_string())?;
    z.write_all(serde_json::to_string_pretty(&places).map_err(|e| e.to_string())?.as_bytes()).map_err(|e| e.to_string())?;
    z.finish().map_err(|e| e.to_string())?.flush().map_err(|e| e.to_string())
}

/// Put the saves in `zip` back: the game's into `folder`, the translated
/// copy's into `translated`, the others where they were. A save replaces
/// the file a fresh game came with; any other file only goes where there is
/// none. Gives how many files were put back.
pub fn restore(zip: &Path, folder: &Path, translated: &Path) -> Result<usize, String> {
    let mut z = zip::ZipArchive::new(BufReader::new(File::open(zip).map_err(|e| e.to_string())?)).map_err(|e| format!("the saves could not be read: {e}"))?;
    let places: Vec<Place> = {
        let mut text = String::new();
        z.by_name(LIST).map_err(|e| format!("the saves could not be read: {e}"))?.read_to_string(&mut text).map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|e| format!("the saves could not be read: {e}"))?
    };
    let home = super::nexus_local::home(folder);
    let inner = inside(folder, &home);
    let mut count = 0;
    for i in 0..z.len() {
        let mut f = z.by_index(i).map_err(|e| e.to_string())?;
        let name = f.name().map_err(|e| e.to_string())?.into_owned();
        if f.is_dir() || f.is_symlink() || name == LIST {
            continue;
        }
        let Some((top, rest)) = name.split_once('/') else { continue };
        let (root, rel, over) = match top {
            "game" => {
                // saves kept before 2026-12-16's fix were named from the top
                let rest = rest.strip_prefix(&inner).unwrap_or(rest);
                (home.clone(), rest.to_string(), is_save(rest))
            }
            "beside" => (folder.to_path_buf(), rest.to_string(), is_save(rest)),
            "translated" => (translated.to_path_buf(), rest.to_string(), true),
            "outside" => {
                let Some((n, rel)) = rest.split_once('/') else { continue };
                let Some(root) = n.parse().ok().and_then(|n: usize| places.iter().find(|p| p.n == n)).and_then(|p| untokenise(&p.path)) else { continue };
                (root, rel.to_string(), false)
            }
            _ => continue,
        };
        let Some(rel) = super::nexus_local::safe_rel(&rel) else { continue };
        let to = root.join(rel);
        if to.exists() && !over {
            continue;
        }
        let said = |e: std::io::Error| format!("{}: {e}", to.display());
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir).map_err(said)?;
        }
        let mut out = BufWriter::new(File::create(&to).map_err(said)?);
        std::io::copy(&mut f, &mut out).map_err(said)?;
        out.flush().map_err(said)?;
        count += 1;
    }
    Ok(count)
}

/// Move the translated copy's saves that waited in `from` into the copy,
/// now it is made.
pub fn hand_over(from: &Path, copy: &Path) -> Result<(), String> {
    if !from.is_dir() || !copy.is_dir() {
        return Ok(());
    }
    for (path, rel, _, _) in walk(from)? {
        let to = copy.join(&rel);
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        fs::copy(&path, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    fs::remove_dir_all(from).map_err(|e| format!("{}: {e}", from.display()))
}

// ------------------------------------------------------------ places outside the game

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Save folders outside the game's that engines use: `known` (Ren'Py's and
/// Unity's, read from the game's own files), Unreal's by the project's
/// name, Godot's and GameMaker's by the program's.
pub fn outside(folder: &Path, known: &[String]) -> Vec<Outside> {
    let folder = &super::nexus_local::home(folder);
    let mut out: Vec<Outside> = known
        .iter()
        .map(PathBuf::from)
        .map(|path| {
            let ours = ["RenPy", "LocalLow"].iter().any(|k| path.components().any(|c| c.as_os_str() == *k)) && path.components().count() >= 4;
            Outside { path, ours }
        })
        .collect();
    let mut add = |path: PathBuf, ours: bool| {
        if path.is_dir() && !out.iter().any(|o| o.path == path) {
            out.push(Outside { path, ours });
        }
    };
    for e in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = e.path();
        let (Some(stem), Some(name)) = (path.file_stem().map(|s| s.to_string_lossy().into_owned()), path.file_name().map(|s| s.to_string_lossy().into_owned())) else { continue };
        if path.join("Content").join("Paks").is_dir() {
            if let Some(local) = env_dir("LOCALAPPDATA") {
                add(local.join(&name).join("Saved").join("SaveGames"), true);
            }
        } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) && !is_plain_name(&stem) {
            if let Some(roaming) = env_dir("APPDATA") {
                add(roaming.join("Godot").join("app_userdata").join(&stem), true);
            }
            // GameMaker's, where the folder is taken by name alone: left in place
            if folder.join("data.win").is_file()
                && let Some(local) = env_dir("LOCALAPPDATA")
            {
                add(local.join(&stem), false);
            }
        }
    }
    out
}

/// A program name many games share, which says nothing about whose a folder is.
fn is_plain_name(stem: &str) -> bool {
    let s = stem.to_lowercase();
    matches!(s.as_str(), "game" | "nw" | "launcher" | "start" | "play" | "player" | "setup" | "config" | "notification_helper") || s.starts_with("unins") || s.starts_with("unitycrash")
}

/// A path with this PC's folders written as `%APPDATA%` and the like, so
/// saves can go back on another PC.
pub fn tokenise(path: &str) -> String {
    for var in ["APPDATA", "LOCALAPPDATA", "USERPROFILE"] {
        if let Some(dir) = env_dir(var) {
            let d = dir.to_string_lossy().into_owned();
            if path.to_lowercase().starts_with(&d.to_lowercase())
                && let Some(rest) = path.get(d.len()..)
            {
                return format!("%{var}%{rest}");
            }
        }
    }
    path.to_string()
}

pub fn untokenise(path: &str) -> Option<PathBuf> {
    if Path::new(path).components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return None;
    }
    for var in ["APPDATA", "LOCALAPPDATA", "USERPROFILE"] {
        if let Some(rest) = path.strip_prefix(&format!("%{var}%")) {
            return Some(PathBuf::from(format!("{}{rest}", env_dir(var)?.to_string_lossy())));
        }
    }
    Path::new(path).is_absolute().then(|| PathBuf::from(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn old(root: &Path, rel: &str) {
        let f = File::options().write(true).open(root.join(rel)).unwrap();
        f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000)).unwrap();
    }

    fn names(f: &Found) -> Vec<&str> {
        f.items.iter().map(|i| i.1.as_str()).collect()
    }

    #[test]
    fn saves_are_known_by_name() {
        for yes in ["www/save/file1.rpgsave", "save/global.rmmzsave", "game/saves/1-1-LT1.save", "Save01.rvdata2", "Save1.rxdata", "Save01.lsd", "SaveData/slot.json", "slot1.sav"] {
            assert!(is_save(yes), "{yes}");
        }
        for no in ["www/data/Map001.json", "Data/Actors.rvdata2", "game/script.rpy", "www/img/pictures/saver.png", "Game.exe", "data.bin"] {
            assert!(!is_save(no), "{no}");
        }
    }

    #[test]
    fn only_saves_are_kept_and_they_come_back() {
        let dir = std::env::temp_dir().join(format!("nexus-saves-{}-{:?}", std::process::id(), std::thread::current().id()));
        let (game, copy, out) = (dir.join("Game"), dir.join("Game (English)"), dir.join("far").join("Godot"));
        // the game as it came, then what playing it wrote
        for f in ["Game.exe", "www/data/Map001.json", "www/audio/a.ogg", "www/save/file1.rpgsave"] {
            put(&game, f, "as it came");
            old(&game, f);
        }
        put(&game, "www/save/file1.rpgsave", "hour 12");
        old(&game, "www/save/file1.rpgsave");
        put(&game, "progress.json", "chapter 3");
        put(&game, "game/script.rpyc", "compiled");
        put(&game, "cache/x.json", "x");
        put(&copy, "www/data/Map001.json", "in English");
        put(&copy, "www/save/file2.rpgsave", "copy's own");
        put(&out, "slot.dat", "outside");
        put(&out, "Player.log", "noise");
        let found = find(&game, 1_500_000_000_000, vec![Outside { path: out.clone(), ours: true }], Some(&copy)).unwrap();
        assert_eq!(names(&found), ["game/progress.json", "game/www/save/file1.rpgsave", "translated/www/save/file2.rpgsave", "outside/0/slot.dat"]);
        let zip = dir.join("saves.zip");
        pack(&found, &zip).unwrap();

        // everything goes; the game is installed again, a newer version
        for d in [&game, &copy, &out] {
            fs::remove_dir_all(d).unwrap();
        }
        put(&game, "www/save/file1.rpgsave", "as it came");
        put(&game, "www/data/Map001.json", "newer");
        let waiting = dir.join("waiting");
        assert_eq!(restore(&zip, &game, &waiting).unwrap(), 4);
        let read = |p: PathBuf| fs::read_to_string(p).unwrap();
        assert_eq!(read(game.join("www/save/file1.rpgsave")), "hour 12");
        assert_eq!(read(game.join("progress.json")), "chapter 3");
        assert_eq!(read(game.join("www/data/Map001.json")), "newer");
        assert_eq!(read(out.join("slot.dat")), "outside");
        // the copy's saves wait, are kept again meanwhile, and go into it
        assert_eq!(names(&find(&game, 0, Vec::new(), Some(&waiting)).unwrap()), ["game/www/save/file1.rpgsave", "translated/www/save/file2.rpgsave"]);
        put(&copy, "www/save/file2.rpgsave", "new");
        hand_over(&waiting, &copy).unwrap();
        assert_eq!(read(copy.join("www/save/file2.rpgsave")), "copy's own");
        assert!(!waiting.exists());
        // a file the new game came with is not written over by one that is no save
        put(&game, "progress.json", "the new game's");
        restore(&zip, &game, &waiting).unwrap();
        assert_eq!(read(game.join("progress.json")), "the new game's");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saves_fit_the_same_game_packed_another_way() {
        let dir = std::env::temp_dir().join(format!("nexus-saves-way-{}-{:?}", std::process::id(), std::thread::current().id()));
        let (flat, nested) = (dir.join("flat"), dir.join("nested"));
        put(&flat, "Game.exe", "x");
        put(&flat, "www/save/file1.rpgsave", "hour 12");
        put(&flat, "Save01.rvdata2", "old engine");
        put(&nested, "readme.txt", "hello");
        put(&nested, "Harbour v2/Game.exe", "x");
        let zip = dir.join("a.zip");
        pack(&find(&flat, 0, Vec::new(), None).unwrap(), &zip).unwrap();
        assert_eq!(restore(&zip, &nested, &dir.join("waiting")).unwrap(), 2);
        assert_eq!(fs::read_to_string(nested.join("Harbour v2/www/save/file1.rpgsave")).unwrap(), "hour 12");
        // and back again, with a save the game put beside its folder
        put(&nested, "saves/slot.sav", "beside");
        let found = find(&nested, 0, Vec::new(), None).unwrap();
        assert_eq!(names(&found), ["game/Save01.rvdata2", "game/www/save/file1.rpgsave", "beside/saves/slot.sav"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn paths_go_back_only_where_they_may() {
        assert_eq!(untokenise("%APPDATA%\\..\\x"), None);
        assert_eq!(untokenise("relative"), None);
        let a = env_dir("APPDATA").unwrap().join("RenPy").join("X");
        assert_eq!(untokenise(&tokenise(&a.to_string_lossy())), Some(a));
    }
}
