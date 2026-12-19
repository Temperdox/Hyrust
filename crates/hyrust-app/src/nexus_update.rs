//! A game's own updater: the `GameUpdate.bat` some translated games come
//! with (DazedTL's, common on F95zone). It asks the translation's
//! repository for its newest commit, and when the game has an older one,
//! downloads the patch and copies it over the game, all or nothing.
//!
//! Only that script, with its `gameupdate` folder beside it, is ever run:
//! other scripts in a game's folder do anything from starting a tool to
//! deleting files. Run with nothing to read from, it never waits for a key.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant, SystemTime};

use crate::nexus_saves::walk;

const SCRIPT: &str = "GameUpdate.bat";
const KIT: &str = "gameupdate";
/// What the updates wrote, kept beside the updater so it goes with the game.
const WRITTEN: &str = "hyrust-updated.json";
/// An update still running after this is stopped.
const LONGEST: Duration = Duration::from_secs(20 * 60);

/// The updater of the game installed in `folder`.
pub fn updater(folder: &Path) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let home = crate::nexus_local::home(folder);
    let script = home.join(SCRIPT);
    (script.is_file() && home.join(KIT).join("patch.ps1").is_file()).then_some(script)
}

/// What an installed game has.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Has {
    pub updater: bool,
    /// Play puts the cheat panel in: the setting is on and it fits.
    pub cheats: bool,
}

/// What was seen in each game's folder, and when it was last asked for.
static SEEN: Mutex<Option<HashMap<PathBuf, (Instant, Has)>>> = Mutex::new(None);

/// What the game in `folder` has, for pages drawn many times a second. The
/// folder is looked at on another thread, as its disk may be asleep; until
/// that is done this is what was seen before.
pub fn has(ctx: &eframe::egui::Context, folder: &Path) -> Has {
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_default();
    let was = seen.get(folder).copied();
    if let Some((at, has)) = was
        && at.elapsed() < Duration::from_secs(10)
    {
        return has;
    }
    let has = was.map(|w| w.1).unwrap_or_default();
    seen.insert(folder.to_path_buf(), (Instant::now(), has));
    let (ctx, folder) = (ctx.clone(), folder.to_path_buf());
    std::thread::spawn(move || {
        let now = look(&folder);
        if let Some(seen) = SEEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            seen.insert(folder, (Instant::now(), now));
        }
        if now != has {
            ctx.request_repaint();
        }
    });
    has
}

fn look(folder: &Path) -> Has {
    Has { updater: updater(folder).is_some(), cheats: crate::nexus_local::settings().cheats && crate::nexus_cheats::fits(folder) }
}

/// Look at every game again: a setting changed.
pub fn look_again() {
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Files an update wrote: size and time of each, by its path in the game.
#[derive(Default)]
pub struct Written(HashMap<String, (u64, u64)>);

impl Written {
    /// Is this file still as the update wrote it?
    pub fn holds(&self, rel: &str, size: u64, changed: SystemTime) -> bool {
        self.0.get(rel) == Some(&(size, millis(changed)))
    }
}

fn millis(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// What the updates of the game in `home` wrote.
pub fn written(home: &Path) -> Written {
    fs::read(home.join(KIT).join(WRITTEN)).ok().and_then(|b| serde_json::from_slice(&b).ok()).map(Written).unwrap_or_default()
}

fn files(home: &Path) -> Result<HashMap<String, (u64, u64)>, String> {
    Ok(walk(home)?.into_iter().map(|(_, rel, size, changed)| (rel, (size, millis(changed)))).collect())
}

/// An update that did not work.
pub struct Failed {
    pub why: String,
    /// The game is whole: as it was before the update.
    pub whole: bool,
}

/// Run the updater and wait for it. `say` is given what it says as it goes.
pub fn run(script: &Path, mut say: impl FnMut(&str)) -> Result<String, Failed> {
    let home = script.parent().unwrap_or(Path::new("."));
    let safe = |why: String| Failed { why, whole: true };
    let before = files(home).map_err(safe)?;
    let mut command = Command::new(script);
    command.current_dir(home).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // no console window
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(|e| safe(format!("{}: {e}", script.display())))?;
    let (tx, rx) = channel::<String>();
    if let Some(out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut out = BufReader::new(out);
            let mut line = Vec::new();
            while out.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                let _ = tx.send(String::from_utf8_lossy(&line).trim().to_string());
                line.clear();
            }
        });
    }
    let since = Instant::now();
    let (mut error, mut current, mut stopped) = (None, false, false);
    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(line) => {
                if let Some(e) = line.strip_prefix("ERROR: ") {
                    error = Some(e.trim().to_string());
                }
                current |= line.starts_with("Already up to date");
                if let Some(s) = step(&line) {
                    say(s);
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if !stopped && since.elapsed() > LONGEST {
            stopped = true;
            stop(&mut child);
        }
    }
    let ended = child.wait().map_err(|e| safe(e.to_string()))?;
    // its journal is there only while the game is half changed
    let whole = !home.join(KIT).join("undo").join("journal.txt").exists();
    if stopped {
        return Err(Failed { why: "it took too long and was stopped".into(), whole });
    }
    let after = files(home).map_err(|why| Failed { why, whole })?;
    let mut wrote = written(home).0;
    let mut n = 0usize;
    for (rel, was) in after {
        if before.get(&rel) != Some(&was) {
            n += usize::from(!rel.starts_with(KIT));
            wrote.insert(rel, was);
        }
    }
    let mut unnoted = String::new();
    if n > 0 {
        let kept = serde_json::to_vec(&wrote).map_err(|e| e.to_string()).and_then(|b| fs::write(home.join(KIT).join(WRITTEN), b).map_err(|e| e.to_string()));
        if let Err(e) = kept {
            unnoted = format!("; what it wrote could not be noted, so an uninstall may keep some of it with your saves ({e})");
        }
    }
    if !ended.success() || !whole {
        return Err(Failed { why: error.unwrap_or_else(|| "its updater stopped with an error".into()), whole });
    }
    Ok(if current {
        "the game is up to date".into()
    } else if n == 0 {
        "nothing to update".into()
    } else {
        format!("the game was updated ({n} file{}){unnoted}", if n == 1 { "" } else { "s" })
    })
}

/// What a line of the updater's says in our words, when it is a step.
fn step(line: &str) -> Option<&'static str> {
    [
        ("Pulling patch", "checking for an update"),
        ("Downloading patch", "downloading the update"),
        ("Download complete", "unpacking the update"),
        ("Git is not installed", "downloading what the updater needs"),
        ("Applying patch", "updating the game"),
        ("Putting the game back", "putting the game back as it was"),
    ]
    .into_iter()
    .find(|(starts, _)| line.starts_with(starts))
    .map(|(_, said)| said)
}

/// Stop our own child and what it started. An update stopped partway is
/// undone by the updater's next run.
fn stop(child: &mut std::process::Child) {
    let mut kill = Command::new("taskkill");
    kill.args(["/PID", &child.id().to_string(), "/T", "/F"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        kill.creation_flags(0x0800_0000);
    }
    if !kill.status().is_ok_and(|s| s.success()) {
        let _ = child.kill();
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn game(name: &str, bat: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nexus update {name} {}", std::process::id()));
        for (f, text) in [("Harbour/Game.exe", "x"), ("Harbour/www/data/Map1.json", "old"), ("Harbour/gameupdate/patch.ps1", "#"), ("readme.txt", "hi"), ("Harbour/GameUpdate.bat", bat)] {
            let to = dir.join(f);
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::write(to, text).unwrap();
        }
        dir
    }

    #[test]
    fn an_update_runs_and_what_it_wrote_is_no_save() {
        // asks for a key, as the real one does: there is nobody to press it
        let dir = game("ok", "@echo off\r\necho Pulling patch from x\r\necho Downloading patch... y\r\necho in English> www\\data\\Map1.json\r\necho new> www\\data\\Map2.json\r\npause\r\nexit /b 0\r\n");
        let script = updater(&dir).expect("the updater is found a folder down");
        std::thread::sleep(Duration::from_millis(30));
        let mut said = Vec::new();
        let got = run(&script, |s| said.push(s.to_string())).unwrap_or_else(|e| panic!("{}", e.why));
        assert_eq!(got, "the game was updated (2 files)");
        assert_eq!(said, ["checking for an update", "downloading the update"]);
        let home = dir.join("Harbour");
        fs::create_dir_all(home.join("www/save")).unwrap();
        fs::write(home.join("www/save/file1.rpgsave"), "hour 2").unwrap();
        fs::write(home.join("progress.json"), "chapter 1").unwrap();
        let found = crate::nexus_saves::find(&dir, 1, Vec::new(), None).unwrap();
        let names: Vec<&str> = found.items.iter().map(|i| i.1.as_str()).collect();
        assert!(names.contains(&"game/progress.json") && names.contains(&"game/www/save/file1.rpgsave"), "{names:?}");
        assert!(!names.iter().any(|n| n.contains("Map") || n.contains("gameupdate")), "{names:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_update_says_why_and_whether_the_game_is_whole() {
        let dir = game("no", "@echo off\r\necho ERROR: no network\r\nexit /b 1\r\n");
        let e = run(&updater(&dir).unwrap(), |_| {}).err().unwrap();
        assert_eq!((e.why.as_str(), e.whole), ("no network", true));
        fs::create_dir_all(dir.join("Harbour/gameupdate/undo")).unwrap();
        fs::write(dir.join("Harbour/gameupdate/undo/journal.txt"), "added x").unwrap();
        assert!(!run(&updater(&dir).unwrap(), |_| {}).err().unwrap().whole);
        // any other script is left alone
        fs::remove_file(dir.join("Harbour/gameupdate/patch.ps1")).unwrap();
        assert!(updater(&dir).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }
}
