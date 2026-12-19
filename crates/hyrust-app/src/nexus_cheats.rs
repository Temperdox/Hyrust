//! The cheat panel for RPG Maker MV and MZ games (`cheats.js`, Alt+C).
//!
//! Those games are web pages in a browser of their own (NW.js), so the panel
//! is a script the page loads. There are three ways in, the first that fits:
//!
//! * the page is there to be read: one file in the game's `js` folder and
//!   one line in its `index.html`;
//! * the game is locked, and its translation came with a mod loader: a small
//!   mod beside the translation's, as the loader takes them;
//! * the game is packed some other way: its browser is started with a small
//!   extension that adds the script once the game has unpacked itself.
//!   Nothing of the game's is changed.
//!
//! It is put in when Play is pressed and what was written is taken out again
//! at the next Play with the setting off. Older RPG Makers (XP, VX, VX Ace)
//! are not web pages, and the browser in the oldest MV games (before NW.js
//! 0.13) takes no extensions.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Mutex;
use std::time::SystemTime;
use std::fs;
use std::path::{Path, PathBuf};

const SCRIPT: &str = include_str!("cheats.js");
/// The panel's file in a game's `js` folder.
pub const FILE: &str = "hyrust-cheats.js";
const LINE: &[u8] = b"<script type=\"text/javascript\" src=\"js/hyrust-cheats.js\"></script>\n";

/// The folder with the page of the RPG Maker MV or MZ game whose own folder
/// is `home`.
fn page_of(home: &Path) -> Option<PathBuf> {
    [home.join("www"), home.to_path_buf()]
        .into_iter()
        .find(|p| p.join("index.html").is_file() && ["rpg_core.js", "rmmz_core.js"].iter().any(|f| p.join("js").join(f).is_file()))
}

/// How the panel gets into a game.
#[derive(Debug, PartialEq)]
enum Way {
    /// Into the page in this folder.
    Page(PathBuf),
    /// As a mod in this `mods` folder.
    Mod(PathBuf),
    /// With the extension; `known` when it is surely an MV or MZ game, and
    /// not another kind of game in the same browser.
    Extension { known: bool },
}

/// The mod loader some translations of locked games bring.
const LOADER: &str = "EpicModLoader";
/// The panel's folder in `mods`.
pub const MOD: &str = "hyrust-cheats";
const MOD_JSON: &str = r#"{
  "id": "hyrust-cheats",
  "name": "Hyrust cheats",
  "version": "1.0.0",
  "author": "Hyrust",
  "description": "Press Alt+C in the game.",
  "plugins": ["hyrust-cheats.js"]
}
"#;

fn way(folder: &Path) -> Option<Way> {
    let home = crate::nexus_local::home(folder);
    if let Some(page) = page_of(&home) {
        return Some(Way::Page(page));
    }
    let mods = home.join("mods");
    if fs::read_to_string(mods.join("_loader").join("core.js")).is_ok_and(|t| t.contains(LOADER)) {
        return Some(Way::Mod(mods));
    }
    let files: Vec<PathBuf> = fs::read_dir(&home).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    let named = |n: &str| files.iter().any(|f| f.file_name().is_some_and(|f| f.eq_ignore_ascii_case(n)));
    let packs = files.iter().filter(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("nw")));
    let held = packs.map(|f| held(f)).fold(Held::default(), |a, b| Held { browser: a.browser || b.browser, engine: a.engine || b.engine });
    (named("nw.dll") || held.browser).then(|| Way::Extension { known: held.engine || has_saves(&home) })
}

/// Saves only MV and MZ write.
fn has_saves(home: &Path) -> bool {
    [home.join("save"), home.join("www").join("save")]
        .iter()
        .filter_map(|d| fs::read_dir(d).ok())
        .flat_map(|d| d.flatten())
        .any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("rpgsave") || x.eq_ignore_ascii_case("rmmzsave")))
}

/// What the list of files packed in a program names.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Held {
    /// The browser, NW.js.
    browser: bool,
    /// RPG Maker MV's or MZ's engine.
    engine: bool,
}

/// What a file has packed in it, by the names in its first and last 16 MB,
/// where the lists of packed files are. Kept until the file changes.
fn held(file: &Path) -> Held {
    const PART: u64 = 16 << 20;
    type Seen = HashMap<PathBuf, (u64, Option<SystemTime>, Held)>;
    static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
    let Ok(meta) = fs::metadata(file) else { return Held::default() };
    let (len, changed) = (meta.len(), meta.modified().ok());
    let lock = || SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((l, c, h)) = lock().get_or_insert_default().get(file)
        && (*l, *c) == (len, changed)
    {
        return *h;
    }
    let read = || -> std::io::Result<Held> {
        let mut f = fs::File::open(file)?;
        let mut h = Held::default();
        for from in [0, len.saturating_sub(PART).max(PART)] {
            if from >= len && from > 0 {
                break;
            }
            f.seek(SeekFrom::Start(from))?;
            let mut part = Vec::new();
            (&mut f).take(PART).read_to_end(&mut part)?;
            h.browser |= names(&part, "nw.dll");
            h.engine |= names(&part, "rpg_core.js") || names(&part, "rmmz_core.js");
        }
        Ok(h)
    };
    let h = read().unwrap_or_default();
    lock().get_or_insert_default().insert(file.to_path_buf(), (len, changed, h));
    h
}

/// Is `name` in `bytes`, in one or two bytes a letter?
fn names(bytes: &[u8], name: &str) -> bool {
    let wide: Vec<u8> = name.bytes().flat_map(|b| [b, 0]).collect();
    [name.as_bytes(), &wide].iter().any(|n| {
        let mut rest = bytes;
        while let Some(i) = rest.iter().position(|b| *b == n[0]) {
            if rest[i..].starts_with(n) {
                return true;
            }
            rest = &rest[i + 1..];
        }
        false
    })
}

/// Will the game installed in `folder` have the panel?
pub fn fits(folder: &Path) -> bool {
    !matches!(way(folder), None | Some(Way::Extension { known: false }))
}

/// Write the extension in `dir`; gives back what to start the game with.
fn extension(dir: &Path) -> Result<String, String> {
    let shown = dir.to_string_lossy().into_owned();
    if shown.contains(',') {
        return Err(format!("{shown} has a comma in it, which the game's browser cannot take"));
    }
    fs::create_dir_all(dir).map_err(|e| format!("{shown}: {e}"))?;
    let manifest = r#"{"manifest_version": 2, "name": "Hyrust cheats", "version": "1.0", "permissions": ["<all_urls>"], "content_scripts": [{"matches": ["<all_urls>"], "js": ["panel.js"], "run_at": "document_end", "all_frames": true}]}"#;
    // an extension's own script cannot see the game: the page has to run it
    let script = serde_json::to_string(SCRIPT).map_err(|e| e.to_string())?;
    let panel = format!("var s = document.createElement(\"script\");\ns.textContent = {script};\n(document.head || document.documentElement).appendChild(s);\n");
    for (name, text) in [("manifest.json", manifest), ("panel.js", &panel)] {
        let to = dir.join(name);
        if fs::read(&to).ok().as_deref() != Some(text.as_bytes()) {
            replace(&to, text.as_bytes())?;
        }
    }
    Ok(format!("--load-extension={shown}"))
}

fn at(all: &[u8], what: &[u8]) -> Option<usize> {
    all.windows(what.len()).rposition(|w| w.eq_ignore_ascii_case(what))
}

/// The page with the panel's line in it once, or without it. Bytes, as a
/// page may be in any encoding.
fn page_with(page: &[u8], on: bool) -> Vec<u8> {
    let mut out = page.to_vec();
    while let Some(n) = at(&out, LINE) {
        out.drain(n..n + LINE.len());
    }
    if on {
        let n = at(&out, b"</body>").or_else(|| at(&out, b"</html>")).unwrap_or(out.len());
        out.splice(n..n, LINE.iter().copied());
    }
    out
}

/// Write a file whole or not at all.
fn replace(to: &Path, bytes: &[u8]) -> Result<(), String> {
    let said = |e: std::io::Error| format!("{}: {e}", to.display());
    let part = to.with_extension("hyrust-part");
    fs::write(&part, bytes).and_then(|()| fs::rename(&part, to)).map_err(|e| {
        let _ = fs::remove_file(&part);
        said(e)
    })
}

/// Put the panel in the game installed in `folder`, or take it out. A game
/// it does not fit is left alone. Gives back what to start the game with.
pub fn set(folder: &Path, on: bool) -> Result<Option<String>, String> {
    match way(folder) {
        Some(Way::Page(page)) => in_page(&page, on).map(|()| None),
        Some(Way::Mod(mods)) => as_mod(&mods.join(MOD), on).map(|()| None),
        Some(Way::Extension { .. }) if on => extension(&crate::config::data_dir().join("cheat-panel")).map(Some),
        _ => Ok(None),
    }
}

fn as_mod(dir: &Path, on: bool) -> Result<(), String> {
    let said = |e: std::io::Error| format!("{}: {e}", dir.display());
    let files = [("mod.json", MOD_JSON), (FILE, SCRIPT)];
    if on {
        fs::create_dir_all(dir).map_err(said)?;
        for (name, text) in files {
            replace(&dir.join(name), text.as_bytes())?;
        }
    } else if dir.is_dir() {
        for (name, _) in files {
            if dir.join(name).is_file() {
                fs::remove_file(dir.join(name)).map_err(said)?;
            }
        }
        fs::remove_dir(dir).map_err(said)?;
    }
    Ok(())
}

fn in_page(page: &Path, on: bool) -> Result<(), String> {
    let script = page.join("js").join(FILE);
    if !on && !script.exists() {
        return Ok(());
    }
    if on && fs::read(&script).ok().as_deref() != Some(SCRIPT.as_bytes()) {
        replace(&script, SCRIPT.as_bytes())?;
    }
    let index = page.join("index.html");
    let was = fs::read(&index).map_err(|e| format!("{}: {e}", index.display()))?;
    let now = page_with(&was, on);
    if now != was {
        replace(&index, &now)?;
    }
    if !on {
        fs::remove_file(&script).map_err(|e| format!("{}: {e}", script.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_goes_in_once_and_comes_out_whole() {
        let dir = std::env::temp_dir().join(format!("nexus-cheats-{}-{:?}", std::process::id(), std::thread::current().id()));
        // not all of it is UTF-8, as in some games
        let html: &[u8] = b"<html>\r\n<body>\x83\x51<script src=\"js/main.js\"></script>\r\n</BODY>\r\n</html>\r\n";
        for (kind, core, www) in [("mv", "rpg_core.js", "www"), ("mz", "rmmz_core.js", "")] {
            // a folder down, beside a readme
            let page = dir.join(kind).join("Harbour").join(www);
            fs::create_dir_all(page.join("js")).unwrap();
            fs::write(dir.join(kind).join("Harbour").join("Game.exe"), "x").unwrap();
            fs::write(page.join("js").join(core), "").unwrap();
            fs::write(page.join("index.html"), html).unwrap();
            let folder = dir.join(kind);
            assert!(fits(&folder));
            set(&folder, true).unwrap();
            set(&folder, true).unwrap();
            let now = fs::read(page.join("index.html")).unwrap();
            assert_eq!(now.len(), html.len() + LINE.len(), "in it once");
            assert!(at(&now, LINE).unwrap() > at(&now, b"main.js").unwrap());
            assert!(page.join("js").join(FILE).is_file());
            // no save of the player's
            assert_eq!(crate::nexus_saves::find(&folder, 1, Vec::new(), None).unwrap().items.iter().filter(|i| i.1.contains("index.html") || i.1.contains(FILE)).count(), 0);
            set(&folder, false).unwrap();
            assert_eq!(fs::read(page.join("index.html")).unwrap(), html);
            assert!(!page.join("js").join(FILE).exists());
        }
        // a locked game with its translation's mod loader
        let locked = dir.join("locked");
        fs::create_dir_all(locked.join("mods").join("_loader")).unwrap();
        fs::write(locked.join("Game.exe"), "x").unwrap();
        fs::write(locked.join("nw.dll"), "x").unwrap();
        fs::write(locked.join("index.html"), html).unwrap();
        assert_eq!(way(&locked), Some(Way::Extension { known: false }));
        assert!(!fits(&locked), "any game in that browser, as far as can be seen");
        fs::create_dir_all(locked.join("save")).unwrap();
        fs::write(locked.join("save").join("global.rmmzsave"), "x").unwrap();
        assert!(fits(&locked));
        fs::write(locked.join("mods").join("_loader").join("core.js"), "window.EpicModLoader = 1").unwrap();
        assert_eq!(set(&locked, true), Ok(None));
        let put = locked.join("mods").join(MOD);
        assert!(serde_json::from_slice::<serde_json::Value>(&fs::read(put.join("mod.json")).unwrap()).unwrap()["plugins"][0] == FILE && put.join(FILE).is_file());
        let saves = crate::nexus_saves::find(&locked, 1, Vec::new(), None).unwrap();
        assert!(!saves.items.iter().any(|i| i.1.contains(MOD)));
        set(&locked, false).unwrap();
        assert!(!put.exists() && locked.join("mods").join("_loader").is_dir());
        // all of it in one program, its list of files at the end
        let one = dir.join("one");
        fs::create_dir_all(&one).unwrap();
        let mut exe = vec![7u8; 40 << 20];
        exe.extend(b"www/js/rpg_core.js..n\0w\0.\0d\0l\0l\0");
        fs::write(one.join("Game.exe"), &exe).unwrap();
        assert_eq!(way(&one), Some(Way::Extension { known: true }));
        let arg = extension(&dir.join("panel")).unwrap();
        assert!(arg.starts_with("--load-extension=") && dir.join("panel").join("panel.js").is_file());
        assert!(extension(&dir.join("a,b")).is_err());
        // another engine's game is left alone
        let other = dir.join("other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("index.html"), html).unwrap();
        set(&other, true).unwrap();
        assert_eq!(fs::read(other.join("index.html")).unwrap(), html);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// For `tools/private/cheat-test`: put the panel in the game named by
    /// `HYRUST_CHEAT_GAME`, its extension in `HYRUST_CHEAT_PANEL`.
    #[test]
    #[ignore = "needs a game"]
    fn put_in_a_game() {
        let game = PathBuf::from(std::env::var_os("HYRUST_CHEAT_GAME").unwrap());
        let way = way(&game);
        println!("way {way:?}");
        match way {
            Some(Way::Extension { .. }) => println!("arg {}", extension(Path::new(&std::env::var_os("HYRUST_CHEAT_PANEL").unwrap())).unwrap()),
            _ => assert_eq!(set(&game, true), Ok(None)),
        }
    }
}
