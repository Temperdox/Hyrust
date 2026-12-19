//! Translating an RPG Maker game installed by Nexus, on this PC, through
//! the local Ollama ([`hyrust_localize`]). One at a time, on its own
//! thread; the game page has the Translate button and this the overlay
//! that shows the run, a colour for each stage.
//!
//! The original folder is never written to: the translation goes into a
//! copy beside it, `<folder> (English)`, and the work (the context, the
//! cast, the translations so far, the report) is kept in
//! `%APPDATA%\Hyrust\translate\<game id>`, so a stopped run carries on.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use eframe::egui::{self, Color32, Context, Id, Rect, Sense, Ui, pos2, vec2};
use hyrust_api_types::Game;
use hyrust_localize::job::{self, Hooks, Progress, Report, Settings, Stage};
use hyrust_localize::ollama::{ADDRESS, Ollama, Own};
use hyrust_localize::source::{self, Found};

use crate::kit::text::{BOLD, SEMIBOLD};
use crate::kit::tokens::Tokens;
use crate::kit::{self, Button};
use crate::nexus_local as local;

/// The model used when none is set: Qwen3-VL 8B, which reads Japanese well
/// and fits a 12 GB card.
pub const MODEL: &str = "qwen3-vl:8b-instruct";

/// The colour of each stage, so it is plain which one is running.
pub fn stage_colour(s: Stage) -> Color32 {
    match s {
        Stage::Reading => Color32::from_rgb(0x94, 0xa3, 0xb8),
        // understanding the story: amber
        Stage::Context => Color32::from_rgb(0xf5, 0xb0, 0x3c),
        // translating: sky blue
        Stage::Translating => Color32::from_rgb(0x4c, 0xb4, 0xff),
        // writing the copy: green
        Stage::Writing | Stage::Done => Color32::from_rgb(0x3e, 0xcf, 0x8e),
        Stage::Failed => Color32::from_rgb(0xf0, 0x5d, 0x5d),
        Stage::Cancelled => Color32::from_rgb(0x94, 0xa3, 0xb8),
    }
}

fn stage_said(s: Stage) -> &'static str {
    match s {
        Stage::Reading => "Getting ready",
        Stage::Context => "Understanding the story",
        Stage::Translating => "Translating",
        Stage::Writing => "Writing the translated copy",
        Stage::Done => "Translated",
        Stage::Failed => "Translation stopped",
        Stage::Cancelled => "Stopped",
    }
}

struct Run {
    game: u64,
    title: String,
    copy: PathBuf,
    work: PathBuf,
    progress: Arc<Mutex<Progress>>,
    cancel: Arc<AtomicBool>,
    /// The overlay is put away (the small pill shows instead).
    hidden: bool,
}

fn run_slot() -> &'static Mutex<Option<Run>> {
    static RUN: OnceLock<Mutex<Option<Run>>> = OnceLock::new();
    RUN.get_or_init(|| Mutex::new(None))
}

fn slot() -> std::sync::MutexGuard<'static, Option<Run>> {
    run_slot().lock().unwrap_or_else(|e| e.into_inner())
}

/// The game being translated, when one is.
pub fn busy_with() -> Option<u64> {
    slot().as_ref().filter(|r| !finished(&r.progress)).map(|r| r.game)
}

fn finished(p: &Arc<Mutex<Progress>>) -> bool {
    p.lock().map(|p| matches!(p.stage, Stage::Done | Stage::Failed | Stage::Cancelled)).unwrap_or(true)
}

/// Where a game's translation goes: beside it, `<folder> (English)`.
pub fn copy_of(folder: &Path, language: &str) -> PathBuf {
    let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "game".into());
    folder.with_file_name(format!("{name} ({language})"))
}

/// Where a game's translation work is kept.
pub fn work_of(game: u64) -> PathBuf {
    crate::config::data_dir().join("translate").join(game.to_string())
}

/// Where the saves of a translated copy wait, after the game is installed
/// again, until it is translated again.
pub fn waiting_saves(game: u64) -> PathBuf {
    work_of(game).join("saves")
}

fn language() -> String {
    let l = local::settings().translate_language;
    if l.trim().is_empty() { "English".into() } else { l.trim().to_string() }
}

fn model() -> String {
    let m = local::settings().translate_model;
    if m.trim().is_empty() { MODEL.into() } else { m.trim().to_string() }
}

/// The translated copy of an installed game, when there is one.
pub fn translated_copy(folder: &Path) -> Option<PathBuf> {
    let copy = copy_of(folder, &language());
    copy.is_dir().then_some(copy)
}

/// What a game folder holds, looked at once on another thread (a packed
/// program can be big to read). `None` while it is being looked at.
pub fn found(ctx: &Context, folder: &Path) -> Option<Found> {
    static SEEN: OnceLock<Mutex<HashMap<PathBuf, Option<Found>>>> = OnceLock::new();
    let seen = SEEN.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = seen.lock().unwrap_or_else(|e| e.into_inner());
    match map.get(folder) {
        Some(f) => f.clone(),
        None => {
            map.insert(folder.to_path_buf(), None);
            let (folder, ctx) = (folder.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                let f = source::look(&local::home(&folder));
                if let Some(seen) = SEEN.get() {
                    seen.lock().unwrap_or_else(|e| e.into_inner()).insert(folder, Some(f));
                }
                ctx.request_repaint();
            });
            None
        }
    }
}

/// Is there a translation of this game, whole or begun, to start over?
pub fn begun(game: u64) -> bool {
    job::started(&work_of(game))
}

/// Start translating `game`, installed in `folder`: carrying on from what
/// is kept, or with `over` from the beginning.
pub fn start(ctx: &Context, game: &Game, folder: PathBuf, over: bool) -> Result<(), String> {
    let mut s = slot();
    if s.as_ref().is_some_and(|r| !finished(&r.progress)) {
        return Err("a translation is already running".into());
    }
    let language = language();
    let copy = copy_of(&folder, &language);
    let work = work_of(game.id);
    if over {
        job::start_over(&work)?;
    }
    let progress = Arc::new(Mutex::new(Progress::default()));
    let cancel = Arc::new(AtomicBool::new(false));
    *s = Some(Run { game: game.id, title: game.title.clone(), copy: copy.clone(), work: work.clone(), progress: progress.clone(), cancel: cancel.clone(), hidden: false });
    drop(s);
    let hooks = Hooks { progress: progress.clone(), cancel, pause: Arc::new(local::any_playing) };
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        // repaint while it runs, so the overlay moves
        let ticking = Arc::new(AtomicBool::new(true));
        {
            let (ticking, ctx) = (ticking.clone(), ctx.clone());
            std::thread::spawn(move || {
                while ticking.load(Ordering::SeqCst) {
                    ctx.request_repaint();
                    std::thread::sleep(Duration::from_millis(400));
                }
            });
        }
        let got = translate(&folder, &copy, &work, &language, &hooks);
        if let Err(e) = got
            && let Ok(mut p) = progress.lock()
            && p.stage != Stage::Cancelled
        {
            p.stage = Stage::Failed;
            p.error = Some(e);
        }
        ticking.store(false, Ordering::SeqCst);
        ctx.request_repaint();
    });
    Ok(())
}

fn translate(folder: &Path, copy: &Path, work: &Path, language: &str, hooks: &Hooks) -> Result<Report, String> {
    let set = |note: &str| {
        if let Ok(mut p) = hooks.progress.lock() {
            p.note = note.to_string();
        }
    };
    set("looking at the game's files");
    // the game may be a folder down, beside a readme
    let folder = &local::home(folder);
    let layout = match source::look(folder) {
        Found::Rpgm(l) => l,
        Found::OlderRpgm => return Err("this is RPG Maker XP, VX or VX Ace: only MV and MZ games can be translated so far".into()),
        Found::Unknown(why) => return Err(format!("this game cannot be opened: {why}")),
    };
    set("starting Ollama");
    let model = model();
    // its own Ollama server, answering several requests side by side; the
    // person's own Ollama when that cannot be (one at a time)
    let (ollama, own, workers) = match Own::start(&model) {
        Ok(started) => {
            let (ollama, own, n) = started;
            (ollama, Some(own), n)
        }
        Err(_) => {
            let ollama = Ollama::new(ADDRESS, &model)?;
            ollama.start_if_needed()?;
            (ollama, None, 1)
        }
    };
    let have = ollama.models()?;
    let named = |m: &String| m == &model || m.strip_suffix(":latest") == Some(model.as_str());
    if !have.iter().any(named) {
        return Err(format!("Ollama does not have the model {model}. Get it with: ollama pull {model}"));
    }
    let settings = Settings { language: language.to_string(), workers, ..Default::default() };
    let got = job::run(folder, &layout, copy, work, &settings, &ollama, &model, hooks);
    // the card is given back to games at once
    ollama.unload();
    drop(own);
    let report = got?;
    // saves from before the game was last uninstalled; if they cannot be
    // moved they stay where they are, for the next run
    let _ = crate::nexus_saves::hand_over(&work.join("saves"), copy);
    let _ = std::fs::write(work.join("report.txt"), report_text(&report));
    Ok(report)
}

/// The report, for a person to read.
fn report_text(r: &Report) -> String {
    let mut s = format!(
        "Translation into {}\nModel: {}\nThe game came as {}.\nThe translated copy: {}\n{}\n\n{} of {} lines translated.\n",
        r.language,
        r.model,
        r.layout,
        r.copy,
        if r.playable { "It can be played." } else { "It cannot be played yet (see below)." },
        r.translated,
        r.lines
    );
    for n in &r.notes {
        s.push_str(&format!("\n- {n}"));
    }
    let kept: Vec<_> = r.review.iter().filter(|x| x.kept_source).collect();
    let look: Vec<_> = r.review.iter().filter(|x| !x.kept_source).collect();
    if !kept.is_empty() {
        s.push_str(&format!("\n\nKept in Japanese ({}): the translation failed a check. Press Translate again to ask for these again, and for those with Japanese left in them; nothing else is redone.\n", kept.len()));
        for x in kept {
            s.push_str(&format!("\n[{}] {}\n  Japanese: {}\n  Tried: {}\n", x.id, x.problem, x.source.replace('\n', " / "), x.translation.replace('\n', " / ")));
        }
    }
    if !look.is_empty() {
        s.push_str(&format!("\n\nTranslated, worth a look ({}):\n", look.len()));
        for x in look {
            s.push_str(&format!("\n[{}] {}\n  Japanese: {}\n  English: {}\n", x.id, x.problem, x.source.replace('\n', " / "), x.translation.replace('\n', " / ")));
        }
    }
    s.push_str("\nTo correct a character (a name, or he/she/they), edit cast.json in this folder, set \"fixed\": true on the entry, and press Translate again: only the scenes they are in are translated again.\n");
    s
}

// ------------------------------------------------------------ a game outside Nexus

/// A game that looks to be running and was not started from Nexus: its
/// program's name, or what Windows says (a full-screen game).
pub fn outside_game() -> Option<String> {
    #[cfg(windows)]
    {
        let mut roots: Vec<String> = Vec::new();
        let games = local::settings().games;
        if !games.trim().is_empty() {
            roots.push(format!("{}\\", games.trim().trim_end_matches(['\\', '/']).to_lowercase()));
        }
        let me = std::env::current_exe().ok().map(|p| p.to_string_lossy().to_lowercase());
        for path in win::programs() {
            let low = path.to_lowercase();
            if Some(&low) == me.as_ref() {
                continue;
            }
            let in_games = roots.iter().any(|r| low.starts_with(r)) || ["\\steamapps\\common\\", "\\epic games\\", "\\gog galaxy\\games\\", "\\xboxgames\\"].iter().any(|d| low.contains(d));
            if in_games {
                let p = Path::new(&path);
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(path.clone());
                let dir = p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                return Some(if dir.is_empty() { name } else { format!("{name} (in {dir})") });
            }
        }
        if win::full_screen_game() {
            return Some("a full-screen game".into());
        }
    }
    None
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows_sys::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};

    /// The full paths of the programs running that this user can see.
    pub fn programs() -> Vec<String> {
        let mut out = Vec::new();
        // SAFETY: a snapshot handle is made, walked with an entry whose
        // size is set as the call asks, and closed; each process opened
        // for querying is given a buffer and its length, then closed.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE || snap.is_null() {
                return out;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snap, &mut e) != 0;
            while more {
                if e.th32ProcessID != 0 {
                    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, e.th32ProcessID);
                    if !h.is_null() {
                        let mut buf = [0u16; 1024];
                        let mut len = buf.len() as u32;
                        if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0 {
                            out.push(String::from_utf16_lossy(&buf[..len as usize]));
                        }
                        CloseHandle(h);
                    }
                }
                more = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
        }
        out
    }

    /// Windows says a full-screen Direct3D program has the screen.
    pub fn full_screen_game() -> bool {
        let mut state = 0;
        // SAFETY: given a place for one integer, which it fills.
        let ok = unsafe { SHQueryUserNotificationState(&mut state) } >= 0;
        ok && state == QUNS_RUNNING_D3D_FULL_SCREEN
    }
}

// ------------------------------------------------------------ the overlay

/// The overlay over the page (`over`) while a translation runs or has just
/// finished; put away, a small pill at the page's foot instead.
pub fn overlay(ui: &mut Ui, t: &Tokens, over: Rect) {
    let ctx = ui.ctx().clone();
    let (game, title, copy, work, p, hidden) = {
        let s = slot();
        let Some(r) = s.as_ref() else { return };
        let p = r.progress.lock().map(|p| p.clone()).unwrap_or_default();
        (r.game, r.title.clone(), r.copy.clone(), r.work.clone(), p, r.hidden)
    };
    // a game stream mode covers is not named, nor are its folders or lines
    let covered = crate::stream::Scope::Nexus.covered(game as u32);
    let title = if covered { "Blurred game".to_string() } else { title };
    let colour = stage_colour(p.stage);
    let share = (p.total > 0).then(|| p.done as f32 / p.total as f32);
    if hidden {
        pill(&ctx, t, over, &p, colour, share);
        return;
    }
    let ended = matches!(p.stage, Stage::Done | Stage::Failed | Stage::Cancelled);
    let mut act = None;
    kit::cover(&ctx, Id::unique("translate-overlay"), over, 520.0, "", |ui| {
        ui.spacing_mut().item_spacing.y = 12.0;
        // the stages, the running one lit in its colour
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (i, s) in [Stage::Context, Stage::Translating, Stage::Writing].into_iter().enumerate() {
                let here = p.stage == s || (s == Stage::Writing && p.stage == Stage::Done);
                let past = order(p.stage) > order(s);
                let c = stage_colour(s);
                let (fill, ink) = if here {
                    (c, Color32::from_rgb(0x10, 0x14, 0x1c))
                } else if past {
                    (c.gamma_multiply(0.25), c)
                } else {
                    (t.card_soft, t.muted)
                };
                let label = format!("{} {}", i + 1, ["Context", "Translate", "Write"][i]);
                let g = kit::text::line(ui.ctx(), &label, 11.5, BOLD, ink, 1.2);
                let (rect, _) = ui.allocate_exact_size(vec2(g.size().x + 20.0, 24.0), Sense::hover());
                ui.painter().rect_filled(rect, 12.0, fill);
                ui.painter().galley(pos2(rect.left() + 10.0, rect.center().y - g.size().y / 2.0), g, ink);
            }
        });
        kit::say(ui, stage_said(p.stage), 18.0, BOLD, colour);
        kit::say(ui, &title, 13.0, SEMIBOLD, t.text_soft);
        if !ended {
            bar(ui, t, colour, share);
            let mut line = if covered { format!("{} of {}", p.done, p.total) } else if p.total > 0 { format!("{} of {} \u{b7} {}", p.done, p.total, p.note) } else { p.note.clone() };
            if p.paused {
                line = "Paused while a game is being played: it carries on when the game closes".into();
            }
            crate::keys::wrapped(ui, &line, 12.5, if p.paused { colour } else { t.text_soft });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if ui.add(Button::new("Hide")).on_hover_text("Put this away: a small bar at the foot shows how it goes").clicked() {
                    act = Some(Act::Hide);
                }
                if ui.add(Button::new("Stop").danger()).on_hover_text("Stop: what is done is kept, and Translate carries on from it").clicked() {
                    act = Some(Act::Stop);
                }
            });
        } else {
            match (&p.report, &p.error) {
                (Some(r), _) => {
                    let kept = r.review.iter().filter(|x| x.kept_source).count();
                    let look = r.review.len() - kept;
                    crate::keys::wrapped(ui, &format!("{} of {} lines translated. {kept} kept in Japanese, {look} worth a look.", r.translated, r.lines), 13.0, t.text);
                    if !covered {
                        crate::keys::wrapped(ui, &format!("The translated copy: {}", r.copy), 12.5, t.text_soft);
                    }
                    if !r.playable {
                        crate::keys::wrapped(ui, "This game is packed with Enigma Virtual Box: the copy holds its translated files, but cannot be played yet.", 12.5, t.danger);
                    }
                }
                (None, Some(_)) if covered => crate::keys::wrapped(ui, "It went wrong: turn stream mode off to read why.", 13.0, t.danger),
                (None, Some(e)) => crate::keys::wrapped(ui, e, 13.0, t.danger),
                _ => crate::keys::wrapped(ui, &p.note, 13.0, t.text_soft),
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if ui.add(Button::new("Close").primary()).clicked() {
                    act = Some(Act::Close);
                }
                if copy.is_dir() && ui.add(Button::new("Open the copy's folder")).clicked() {
                    act = Some(Act::Open(copy.clone()));
                }
                if work.join("report.txt").is_file() && ui.add(Button::new("Open the report")).clicked() {
                    act = Some(Act::Open(work.join("report.txt")));
                }
            });
        }
    });
    match act {
        Some(Act::Hide) => set_hidden(true),
        Some(Act::Stop) => {
            if let Some(r) = slot().as_ref() {
                r.cancel.store(true, Ordering::SeqCst);
            }
        }
        Some(Act::Close) => *slot() = None,
        Some(Act::Open(path)) => {
            ctx.open_url(egui::OpenUrl::new_tab(format!("file:///{}", path.to_string_lossy().replace('\\', "/"))));
        }
        None => {}
    }
}

enum Act {
    Hide,
    Stop,
    Close,
    Open(PathBuf),
}

fn order(s: Stage) -> u8 {
    match s {
        Stage::Reading => 0,
        Stage::Context => 1,
        Stage::Translating => 2,
        Stage::Writing => 3,
        Stage::Done => 4,
        Stage::Failed | Stage::Cancelled => 0,
    }
}

fn set_hidden(h: bool) {
    if let Some(r) = slot().as_mut() {
        r.hidden = h;
    }
}

/// How a game's translation stands while it runs put away (the overlay
/// hidden): the stage's colour and how far it is (`None`: not known yet),
/// for the game's card to fill with. `None` when it is not being
/// translated, or the overlay shows.
pub fn card_progress(game: u64) -> Option<(Color32, Option<f32>)> {
    let s = slot();
    let r = s.as_ref().filter(|r| r.game == game && r.hidden)?;
    let p = r.progress.lock().ok()?;
    if matches!(p.stage, Stage::Done | Stage::Failed | Stage::Cancelled) {
        return None;
    }
    Some((stage_colour(p.stage), (p.total > 0).then(|| (p.done as f32 / p.total as f32).clamp(0.0, 1.0))))
}

/// A bar in the stage's colour; `None` slides (work of unknown length).
/// The fill is round at both ends like the track, at the track's ends too.
fn bar(ui: &mut Ui, t: &Tokens, colour: Color32, share: Option<f32>) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 4.0, t.card_soft);
    let fill = match share {
        Some(s) => {
            let s = kit::paint::transition(ui.ctx(), resp.id.with("share"), s.clamp(0.0, 1.0), 0.4, kit::paint::EASE);
            Rect::from_min_size(rect.min, vec2(rect.width() * s, rect.height()))
        }
        None => {
            let phase = (ui.input(|i| i.time) / 1.4).fract() as f32;
            let w = rect.width() * 0.3;
            ui.ctx().request_repaint();
            Rect::from_min_size(pos2(rect.left() - w + (rect.width() + w) * phase, rect.top()), vec2(w, rect.height()))
        }
    };
    // kept inside the track, so an end at the track's end is the track's
    // round end and not a cut; narrower than it is tall, it is a smaller
    // round, never a sliver poking out of the corner
    let fill = fill.intersect(rect);
    if fill.width() > 0.5 {
        let h = fill.width().min(rect.height());
        let fill = Rect::from_min_max(pos2(fill.left(), rect.center().y - h / 2.0), pos2(fill.right(), rect.center().y + h / 2.0));
        painter.rect_filled(fill, h / 2.0, colour);
    }
}

/// The put-away overlay: a small pill at the foot of the page, in the
/// stage's colour; pressed, the overlay comes back.
fn pill(ctx: &Context, t: &Tokens, over: Rect, p: &Progress, colour: Color32, share: Option<f32>) {
    let label = match (p.stage, share) {
        (Stage::Context | Stage::Translating, Some(s)) => format!("{} {:.0}%", stage_said(p.stage), s * 100.0),
        _ => stage_said(p.stage).to_string(),
    };
    let label = if p.paused { format!("{label} \u{b7} paused") } else { label };
    let g = kit::text::line(ctx, &label, 12.5, SEMIBOLD, t.text, 1.2);
    let size = vec2(g.size().x + 32.0, 34.0);
    let at = pos2(over.right() - 20.0 - size.x, over.bottom() - 20.0 - size.y);
    egui::Area::new(Id::unique("translate-pill")).order(egui::Order::Foreground).fixed_pos(at).show(ctx, |ui| {
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let painter = ui.painter();
        kit::paint::shadow(painter, rect, 17.0, t.shadow_pop);
        painter.rect_filled(rect, 17.0, t.card);
        painter.rect_stroke(rect, 17.0, egui::Stroke::new(1.5, colour), egui::StrokeKind::Inside);
        painter.galley(pos2(rect.left() + 16.0, rect.center().y - g.size().y / 2.0), g, t.text);
        if let Some(s) = share {
            let foot = Rect::from_min_size(pos2(rect.left() + 14.0, rect.bottom() - 4.0), vec2((rect.width() - 28.0) * s.clamp(0.0, 1.0), 2.0));
            painter.rect_filled(foot, 1.0, colour);
        }
        if resp.on_hover_text("Show the translation").clicked() {
            set_hidden(false);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_sits_beside_the_game() {
        let f = Path::new("D:\\Games\\Some Game");
        assert_eq!(copy_of(f, "English"), Path::new("D:\\Games\\Some Game (English)"));
    }

    #[test]
    fn each_stage_has_its_own_colour() {
        let c = [Stage::Context, Stage::Translating, Stage::Writing].map(stage_colour);
        assert!(c[0] != c[1] && c[1] != c[2] && c[0] != c[2]);
    }
}
