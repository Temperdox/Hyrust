//! One translation of one game: read, understand, translate, write.
//!
//! 1. **Read** the game's text with its places ([`crate::rpgm`]).
//! 2. **Context pass**, scene by scene: who speaks each line, to whom,
//!    about whom, with the evidence, and the characters met (aliases,
//!    an English name, pronouns only on evidence, explicit apart from
//!    guessed). The scenes' findings are merged into one cast index,
//!    each fact keeping the scene it was first seen in, so a later scene
//!    can inform an earlier line without giving away what the player
//!    has not learned yet. Names get one English form (the glossary).
//!    A scene that is an exact copy of another is read once; small scenes
//!    of one file share a request.
//! 3. **Translation pass**, the database first (its names are then fixed
//!    terms), then scene by scene in batches: each batch gets its scene's
//!    summary, the cast entries and terms its lines have to do with, the
//!    lines before it on the same branch (never another branch's) and
//!    each line's hints. The answer is JSON keyed by line. Lines that
//!    repeat another in the same circumstances share its translation.
//! 4. **Check** each line (control codes kept, choices one line, nothing
//!    empty) and **write** the copy; a line that fails keeps its
//!    Japanese and goes in the report. The model is never given a code:
//!    see [`crate::codes`].
//!
//! Everything asked is cached in the work folder (`context.json`,
//! `translations.json`), so a stopped run picks up where it was, and a
//! corrected cast entry (`cast.json`, an entry marked `"fixed": true`
//! is never changed by the model) changes the key of only the scenes
//! that character is in, which are then translated again.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::codes;
use crate::rpgm::{self, Kind, Unit};
use crate::source::{self, Layout};

/// What answers the questions: Ollama, or a stand-in in tests.
pub trait Model: Send + Sync {
    /// `most` is the longest answer wanted, in tokens: one that runs on is
    /// cut there rather than keeping the card busy.
    fn ask(&self, system: &str, user: &str, schema: &Value, most: u32) -> Result<Value, String>;
}

impl Model for crate::ollama::Ollama {
    fn ask(&self, system: &str, user: &str, schema: &Value, most: u32) -> Result<Value, String> {
        crate::ollama::Ollama::ask(self, system, user, schema, most)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    #[default]
    Reading,
    /// The context pass.
    Context,
    /// The translation pass.
    Translating,
    /// Making the copy and writing the text into it.
    Writing,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub stage: Stage,
    pub done: u64,
    pub total: u64,
    /// What it is on, said short.
    pub note: String,
    /// Waiting while a game is played.
    pub paused: bool,
    pub error: Option<String>,
    pub report: Option<Report>,
}

/// What the job is given to watch.
#[derive(Clone)]
pub struct Hooks {
    pub progress: Arc<Mutex<Progress>>,
    pub cancel: Arc<AtomicBool>,
    /// True while it should wait (a game is being played).
    pub pause: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl Hooks {
    fn set(&self, f: impl FnOnce(&mut Progress)) {
        if let Ok(mut p) = self.progress.lock() {
            f(&mut p);
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Wait while paused; false once cancelled.
    fn go_on(&self) -> bool {
        let mut waited = false;
        while (self.pause)() && !self.cancelled() {
            if !waited {
                self.set(|p| p.paused = true);
                waited = true;
            }
            std::thread::sleep(Duration::from_millis(800));
        }
        if waited {
            self.set(|p| p.paused = false);
        }
        !self.cancelled()
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    /// The language to translate into, in English ("English").
    pub language: String,
    pub window: rpgm::Window,
    /// How many scenes are worked on at once (as many requests as the
    /// model's server is set to take side by side).
    pub workers: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self { language: "English".into(), window: rpgm::Window::default(), workers: 1 }
    }
}

/// A line to look at again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Review {
    pub id: String,
    pub kind: Kind,
    pub source: String,
    /// What the model gave, when there was something.
    pub translation: String,
    pub problem: String,
    /// Kept in Japanese (it failed a check), rather than only noted.
    pub kept_source: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub copy: String,
    pub layout: String,
    pub playable: bool,
    pub language: String,
    pub model: String,
    pub lines: u64,
    pub translated: u64,
    pub review: Vec<Review>,
    /// Japanese strings in scripts and plugin commands, left alone.
    pub untouched: u64,
    pub notes: Vec<String>,
    pub made_ms: u64,
}

// ------------------------------------------------------------ the caches

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CastEntry {
    /// The name as the game writes it.
    pub name: String,
    #[serde(default)]
    pub english: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    /// he, she, they, or unknown.
    #[serde(default)]
    pub pronouns: String,
    #[serde(default)]
    pub evidence: String,
    /// The pronouns are stated, not guessed.
    #[serde(default)]
    pub explicit: bool,
    /// The scene (by order) where the player first meets them, and where
    /// the pronouns' evidence is.
    #[serde(default)]
    pub first_scene: u32,
    #[serde(default)]
    pub evidence_scene: u32,
    /// Set by a person: the model never changes it.
    #[serde(default)]
    pub fixed: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SceneContext {
    hash: String,
    summary: String,
    /// line id: (speaker, addressee, about)
    lines: BTreeMap<String, (String, String, String)>,
    characters: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ContextCache {
    scenes: BTreeMap<String, SceneContext>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Done {
    key: String,
    text: String,
    #[serde(default)]
    problem: String,
    #[serde(default)]
    kept_source: bool,
}

impl Done {
    /// The model gave nothing usable here: the line kept its Japanese, or
    /// came back with Japanese still in it.
    fn worth_asking_again(&self) -> bool {
        self.kept_source || self.problem == JAPANESE_LEFT
    }
}

fn hash(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0]);
    }
    h.finalize().iter().take(12).map(|b| format!("{b:02x}")).collect()
}

fn load<T: for<'a> Deserialize<'a> + Default>(path: &Path) -> T {
    fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Written whole or not at all.
fn save<T: Serialize>(path: &Path, v: &T) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

// ------------------------------------------------------------ reading

/// The data files in the order the scenes are numbered: system and the
/// database first (their names are wanted before the dialogue), then the
/// maps, common events and battles.
fn file_order(name: &str) -> (u8, String) {
    let n = name.to_ascii_lowercase();
    let rank = match n.as_str() {
        "system.json" => 0,
        "actors.json" => 1,
        "classes.json" | "skills.json" | "items.json" | "weapons.json" | "armors.json" | "enemies.json" | "states.json" => 2,
        "commonevents.json" => 4,
        "troops.json" => 5,
        _ => 3,
    };
    (rank, n)
}

/// A scene's name and its lines, in order.
pub type Scene = (String, Vec<Unit>);

/// The game's Japanese text, by scene in order, and how many Japanese
/// strings in scripts were left alone.
pub fn read(folder: &Path, layout: &Layout) -> Result<(Vec<Scene>, u64), String> {
    let files = source::data_files(folder, layout)?;
    let mut names: Vec<&String> = files.keys().collect();
    names.sort_by_key(|n| file_order(n));
    let mut scenes: Vec<Scene> = Vec::new();
    let mut untouched = 0u64;
    let mut all = Vec::new();
    for name in names {
        // a byte-order mark is allowed before the JSON
        let bytes = &files[name];
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        let json: Value = serde_json::from_slice(bytes).map_err(|e| format!("{name}: {e}"))?;
        untouched += rpgm::untouched_count(&json) as u64;
        for u in rpgm::units_of(name, &json) {
            all.push(u.clone());
            if !rpgm::japanese(&u.source) {
                continue;
            }
            match scenes.last_mut() {
                Some((s, list)) if *s == u.scene => list.push(u),
                _ => scenes.push((u.scene.clone(), vec![u])),
            }
        }
    }
    if rpgm::japanese_share(&all) < 0.05 {
        return Err("this game's text is not in Japanese".into());
    }
    Ok((scenes, untouched))
}

fn is_dialogue(units: &[Unit]) -> bool {
    units.iter().any(|u| matches!(u.kind, Kind::Message | Kind::Choice | Kind::Scroll))
}

// ------------------------------------------------------------ context

const CONTEXT_SYSTEM: &str = "You help translate a Japanese RPG Maker game. You do not translate. You read one scene, or a few of one place, and say, for each line, who most likely speaks it, who it is said to, and who or what it is about: a name or a few words each, never a sentence. Use the speaker names, the face portraits (only a clue: games reuse portraits) and the lines around it. When it is not clear, say \"unclear\" rather than guess. List every character who appears or is mentioned: the name as the game writes it, other names used for them, and an English form of the name: Japanese names in Hepburn without long-vowel marks (ハルカ is Haruka, コウタ is Kouta, ユウキ is Yuuki; never add or drop letters), titles and roles translated (村長 is Village Chief). Give pronouns only on evidence, with the evidence in a few words; otherwise \"unknown\". Mark explicit true only when the text says it outright (彼女 or 彼, 娘, 息子, 姉, 兄, a stated fact); a name, a way of speaking or a portrait is a guess: explicit false. Narration has the speaker \"narration\" and nobody addressed. Then sum each scene up in one or two sentences of English.";

fn context_schema(lines: usize, scenes: usize) -> Value {
    json!({
        "type": "object",
        "properties": {
            // every line has to have its row: without the least number a
            // small model sometimes stops after three
            "lines": { "type": "array", "items": { "type": "object", "properties": {
                "id": { "type": "string", "maxLength": 8 }, "speaker": { "type": "string", "maxLength": 40 }, "addressee": { "type": "string", "maxLength": 40 }, "about": { "type": "string", "maxLength": 60 }
            }, "required": ["id", "speaker", "addressee", "about"] }, "minItems": lines, "maxItems": lines },
            "characters": { "type": "array", "items": { "type": "object", "properties": {
                "name": { "type": "string", "maxLength": 40 }, "english": { "type": "string", "maxLength": 40 },
                "aliases": { "type": "array", "items": { "type": "string", "maxLength": 40 }, "maxItems": 8 },
                "pronouns": { "type": "string", "enum": ["he", "she", "they", "unknown"] },
                "evidence": { "type": "string", "maxLength": 160 }, "explicit": { "type": "boolean" }
            }, "required": ["name", "english", "aliases", "pronouns", "evidence", "explicit"] }, "maxItems": 24 },
            "summaries": { "type": "array", "items": { "type": "object", "properties": {
                "scene": { "type": "string", "maxLength": 8 }, "summary": { "type": "string", "maxLength": 300 }
            }, "required": ["scene", "summary"] }, "minItems": scenes, "maxItems": scenes }
        },
        "required": ["lines", "characters", "summaries"]
    })
}

fn line_json(short: &str, u: &Unit) -> Value {
    let mut v = json!({ "id": short, "kind": u.kind, "text": u.source });
    if !u.speaker.is_empty() {
        v["speaker_name"] = json!(u.speaker);
    }
    if !u.face.is_empty() {
        v["face"] = json!(u.face);
    }
    if !u.route.is_empty() {
        v["branch"] = json!(u.route.join(" > "));
    }
    v
}

fn merge_cast(cast: &mut BTreeMap<String, CastEntry>, found: &Value, scene: u32) {
    for c in found["characters"].as_array().into_iter().flatten() {
        let name = c["name"].as_str().unwrap_or("").trim().to_string();
        // a pronoun or a family word is not a character of its own
        const NOT_NAMES: [&str; 25] = ["narration", "ナレーション", "none", "彼女", "彼", "私", "僕", "俺", "あなた", "君", "お前", "あたし", "わたし", "ぼく", "おれ", "彼ら", "みんな", "父", "母", "親父", "お父さん", "お母さん", "兄", "姉", "unclear"];
        if name.is_empty() || NOT_NAMES.contains(&name.as_str()) || name.eq_ignore_ascii_case("unknown") || name.eq_ignore_ascii_case("player") {
            continue;
        }
        let e = cast.entry(name.clone()).or_insert_with(|| CastEntry { name: name.clone(), first_scene: scene, ..Default::default() });
        if e.fixed {
            continue;
        }
        e.first_scene = e.first_scene.min(scene);
        if e.english.is_empty() {
            e.english = c["english"].as_str().unwrap_or("").trim().to_string();
        }
        for a in c["aliases"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if !a.trim().is_empty() && !e.aliases.iter().any(|x| x == a) && a != name {
                e.aliases.push(a.trim().to_string());
            }
        }
        let pronouns = c["pronouns"].as_str().unwrap_or("unknown");
        let explicit = c["explicit"].as_bool().unwrap_or(false);
        // a stated fact beats a guess; the first of each kind is kept
        let better = pronouns != "unknown" && (e.pronouns.is_empty() || e.pronouns == "unknown" || (explicit && !e.explicit));
        if better {
            e.pronouns = pronouns.to_string();
            e.explicit = explicit;
            e.evidence = c["evidence"].as_str().unwrap_or("").to_string();
            e.evidence_scene = scene;
        }
        if e.pronouns.is_empty() {
            e.pronouns = "unknown".into();
        }
    }
}

// ------------------------------------------------------------ translation

fn translate_system(language: &str) -> String {
    format!(
        "You are a professional game localiser translating a Japanese RPG Maker game into {language} for a player. \
Translate each line naturally, in the voice of its speaker, as it would read in a well-localised game. Rules:\n\
1. A line may hold markers such as {{1}} and {{2}}: each stands for something the game puts in or does at that place, and the line's \"markers\" says what. Write every marker of a line exactly once, where it belongs in your sentence: one that stands for a name or a number goes where that word goes, and markers around a word stay around its translation. Never add a marker, and never write a backslash.\n\
2. Use the glossary's form for every name it has. Other Japanese names: Hepburn without long-vowel marks.\n\
3. Messages: write running text; line breaks are redone to fit the window. Choices and names: short, one line, no line break.\n\
4. Use the hints (speaker, who is addressed, who it is about) and the cast to choose pronouns and names. When it is still unclear who is meant, write natural {language} that keeps it unclear rather than guessing (\"Did they go home already?\" or the person's name, not an invented \"he\" or \"she\").\n\
5. A cast fact marked later_in_story is not yet known to the player at this point: do not give it away.\n\
6. Keep the tone, politeness and humour; do not add, drop or explain content.\n\
Return every id you were given exactly once."
    )
}

fn translate_schema(lines: usize) -> Value {
    json!({
        "type": "object",
        "properties": { "translations": { "type": "array", "items": { "type": "object", "properties": {
            "id": { "type": "string", "maxLength": 8 }, "text": { "type": "string", "maxLength": 1200 }
        }, "required": ["id", "text"] }, "maxItems": lines } },
        "required": ["translations"]
    })
}

/// The check of a model's answer for a line (its codes are markers
/// there): Err keeps the Japanese; Ok is the line as it is written into
/// the game, its codes back in it, and anything to note.
pub fn check(u: &Unit, answer: &str) -> Result<(String, Option<String>), String> {
    let (text, note) = codes::mask(&u.source).restore(answer)?;
    if matches!(u.kind, Kind::Choice | Kind::Name | Kind::Term) && answer.trim().contains('\n') {
        return Err("a line break where one line is needed".into());
    }
    // a name box's name is put in when the copy is written, and what a
    // code holds is not the model's to translate
    let note = if rpgm::japanese(&codes::plain(&text)) {
        Some(JAPANESE_LEFT.into())
    } else if u.kind == Kind::Choice && rpgm::shown_width(&text) > 30 {
        Some("a long choice: it may not fit".into())
    } else if u.kind == Kind::Name && rpgm::shown_width(&text) > 24 {
        Some("a long name: it may not fit in menus".into())
    } else {
        note
    };
    Ok((text, note))
}

/// [`check`] for a translation kept from an earlier run, which may be
/// written with the codes themselves.
fn check_kept(u: &Unit, text: &str) -> Result<(String, Option<String>), String> {
    check(u, &codes::mask(&u.source).from_raw(text)?)
}

/// The note on a translation that still has Japanese in it.
const JAPANESE_LEFT: &str = "Japanese left in the translation";

const BATCH: usize = 24;
/// The most Japanese in a batch, in characters: with the question around
/// it and the answer, it fits what one request may hold.
const BATCH_CHARS: usize = 1100;
/// The most lines and characters in one request of the context pass.
const CONTEXT_PART: usize = 40;
const CONTEXT_CHARS: usize = 1600;
const BEFORE: usize = 8;

/// Translate the game in `folder` into a copy at `copy`, keeping work in
/// `work`. Gives the report (also kept as `report.json` in `work`).
#[allow(clippy::too_many_arguments)]
pub fn run(folder: &Path, layout: &Layout, copy: &Path, work: &Path, settings: &Settings, model: &dyn Model, model_name: &str, hooks: &Hooks) -> Result<Report, String> {
    fs::create_dir_all(work).map_err(|e| e.to_string())?;
    hooks.set(|p| (p.stage, p.note) = (Stage::Reading, "reading the game's text".into()));
    let (scenes, untouched) = read(folder, layout)?;
    let lines: u64 = scenes.iter().map(|(_, u)| u.len() as u64).sum();

    // -------- the context pass
    let ctx_path = work.join("context.json");
    let cast_path = work.join("cast.json");
    let mut ctx: ContextCache = load(&ctx_path);
    let cast: BTreeMap<String, CastEntry> = load(&cast_path);
    let dialogue: Vec<(u32, &String, &Vec<Unit>)> = scenes.iter().enumerate().filter(|(_, (_, u))| is_dialogue(u)).map(|(i, (s, u))| (i as u32, s, u)).collect();
    hooks.set(|p| (p.stage, p.done, p.total, p.note) = (Stage::Context, 0, dialogue.len() as u64, "understanding the story".into()));
    // exact copies of a scene are read once (games repeat whole events), and
    // small scenes of one place go in one request; the requests are worked
    // on side by side, each with the cast as those finished so far left it
    let mut copies: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut first_of: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let read_before = |ctx: &ContextCache, n: usize| ctx.scenes.get(dialogue[n].1).is_some_and(|c| c.hash == sources_hash(dialogue[n].2));
    for (n, (_, _, units)) in dialogue.iter().enumerate() {
        copies.entry(*first_of.entry(scene_key(units)).or_insert(n)).or_default().push(n);
    }
    let mut wanted = Vec::new();
    for (first, all) in &copies {
        match all.iter().copied().find(|&n| read_before(&ctx, n)) {
            Some(from) => {
                let sc = ctx.scenes[dialogue[from].1].clone();
                for &n in all {
                    if !read_before(&ctx, n) {
                        ctx.scenes.insert(dialogue[n].1.clone(), context_copy(&sc, dialogue[from].2, dialogue[n].2));
                    }
                }
            }
            None => wanted.push(*first),
        }
    }
    let waiting: usize = wanted.iter().map(|n| copies[n].len()).sum();
    let finished = AtomicU64::new((dialogue.len() - waiting) as u64);
    hooks.set(|p| p.done = finished.load(Ordering::SeqCst));
    let jobs: Vec<Mutex<Option<ContextJob>>> = context_jobs(&dialogue, &wanted).into_iter().map(|j| Mutex::new(Some(j))).collect();
    let shared = Mutex::new((ctx, cast, Every::new()));
    let stop = Stopper::default();
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..settings.workers.max(1) {
            s.spawn(|| {
                while !stop.stopped() {
                    let Some(job) = jobs.get(next.fetch_add(1, Ordering::SeqCst)).and_then(|j| lock(j).take()) else { break };
                    hooks.set(|p| p.note = format!("understanding {}", dialogue[job.scenes[0]].1));
                    match context_job(model, job, &dialogue, &shared, hooks) {
                        Ok(found) => {
                            let mut g = lock(&shared);
                            for (from, sc) in found {
                                let all = &copies[&from];
                                for &n in all {
                                    g.0.scenes.insert(dialogue[n].1.clone(), context_copy(&sc, dialogue[from].2, dialogue[n].2));
                                }
                                let n = finished.fetch_add(all.len() as u64, Ordering::SeqCst) + all.len() as u64;
                                hooks.set(|p| p.done = n);
                            }
                            if g.2.due()
                                && let Err(e) = save(&ctx_path, &g.0).and_then(|_| save(&cast_path, &g.1))
                            {
                                stop.fail(e);
                            }
                        }
                        Err(Halt::Cancelled) => stop.cancel(),
                        Err(Halt::Failed(e)) => stop.fail(e),
                    }
                }
            });
        }
    });
    let (ctx, mut cast, _) = shared.into_inner().unwrap_or_else(|e| e.into_inner());
    save(&ctx_path, &ctx)?;
    save(&cast_path, &cast)?;
    match stop.halt() {
        Ok(()) => {}
        Err(Halt::Cancelled) => return cancelled(hooks),
        Err(Halt::Failed(e)) => return Err(e),
    }
    // the speakers the engine names are cast too, so their names are kept alike
    for (_, units) in &scenes {
        for u in units {
            if !u.speaker.is_empty() && rpgm::japanese(&u.speaker) && !cast.contains_key(&u.speaker) {
                cast.insert(u.speaker.clone(), CastEntry { name: u.speaker.clone(), pronouns: "unknown".into(), ..Default::default() });
            }
        }
    }
    save(&cast_path, &cast)?;

    // -------- the speakers' names (MZ's name box): once each, the cast's
    // English when it has one
    let done_path = work.join("translations.json");
    let mut done: BTreeMap<String, Done> = load(&done_path);
    let mut speakers: BTreeMap<String, String> = BTreeMap::new();
    // the names the engine's own name box shows, and those a message
    // plugin's name box code shows (`\N<name>`): the second kind are kept
    // out of the cast, which what is translated already was made with
    let engine: BTreeSet<String> = scenes.iter().flat_map(|(_, u)| u.iter()).map(|u| u.speaker.clone()).filter(|s| rpgm::japanese(s)).collect();
    let tagged: BTreeSet<String> = scenes.iter().flat_map(|(_, u)| u.iter()).flat_map(|u| rpgm::tag_names(&u.source)).filter(|s| rpgm::japanese(s)).collect();
    let names: BTreeSet<&String> = engine.iter().chain(&tagged).collect();
    let mut ask_names = Vec::new();
    for name in names {
        let english = cast.get(name).map(|c| c.english.clone()).unwrap_or_default();
        let key = hash(&[name, &settings.language, &english]);
        match done.get(&format!("speaker|{name}")) {
            Some(d) if d.key == key => {
                speakers.insert(name.clone(), d.text.clone());
            }
            _ if !english.is_empty() && !rpgm::japanese(&english) => {
                done.insert(format!("speaker|{name}"), Done { key, text: english.clone(), problem: String::new(), kept_source: false });
                speakers.insert(name.clone(), english);
            }
            _ => ask_names.push((name.clone(), key)),
        }
    }
    for part in ask_names.chunks(BATCH) {
        if !hooks.go_on() {
            return cancelled(hooks);
        }
        hooks.set(|p| (p.stage, p.note) = (Stage::Translating, "translating the speakers' names".into()));
        let lines: Vec<Value> = part.iter().enumerate().map(|(i, (n, _))| json!({ "id": format!("L{}", i + 1), "kind": "name", "text": n, "note": "a speaker's name shown in the name box" })).collect();
        let user = json!({ "scene": "the speakers' names", "glossary": glossary_all(&cast), "lines": lines }).to_string();
        let chars: usize = part.iter().map(|(n, _)| n.chars().count()).sum();
        let got = match ask_translations(model, &translate_system(&settings.language), &user, part.len(), chars) {
            Ok(got) => got,
            // the lines' own translations name them then
            Err(e) if crate::ollama::broken(&e) => continue,
            Err(e) => return Err(e),
        };
        for (i, (name, key)) in part.iter().enumerate() {
            let text = got.get(&format!("L{}", i + 1)).map(|t| t.trim().to_string()).unwrap_or_default();
            if !text.is_empty() && !text.contains('\n') && rpgm::codes(&text) == rpgm::codes(name) {
                done.insert(format!("speaker|{name}"), Done { key: key.clone(), text: text.clone(), problem: String::new(), kept_source: false });
                speakers.insert(name.clone(), text);
            }
        }
        save(&done_path, &done)?;
    }
    // the names in the glossary too, so lines use the same form
    for (name, english) in speakers.iter().filter(|(n, _)| engine.contains(*n)) {
        let c = cast.entry(name.clone()).or_insert_with(|| CastEntry { name: name.clone(), pronouns: "unknown".into(), ..Default::default() });
        if c.english.is_empty() {
            c.english = english.clone();
        }
    }
    save(&cast_path, &cast)?;

    // -------- the translation pass
    hooks.set(|p| (p.stage, p.done, p.total, p.note) = (Stage::Translating, 0, lines, "translating".into()));
    let forms = one_form(&cast);
    let prepared: Vec<Prepared> = scenes.iter().enumerate().map(|(n, (scene, units))| Prepared::new(scene, units, n as u32, &cast, &forms, &ctx)).collect();
    let groups = groups(&scenes, &prepared, &cast);
    let repeats = lines - groups.len() as u64;
    let pass = Pass { model, settings, hooks, cast: &cast, scenes: &scenes, prepared: &prepared, groups: &groups, done_path: &done_path, done: Mutex::new((done, 0, Every::new())) };
    // the database first: its names are fixed terms for the dialogue
    let (talk, database): (Asked, Asked) = pass.settle().into_iter().partition(|(n, _)| is_dialogue(&scenes[*n].1));
    let mut went = pass.run(&database, &BTreeMap::new());
    if went.is_ok() {
        let mut terms = terms(&scenes, &lock(&pass.done).0);
        // a name box's name is written the same way in what is said
        terms.extend(tagged.iter().filter_map(|n| Some((n.clone(), speakers.get(n)?.clone()))));
        went = pass.run(&talk, &terms);
    }
    let (done, _, _) = pass.done.into_inner().unwrap_or_else(|e| e.into_inner());
    save(&done_path, &done)?;
    match went {
        Ok(()) => {}
        Err(Halt::Cancelled) => return cancelled(hooks),
        Err(Halt::Failed(e)) => return Err(e),
    }

    // -------- the copy, and the text written into it
    if !hooks.go_on() {
        return cancelled(hooks);
    }
    hooks.set(|p| (p.stage, p.done, p.total, p.note) = (Stage::Writing, 0, 0, "making the copy".into()));
    if !copy.exists() {
        let h = hooks.clone();
        source::make_copy(folder, layout, copy, &mut |d, t| h.set(|p| (p.done, p.total) = (d, t)), &|| h.cancelled())?;
    }
    hooks.set(|p| p.note = "writing the translation".into());
    let sources: BTreeMap<&String, &String> = scenes.iter().flat_map(|(_, u)| u.iter()).map(|u| (&u.id, &u.source)).collect();
    let ok: BTreeMap<String, String> = done
        .iter()
        .filter(|(_, d)| !d.kept_source)
        .map(|(id, d)| (id.clone(), sources.get(id).map_or_else(|| d.text.clone(), |s| rpgm::with_names(s, &codes::tidy(&d.text), &speakers))))
        .collect();
    let files = source::data_files(folder, layout)?;
    let out_dir = source::copy_data_dir(copy, layout);
    fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let mut wrote = Vec::new();
    for (name, bytes) in &files {
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        let mut json: Value = serde_json::from_slice(bytes).map_err(|e| format!("{name}: {e}"))?;
        wrote.extend(rpgm::write_back(name, &mut json, &ok, settings.window));
        rpgm::rename_speakers(&mut json, &speakers);
        fs::write(out_dir.join(name), serde_json::to_vec(&json).map_err(|e| e.to_string())?).map_err(|e| format!("{name}: {e}"))?;
    }

    // -------- the report
    let units: BTreeMap<&String, &Unit> = scenes.iter().flat_map(|(_, u)| u.iter()).map(|u| (&u.id, u)).collect();
    let mut review: Vec<Review> = done
        .iter()
        .filter(|(id, d)| units.contains_key(*id) && !d.problem.is_empty())
        .map(|(id, d)| Review { id: id.clone(), kind: units[id].kind, source: units[id].source.clone(), translation: d.text.clone(), problem: d.problem.clone(), kept_source: d.kept_source })
        .collect();
    for (id, w) in wrote {
        if let rpgm::Wrote::MoreWindows(a, b) = w
            && let Some(u) = units.get(&id)
        {
            review.push(Review { id: id.clone(), kind: u.kind, source: u.source.clone(), translation: ok.get(&id).cloned().unwrap_or_default(), problem: format!("needed {b} message windows where the original used {a}"), kept_source: false });
        }
    }
    review.sort_by(|a, b| b.kept_source.cmp(&a.kept_source).then(a.id.cmp(&b.id)));
    let mut notes = Vec::new();
    if !layout.playable() {
        notes.push("The game is packed with Enigma Virtual Box: its text is translated and unpacked into the copy, but the copy cannot be played yet (its program would still show the packed, untranslated files).".into());
    }
    if repeats > 0 {
        notes.push(format!("{repeats} lines repeat another in the same circumstances and share its translation."));
    }
    // the codes not known by name: kept as they were, and said
    let mut strange: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for u in units.values() {
        let found: BTreeMap<String, bool> = codes::unknown(&u.source).into_iter().fold(BTreeMap::new(), |mut m, (name, japanese)| {
            *m.entry(name).or_default() |= japanese;
            m
        });
        for (name, japanese) in found {
            let n = strange.entry(name).or_default();
            (n.0, n.1) = (n.0 + 1, n.1 + japanese as u64);
        }
    }
    if !strange.is_empty() {
        let mut most: Vec<(&String, &(u64, u64))> = strange.iter().collect();
        most.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(b.0)));
        let said: Vec<String> = most.iter().take(8).map(|(name, (lines, japanese))| if *japanese > 0 { format!("{name} in {lines} lines ({japanese} holding Japanese, which is not translated)") } else { format!("{name} in {lines} lines") }).collect();
        notes.push(format!("The text uses {} control codes that are not known by name; each was kept exactly as it was: {}{}.", strange.len(), said.join(", "), if strange.len() > 8 { ", and others" } else { "" }));
    }
    if untouched > 0 {
        notes.push(format!("{untouched} Japanese strings in scripts and plugin commands were left alone: they can be game logic as well as text."));
    }
    notes.push("Text drawn into pictures, and text kept by plugins in their own files, is not translated.".into());
    let report = Report {
        copy: copy.display().to_string(),
        layout: layout.said().into(),
        playable: layout.playable(),
        language: settings.language.clone(),
        model: model_name.to_string(),
        lines,
        translated: units.keys().filter(|id| ok.contains_key(**id)).count() as u64,
        review,
        untouched,
        notes,
        made_ms: now_ms(),
    };
    save(&work.join("report.json"), &report)?;
    hooks.set(|p| (p.stage, p.note, p.report) = (Stage::Done, "done".into(), Some(report.clone())));
    Ok(report)
}

/// The cast entries and fixed terms a text names, as name (or alias):
/// English. Someone in the cast goes by the cast's form.
fn glossary_of(cast: &BTreeMap<String, CastEntry>, terms: &BTreeMap<String, String>, text: &str) -> BTreeMap<String, String> {
    let mut g: BTreeMap<String, String> = terms.iter().filter(|(j, _)| text.contains(j.as_str())).map(|(j, e)| (j.clone(), e.clone())).collect();
    g.extend(cast.values().filter(|c| !c.english.is_empty() && named_in(c, text)).flat_map(|c| std::iter::once((c.name.clone(), c.english.clone())).chain(c.aliases.iter().map(|a| (a.clone(), c.english.clone())))));
    g
}

/// The database's names (items, skills, enemies...) with their
/// translations. One character alone is too likely to be part of
/// something else.
fn terms(scenes: &[Scene], done: &BTreeMap<String, Done>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for u in scenes.iter().flat_map(|(_, u)| u).filter(|u| u.kind == Kind::Name && u.source.chars().count() > 1) {
        if let Some(d) = done.get(&u.id).filter(|d| !d.worth_asking_again()) {
            out.entry(u.source.clone()).or_insert_with(|| d.text.clone());
        }
    }
    out
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Saving the work folder's caches now and then rather than after every
/// answer (they are megabytes in a big game).
struct Every {
    last: std::time::Instant,
}

impl Every {
    fn new() -> Self {
        Self { last: std::time::Instant::now() }
    }

    fn due(&mut self) -> bool {
        let due = self.last.elapsed() >= Duration::from_secs(10);
        if due {
            self.last = std::time::Instant::now();
        }
        due
    }
}

/// Why a worker stopped early.
enum Halt {
    Cancelled,
    Failed(String),
}

/// What the workers of one pass agree on: whether to stop, and why.
#[derive(Default)]
struct Stopper {
    cancelled: AtomicBool,
    error: Mutex<Option<String>>,
}

impl Stopper {
    fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst) || lock(&self.error).is_some()
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    fn fail(&self, e: String) {
        lock(&self.error).get_or_insert(e);
    }

    /// After the pass: the first error, or cancelled, or on.
    fn halt(self) -> Result<(), Halt> {
        match self.error.into_inner().unwrap_or_else(|e| e.into_inner()) {
            Some(e) => Err(Halt::Failed(e)),
            None if self.cancelled.into_inner() => Err(Halt::Cancelled),
            None => Ok(()),
        }
    }
}

/// One request's worth of the context pass, or a long scene's several:
/// whole small scenes of one file together (they are one place, and tell
/// about each other), or one long scene in parts.
struct ContextJob<'a> {
    /// Places in the dialogue list.
    scenes: Vec<usize>,
    parts: std::collections::VecDeque<Vec<(usize, &'a Unit)>>,
}

/// What makes two scenes the same: every line, who the game says speaks
/// it, and its branch.
fn scene_key(units: &[Unit]) -> String {
    let parts: Vec<String> = units.iter().map(|u| format!("{:?}\u{1}{}\u{1}{}\u{1}{}\u{1}{}", u.kind, u.source, u.speaker, u.face, u.route.join("\u{2}"))).collect();
    hash(&parts.iter().map(String::as_str).collect::<Vec<_>>())
}

/// `units` in order, split where a part would pass `lines` lines or
/// `chars` characters.
fn split_up<T>(units: &[T], lines: usize, chars: usize, len: impl Fn(&T) -> usize) -> Vec<&[T]> {
    let (mut out, mut from, mut held) = (Vec::new(), 0, 0);
    for (i, u) in units.iter().enumerate() {
        let n = len(u);
        if i > from && (i - from >= lines || held + n > chars) {
            out.push(&units[from..i]);
            (from, held) = (i, 0);
        }
        held += n;
    }
    if from < units.len() {
        out.push(&units[from..]);
    }
    out
}

fn chars_of(u: &Unit) -> usize {
    u.source.chars().count()
}

/// The requests for the scenes `wanted`, in order.
fn context_jobs<'a>(dialogue: &[(u32, &'a String, &'a Vec<Unit>)], wanted: &[usize]) -> Vec<ContextJob<'a>> {
    let mut jobs: Vec<ContextJob> = Vec::new();
    // the file and size of the job small scenes are still added to
    let mut open: Option<(&str, usize, usize)> = None;
    for &n in wanted {
        let units = dialogue[n].2;
        let file = units[0].id.split('|').next().unwrap_or_default();
        let chars: usize = units.iter().map(chars_of).sum();
        let whole: Vec<(usize, &Unit)> = units.iter().map(|u| (n, u)).collect();
        if units.len() > CONTEXT_PART || chars > CONTEXT_CHARS {
            let parts = split_up(&whole, CONTEXT_PART, CONTEXT_CHARS, |(_, u)| chars_of(u)).into_iter().map(<[_]>::to_vec).collect();
            jobs.push(ContextJob { scenes: vec![n], parts });
            open = None;
            continue;
        }
        match (&mut open, jobs.last_mut()) {
            (Some((f, l, c)), Some(job)) if *f == file && *l + units.len() <= CONTEXT_PART && *c + chars <= CONTEXT_CHARS => {
                job.scenes.push(n);
                job.parts[0].extend(whole);
                (*l, *c) = (*l + units.len(), *c + chars);
            }
            _ => {
                jobs.push(ContextJob { scenes: vec![n], parts: [whole].into() });
                open = Some((file, units.len(), chars));
            }
        }
    }
    jobs
}

/// A speaker written in the message itself: a short first line by itself,
/// with speech after it.
fn named_in_text(source: &str) -> Option<String> {
    let (first, rest) = source.split_once('\n')?;
    let name = rpgm::codes_re().replace_all(first, "").trim().trim_matches(['【', '】']).trim().to_string();
    let speech = rpgm::codes_re().replace_all(rest, "").trim_start().starts_with(['「', '『', '（', '(']);
    (speech && !name.is_empty() && name.chars().count() <= 10 && !name.contains(['。', '、', '！', '？', '…', '「', '!', '?'])).then_some(name)
}

/// A hint that says nothing.
fn unsaid(hint: &str) -> bool {
    matches!(hint.trim().to_ascii_lowercase().as_str(), "" | "unclear" | "unknown" | "none" | "n/a")
}

/// Every way the cast is written (the name, its English form, aliases),
/// lower case, to the one form used for them.
fn one_form(cast: &BTreeMap<String, CastEntry>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for c in cast.values() {
        let form = if c.english.is_empty() { &c.name } else { &c.english };
        for way in [&c.name, &c.english].into_iter().chain(&c.aliases).filter(|w| !w.is_empty()) {
            out.entry(way.to_lowercase()).or_insert_with(|| form.clone());
        }
    }
    out
}

/// A line's hints with everyone in one form (the model writes ソラ one time
/// and Sora the next), and without what cannot be: narration addressed,
/// or someone speaking to themselves by name.
fn tidy_hints(hints: &mut (String, String, String), forms: &BTreeMap<String, String>) {
    for h in [&mut hints.0, &mut hints.1] {
        if let Some(form) = forms.get(&h.trim().to_lowercase()) {
            *h = form.clone();
        }
    }
    if hints.1.eq_ignore_ascii_case("narration") || hints.0.eq_ignore_ascii_case("narration") || hints.0 == hints.1 {
        hints.1 = String::new();
    }
}

/// Is this character named in `text`?
fn named_in(c: &CastEntry, text: &str) -> bool {
    text.contains(&c.name) || c.aliases.iter().any(|a| !a.is_empty() && text.contains(a.as_str()))
}

type SharedContext = Mutex<(ContextCache, BTreeMap<String, CastEntry>, Every)>;

/// One job of the context pass; the cast is read and added to in `shared`
/// as each part is answered. Gives each scene's context.
fn context_job(model: &dyn Model, job: ContextJob, dialogue: &[(u32, &String, &Vec<Unit>)], shared: &SharedContext, hooks: &Hooks) -> Result<Vec<(usize, SceneContext)>, Halt> {
    let mut found: BTreeMap<usize, SceneContext> = job.scenes.iter().map(|&n| (n, SceneContext { hash: sources_hash(dialogue[n].2), ..Default::default() })).collect();
    let mut parts = job.parts;
    while let Some(part) = parts.pop_front() {
        if !hooks.go_on() {
            return Err(Halt::Cancelled);
        }
        let order = dialogue[part[0].0].0;
        let mut here: Vec<(usize, Vec<Value>)> = Vec::new();
        for (i, (n, u)) in part.iter().enumerate() {
            let line = line_json(&format!("L{}", i + 1), u);
            match here.last_mut() {
                Some((m, list)) if m == n => list.push(line),
                _ => here.push((*n, vec![line])),
            }
        }
        // the end of the part before, when this carries on its scene
        let (n, first) = part[0];
        let before: Vec<&Unit> = dialogue[n].2.iter().filter(|u| u.order < first.order && first.route.starts_with(&u.route)).collect();
        let before: Vec<Value> = before[before.len().saturating_sub(6)..].iter().map(|u| json!({ "text": u.source, "speaker": found[&n].lines.get(&u.id).map(|l| l.0.as_str()).unwrap_or("") })).collect();
        // only the characters this part names, or its scene already had
        let text: String = part.iter().map(|(_, u)| format!("{} {} ", u.source, u.speaker)).collect();
        let known: Vec<Value> = lock(shared).1.values().filter(|c| named_in(c, &text) || found[&n].characters.contains(&c.name)).map(|c| json!({ "name": c.name, "english": c.english, "aliases": c.aliases })).collect();
        let scenes: Vec<Value> = here.iter().enumerate().map(|(i, (_, lines))| json!({ "scene": format!("S{}", i + 1), "lines": lines })).collect();
        let mut user = json!({ "characters_met_so_far": known, "scenes": scenes });
        if !before.is_empty() {
            user["just_before"] = json!(before);
        }
        // room for the characters, the summaries and a short row a line
        // (names and notes in Japanese cost several tokens a character)
        let most = 900 + 80 * part.len() as u32 + 60 * here.len() as u32;
        let schema = context_schema(part.len(), here.len());
        let got = if part.len() > 1 { model.ask(CONTEXT_SYSTEM, &user.to_string(), &schema, most) } else { ask_again(model, CONTEXT_SYSTEM, &user.to_string(), &schema, most) };
        let mut rows: BTreeMap<usize, (String, String, String)> = BTreeMap::new();
        let got = match got {
            Ok(got) => {
                for l in got["lines"].as_array().into_iter().flatten() {
                    if let Some(i) = l["id"].as_str().and_then(|s| s.strip_prefix('L')?.parse::<usize>().ok()).filter(|i| (1..=part.len()).contains(i)) {
                        let g = |k: &str| l[k].as_str().unwrap_or("").trim().to_string();
                        rows.entry(i - 1).or_insert_with(|| (g("speaker"), g("addressee"), g("about")));
                    }
                }
                Some(got)
            }
            Err(e) if crate::ollama::broken(&e) => None,
            Err(e) => return Err(Halt::Failed(e)),
        };
        // cut off, or most lines passed over: in two halves, each asked
        // alone; one line the model cannot answer for goes without hints
        let Some(got) = got.filter(|_| rows.len() * 2 >= part.len()) else {
            if part.len() > 1 {
                let (a, b) = part.split_at(part.len() / 2);
                parts.push_front(b.to_vec());
                parts.push_front(a.to_vec());
            }
            continue;
        };
        merge_cast(&mut lock(shared).1, &got, order);
        for (i, (m, lines)) in here.iter().enumerate() {
            let Some(sc) = found.get_mut(m) else { continue };
            if sc.summary.is_empty() {
                let label = format!("S{}", i + 1);
                let said = got["summaries"].as_array().into_iter().flatten().find(|s| s["scene"] == label.as_str());
                sc.summary = said.and_then(|s| s["summary"].as_str()).unwrap_or("").trim().to_string();
            }
            // who of those found is in this scene
            let text = Value::from(lines.clone()).to_string();
            for c in got["characters"].as_array().into_iter().flatten() {
                let Some(name) = c["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) else { continue };
                let hinted = part.iter().enumerate().any(|(i, (n, _))| n == m && rows.get(&i).is_some_and(|r| r.0 == name || r.1 == name || r.2 == name));
                let aliased = c["aliases"].as_array().into_iter().flatten().filter_map(Value::as_str).any(|a| !a.is_empty() && text.contains(a));
                if (here.len() == 1 || hinted || aliased || text.contains(name)) && !sc.characters.iter().any(|x| x == name) {
                    sc.characters.push(name.to_string());
                }
            }
        }
        let mut missed = Vec::new();
        for (i, (n, u)) in part.iter().enumerate() {
            match rows.remove(&i) {
                Some(mut row) => {
                    // what the game writes beats what the model thinks
                    if !u.speaker.is_empty() {
                        row.0 = u.speaker.clone();
                    } else if let Some(name) = named_in_text(&u.source) {
                        row.0 = name;
                    }
                    if let Some(sc) = found.get_mut(n) {
                        sc.lines.insert(u.id.clone(), row);
                    }
                }
                None => missed.push((*n, *u)),
            }
        }
        // the few passed over are asked for by themselves
        if !missed.is_empty() {
            parts.push_front(missed);
        }
    }
    Ok(found.into_iter().collect())
}

/// What a scene's cached context is kept under: its lines.
fn sources_hash(units: &[Unit]) -> String {
    hash(&units.iter().map(|u| u.source.as_str()).collect::<Vec<_>>())
}

/// One scene's context, for an exact copy of the scene.
fn context_copy(from: &SceneContext, units: &[Unit], copy: &[Unit]) -> SceneContext {
    let lines = units.iter().zip(copy).filter_map(|(a, b)| Some((b.id.clone(), from.lines.get(&a.id)?.clone()))).collect();
    SceneContext { hash: from.hash.clone(), summary: from.summary.clone(), lines, characters: from.characters.clone() }
}

/// What every line of one scene is translated with.
struct Prepared {
    sc: SceneContext,
    /// The scene's cast, as the player knows it here.
    cast: Vec<(CastEntry, Value)>,
    cast_key: String,
}

impl Prepared {
    fn new(scene: &str, units: &[Unit], order: u32, cast: &BTreeMap<String, CastEntry>, forms: &BTreeMap<String, String>, ctx: &ContextCache) -> Self {
        let mut sc = ctx.scenes.get(scene).cloned().unwrap_or_default();
        sc.lines.values_mut().for_each(|h| tidy_hints(h, forms));
        let in_scene: Vec<(CastEntry, Value)> = cast
            .values()
            .filter(|c| sc.characters.contains(&c.name) || units.iter().any(|u| u.speaker == c.name || u.source.contains(&c.name)))
            .map(|c| {
                let later = c.evidence_scene > order && !c.fixed;
                (c.clone(), json!({ "name": c.name, "english": c.english, "aliases": c.aliases, "pronouns": c.pronouns, "explicit": c.explicit, "later_in_story": later }))
            })
            .collect();
        let cast_key = serde_json::to_string(&in_scene.iter().map(|c| &c.1).collect::<Vec<_>>()).unwrap_or_default();
        Self { sc, cast: in_scene, cast_key }
    }

    /// What a line's translation is kept under: change any of it, and the
    /// line is translated again.
    fn key(&self, u: &Unit, language: &str) -> String {
        hash(&[&u.source, language, &self.cast_key, &self.sc.summary])
    }
}

/// Lines that get one translation between them: places as (scene, line).
type Group = Vec<(usize, usize)>;

/// Which lines can share a translation. The same words are not enough (the
/// subject is often left out in Japanese): a message is shared when its
/// whole scene is a copy, or the same speaker says it to the same person
/// about the same thing, or the line before it is the same too. Names,
/// descriptions, menu words and choices go by their words alone.
fn groups(scenes: &[Scene], prepared: &[Prepared], cast: &BTreeMap<String, CastEntry>) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut known: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    // who a few words are about: the person, when it is someone known
    let who = |about: &str| cast.values().find(|c| about.contains(&c.name) || (!c.english.is_empty() && about.contains(&c.english))).map(|c| c.name.clone()).unwrap_or_default();
    for (n, (_, units)) in scenes.iter().enumerate() {
        let scene = scene_key(units);
        for (i, u) in units.iter().enumerate() {
            let mut keys = vec![format!("scene\u{1}{scene}\u{1}{i}")];
            let said = format!("{:?}\u{1}{}\u{1}{}", u.kind, u.source, u.speaker);
            if matches!(u.kind, Kind::Message | Kind::Scroll) {
                if let Some((speaker, to, about)) = prepared[n].sc.lines.get(&u.id)
                    && !unsaid(speaker)
                {
                    keys.push(format!("hints\u{1}{said}\u{1}{speaker}\u{1}{to}\u{1}{}", who(about)));
                }
                if let Some(b) = units[..i].iter().rev().find(|b| u.route.starts_with(&b.route)) {
                    keys.push(format!("before\u{1}{said}\u{1}{}\u{1}{}", b.source, b.speaker));
                }
            } else {
                keys.push(format!("words\u{1}{said}"));
            }
            let g = keys.iter().find_map(|k| known.get(k).copied()).unwrap_or_else(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[g].push((n, i));
            for k in keys {
                known.entry(k).or_insert(g);
            }
        }
    }
    groups
}

/// The lines to ask for, by scene: (line, group).
type Asked = Vec<(usize, Vec<(usize, usize)>)>;

/// The translation pass, as its workers share it.
struct Pass<'a> {
    model: &'a dyn Model,
    settings: &'a Settings,
    hooks: &'a Hooks,
    cast: &'a BTreeMap<String, CastEntry>,
    scenes: &'a [Scene],
    prepared: &'a [Prepared],
    groups: &'a [Group],
    done_path: &'a Path,
    /// What is translated, and how many lines that is.
    done: Mutex<(BTreeMap<String, Done>, u64, Every)>,
}

impl Pass<'_> {
    fn unit(&self, (n, i): (usize, usize)) -> &Unit {
        &self.scenes[n].1[i]
    }

    /// Gives what is already translated to the rest of its group, and the
    /// lines still to ask for.
    fn settle(&self) -> Asked {
        let mut ask: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
        for (g, group) in self.groups.iter().enumerate() {
            let states: Vec<Option<(bool, Done)>> = group
                .iter()
                .map(|&at| {
                    let u = self.unit(at);
                    let mut d = lock(&self.done).0.get(&u.id).cloned()?;
                    // what an earlier run refused and would be taken now (the
                    // checks have got better) is taken, not asked for again
                    if d.kept_source
                        && d.text != u.source
                        && let Ok((text, note)) = check_kept(u, &d.text)
                    {
                        (d.text, d.kept_source, d.problem) = (text, false, note.unwrap_or_default());
                    }
                    Some((d.key == self.prepared[at.0].key(u, &self.settings.language), d))
                })
                .collect();
            // a line whose facts changed is asked for, and the rest follow it
            let changed = states.iter().position(|s| matches!(s, Some((false, _))));
            let good = |clean: bool| states.iter().flatten().find(|(_, d)| !d.worth_asking_again() && (!clean || d.problem.is_empty()));
            match (changed, good(true).or_else(|| good(false))) {
                (None, Some((_, d))) => self.keep(g, &d.text, &d.problem, false),
                (at, _) => {
                    let (n, i) = group[at.unwrap_or(0)];
                    ask.entry(n).or_default().push((i, g));
                }
            }
        }
        ask.values_mut().for_each(|l| l.sort_unstable());
        ask.into_iter().collect()
    }

    /// A translation, for every line of its group.
    fn keep(&self, group: usize, text: &str, problem: &str, kept_source: bool) {
        let mut g = lock(&self.done);
        for &at in &self.groups[group] {
            let u = self.unit(at);
            g.0.insert(u.id.clone(), Done { key: self.prepared[at.0].key(u, &self.settings.language), text: text.to_string(), problem: problem.to_string(), kept_source });
        }
        g.1 += self.groups[group].len() as u64;
        let n = g.1;
        self.hooks.set(|p| p.done = n);
    }

    fn save_when_due(&self) -> Result<(), Halt> {
        let mut g = lock(&self.done);
        if g.2.due() { save(self.done_path, &g.0).map_err(Halt::Failed) } else { Ok(()) }
    }

    /// The lines asked for, by scene, on as many threads as asked for.
    fn run(&self, ask: &Asked, terms: &BTreeMap<String, String>) -> Result<(), Halt> {
        let stop = Stopper::default();
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..self.settings.workers.max(1) {
                s.spawn(|| {
                    while !stop.stopped() {
                        let Some((n, lines)) = ask.get(next.fetch_add(1, Ordering::SeqCst)) else { break };
                        match self.scene(*n, lines, terms) {
                            Ok(()) => {}
                            Err(Halt::Cancelled) => stop.cancel(),
                            Err(Halt::Failed(e)) => stop.fail(e),
                        }
                    }
                });
            }
        });
        stop.halt()
    }

    /// The lines before `first`, on its branch or one it is inside.
    fn before(&self, units: &[Unit], first: &Unit) -> Vec<Value> {
        let g = lock(&self.done);
        let mut b: Vec<Value> = units
            .iter()
            .rev()
            .filter(|u| u.order < first.order && first.route.starts_with(&u.route))
            .take(BEFORE)
            .map(|u| json!({ "speaker": u.speaker, "japanese": codes::for_reading(&u.source), "translated": g.0.get(&u.id).filter(|d| !d.kept_source).map(|d| codes::for_reading(&d.text)).unwrap_or_default() }))
            .collect();
        b.reverse();
        b
    }

    /// One scene's lines in batches, in order (each batch is shown the
    /// lines before it).
    fn scene(&self, n: usize, asked: &[(usize, usize)], terms: &BTreeMap<String, String>) -> Result<(), Halt> {
        let (scene, units) = &self.scenes[n];
        let sc = &self.prepared[n].sc;
        let system = translate_system(&self.settings.language);
        // only who and what the lines have to do with
        let request = |before: &[Value], lines: &[Value]| {
            let text = format!("{} {}", Value::from(before.to_vec()), Value::from(lines.to_vec()));
            let cast: Vec<&Value> = self.prepared[n].cast.iter().filter(|(c, _)| named_in(c, &text) || (!c.english.is_empty() && text.contains(&c.english))).map(|c| &c.1).collect();
            json!({ "scene": scene, "scene_summary": sc.summary, "cast": cast, "glossary": glossary_of(self.cast, terms, &text), "before": before, "lines": lines })
        };
        // the model is given no code: the ones that belong to the words are
        // markers, the rest are put back as they were
        let masks: BTreeMap<usize, codes::Masked> = asked.iter().map(|(i, _)| (*i, codes::mask(&units[*i].source))).collect();
        // a line that is codes and nothing else is not asked for
        let (asked, bare): (Vec<_>, Vec<_>) = asked.iter().copied().partition(|(i, _)| !masks[i].text.is_empty());
        for (i, g) in bare {
            self.keep(g, &units[i].source, "", false);
        }
        let mut batches: std::collections::VecDeque<&[(usize, usize)]> = split_up(&asked, BATCH, BATCH_CHARS, |(i, _)| chars_of(&units[*i])).into();
        while let Some(batch) = batches.pop_front() {
            if !self.hooks.go_on() {
                return Err(Halt::Cancelled);
            }
            self.hooks.set(|p| p.note = format!("translating {scene}"));
            let lines: Vec<Value> = batch
                .iter()
                .enumerate()
                .map(|(i, (at, _))| {
                    let u = &units[*at];
                    let mut v = line_json(&format!("L{}", i + 1), u);
                    let m = &masks[at];
                    v["text"] = json!(m.text);
                    if !m.marks.is_empty() {
                        v["markers"] = m.markers();
                    }
                    if let Some(name) = m.names.first().filter(|_| u.speaker.is_empty()) {
                        v["speaker_name"] = json!(name);
                    }
                    if let Some((speaker, to, about)) = sc.lines.get(&u.id) {
                        let hints: serde_json::Map<String, Value> = [("speaker", speaker), ("addressee", to), ("about", about)].into_iter().filter(|(_, h)| !unsaid(h)).map(|(k, h)| (k.to_string(), json!(h))).collect();
                        if !hints.is_empty() {
                            v["hints"] = Value::Object(hints);
                        }
                    }
                    v
                })
                .collect();
            let user = request(&self.before(units, &units[batch[0].0]), &lines).to_string();
            let chars: usize = batch.iter().map(|(i, _)| chars_of(&units[*i])).sum();
            let got = match ask_translations(self.model, &system, &user, batch.len(), chars) {
                Ok(got) => got,
                // an answer cut off: the batch in two halves, each asked alone
                Err(e) if crate::ollama::broken(&e) && batch.len() > 1 => {
                    let (a, b) = batch.split_at(batch.len() / 2);
                    batches.push_front(b);
                    batches.push_front(a);
                    continue;
                }
                // one line still not answered: it keeps its Japanese, for review
                Err(e) if crate::ollama::broken(&e) => {
                    let (i, g) = batch[0];
                    self.keep(g, &units[i].source, "the model's answer for this line was cut off or kept repeating itself, twice", true);
                    self.save_when_due()?;
                    continue;
                }
                Err(e) => return Err(Halt::Failed(e)),
            };
            let mut retry = Vec::new();
            for (i, (at, g)) in batch.iter().enumerate() {
                let t = got.get(&format!("L{}", i + 1)).cloned().unwrap_or_default();
                match check(&units[*at], &t) {
                    Ok((text, problem)) => self.keep(*g, &text, &problem.unwrap_or_default(), false),
                    Err(problem) => retry.push((i, *at, *g, t, problem)),
                }
            }
            // one more try for each that failed, alone, told what went wrong
            for (i, at, g, first_try, problem) in retry {
                if !self.hooks.go_on() {
                    return Err(Halt::Cancelled);
                }
                let u = &units[at];
                let mut line = lines[i].clone();
                line["id"] = json!("L1");
                let mut ask = request(&self.before(units, u), &[line]);
                ask["your_last_try"] = json!(first_try);
                ask["what_was_wrong"] = json!(problem);
                let again = match ask_translations(self.model, &system, &ask.to_string(), 1, chars_of(u)) {
                    Ok(got) => got.get("L1").cloned().unwrap_or_default(),
                    Err(e) if crate::ollama::broken(&e) => String::new(),
                    Err(e) => return Err(Halt::Failed(e)),
                };
                match check(u, &again) {
                    Ok((text, note)) => self.keep(g, &text, &note.unwrap_or_default(), false),
                    Err(e) => self.keep(g, if again.trim().is_empty() { &first_try } else { &again }, &e, true),
                }
            }
            self.save_when_due()?;
        }
        Ok(())
    }
}

fn cancelled(hooks: &Hooks) -> Result<Report, String> {
    hooks.set(|p| (p.stage, p.note) = (Stage::Cancelled, "stopped: what was done is kept for next time".into()));
    Err("cancelled".into())
}

/// Asked, and asked once more when the answer is broken (a model can run
/// on now and then).
fn ask_again(model: &dyn Model, system: &str, user: &str, schema: &Value, most: u32) -> Result<Value, String> {
    model.ask(system, user, schema, most).or_else(|_| model.ask(system, user, schema, most))
}

/// Every name the cast has an English form for.
fn glossary_all(cast: &BTreeMap<String, CastEntry>) -> BTreeMap<String, String> {
    cast.values().filter(|c| !c.english.is_empty()).map(|c| (c.name.clone(), c.english.clone())).collect()
}

/// The model's translations by short id, for `lines` lines holding
/// `chars` characters of Japanese.
fn ask_translations(model: &dyn Model, system: &str, user: &str, lines: usize, chars: usize) -> Result<BTreeMap<String, String>, String> {
    // a Japanese character becomes about two tokens of English, at most
    let most = 200 + 20 * lines as u32 + 3 * chars as u32;
    let schema = translate_schema(lines);
    // several lines whose answer is broken are asked for in halves next:
    // the same question again would most often break the same way
    let v = if lines > 1 { model.ask(system, user, &schema, most)? } else { ask_again(model, system, user, &schema, most)? };
    Ok(v["translations"].as_array().into_iter().flatten().filter_map(|t| Some((t["id"].as_str()?.to_string(), t["text"].as_str()?.to_string()))).collect())
}

/// Is there work from an earlier run in `work`?
pub fn started(work: &Path) -> bool {
    work.join("translations.json").is_file() || work.join("context.json").is_file()
}

/// Set an earlier run's work aside, so the next asks for everything again.
/// Nothing is deleted: it goes in a folder of its own in `work`. The
/// characters a person corrected (`fixed`) carry over.
pub fn start_over(work: &Path) -> Result<(), String> {
    let cast: BTreeMap<String, CastEntry> = load(&work.join("cast.json"));
    let aside = work.join(format!("before-{}", now_ms()));
    fs::create_dir(&aside).map_err(|e| format!("{}: {e}", aside.display()))?;
    for name in ["context.json", "cast.json", "translations.json", "report.json", "report.txt"] {
        let from = work.join(name);
        if from.is_file() {
            fs::rename(&from, aside.join(name)).map_err(|e| format!("{}: {e}", from.display()))?;
        }
    }
    let fixed: BTreeMap<String, CastEntry> = cast.into_iter().filter(|(_, c)| c.fixed).collect();
    if fixed.is_empty() { Ok(()) } else { save(&work.join("cast.json"), &fixed) }
}

/// The last report kept in `work`.
pub fn last_report(work: &Path) -> Option<Report> {
    fs::read(work.join("report.json")).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

/// Who appears in a work folder's cast (for a review page).
pub fn cast(work: &Path) -> BTreeMap<String, CastEntry> {
    load(&work.join("cast.json"))
}

/// Characters in a set of names: helps a caller mark an entry fixed.
pub fn names(cast: &BTreeMap<String, CastEntry>) -> BTreeSet<String> {
    cast.keys().cloned().collect()
}

/// Where a work folder's caches are.
pub fn work_files(work: &Path) -> Vec<PathBuf> {
    ["context.json", "cast.json", "translations.json", "report.json"].iter().map(|f| work.join(f)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers as a model would, without one: context from the speaker
    /// names, and a translation that keeps each line's codes.
    struct Stand {
        asked: Mutex<Vec<String>>,
        /// Lines with this in them come back with a code dropped.
        break_codes: Option<&'static str>,
        /// Answers for more lines than this come back cut off; a line with
        /// this text in it always does.
        cut_over: Option<(usize, &'static str)>,
    }

    impl Model for Stand {
        fn ask(&self, system: &str, user: &str, _schema: &Value, _most: u32) -> Result<Value, String> {
            self.asked.lock().unwrap().push(user.to_string());
            let v: Value = serde_json::from_str(user).unwrap();
            let scenes = v["scenes"].as_array().cloned().unwrap_or_default();
            let lines: Vec<Value> = v["lines"].as_array().cloned().unwrap_or_else(|| scenes.iter().flat_map(|s| s["lines"].as_array().unwrap().clone()).collect());
            if let Some((most, always)) = self.cut_over
                && (lines.len() > most || lines.iter().any(|l| l["text"].as_str().is_some_and(|t| t.contains(always))))
            {
                return Err(format!("{}: EOF while parsing a string", crate::ollama::BROKEN));
            }
            if system.starts_with("You help") {
                return Ok(json!({
                    "summaries": scenes.iter().map(|s| json!({ "scene": s["scene"], "summary": "Two friends talk at a lighthouse." })).collect::<Vec<_>>(),
                    "characters": [{ "name": "アキ", "english": "Aki", "aliases": [], "pronouns": "unknown", "evidence": "", "explicit": false }],
                    "lines": lines.iter().map(|l| json!({ "id": l["id"], "speaker": "Aki", "addressee": "the player", "about": "unclear" })).collect::<Vec<_>>()
                }));
            }
            let out: Vec<Value> = lines
                .iter()
                .map(|l| {
                    let src = l["text"].as_str().unwrap();
                    assert!(!src.contains('\\'), "a code reached the model: {src}");
                    let codes = codes::markers_in(src).join(" ");
                    let mut text = format!("EN{}", if codes.is_empty() { String::new() } else { format!(" {codes}") });
                    if self.break_codes.is_some_and(|b| src.contains(b)) && v.get("your_last_try").is_none() {
                        text = "EN without its code".into();
                    }
                    if self.break_codes.is_some_and(|b| src.contains(b)) && v.get("your_last_try").is_some() && src.contains("二度") {
                        text = "EN still wrong".into();
                    }
                    json!({ "id": l["id"], "text": text })
                })
                .collect();
            Ok(json!({ "translations": out }))
        }
    }

    fn game(root: &Path) -> PathBuf {
        let g = root.join("game");
        fs::create_dir_all(g.join("www").join("data")).unwrap();
        let d = g.join("www").join("data");
        fs::write(d.join("System.json"), serde_json::to_vec(&json!({ "gameTitle": "灯台", "terms": { "basic": ["レベル"], "commands": [], "params": [], "messages": {} } })).unwrap()).unwrap();
        fs::write(d.join("Items.json"), serde_json::to_vec(&json!([null, { "name": "薬草", "description": "HPを回復する。" }])).unwrap()).unwrap();
        let list = json!([
            { "code": 101, "indent": 0, "parameters": ["", 0, 0, 2, "アキ"] },
            { "code": 401, "indent": 0, "parameters": ["もう帰った？\\V[1]"] },
            { "code": 102, "indent": 0, "parameters": [["はい", "いいえ"], 1, 0, 2, 0] },
            { "code": 402, "indent": 0, "parameters": [0, "はい"] },
            { "code": 101, "indent": 1, "parameters": ["", 0, 0, 2, ""] },
            { "code": 401, "indent": 1, "parameters": ["\\C[2]二度\\C[0]と\\V[2]回来ない。"] },
            { "code": 0, "indent": 1, "parameters": [] },
            { "code": 404, "indent": 0, "parameters": [] },
            { "code": 0, "indent": 0, "parameters": [] }
        ]);
        fs::write(d.join("Map001.json"), serde_json::to_vec(&json!({ "displayName": "", "events": [null, { "pages": [{ "list": list }] }] })).unwrap()).unwrap();
        fs::write(g.join("Game.exe"), b"MZ").unwrap();
        g
    }

    /// With the real Ollama (and its model): a made-up game of twelve
    /// scenes, one at a time and then side by side, timed. Run by hand:
    /// `HYRUST_OLLAMA_BENCH=1 cargo test -p hyrust-localize real_ollama -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_ollama_side_by_side() {
        if std::env::var_os("HYRUST_OLLAMA_BENCH").is_none() {
            return;
        }
        const SAID: [&str; 12] = ["今日は海が静かだね。", "灯台の明かりが消えている。", "アキ、そっちは危ないよ！", "明日の朝、港で会おう。", "この手紙を町長に届けてくれ。", "雨が降りそうだから、早く帰ろう。", "宿屋は二階が空いているよ。", "鍵はどこに置いたっけ？", "あの船、もう三日も戻らないんだ。", "大丈夫、きっと見つかるさ。", "パンを二つください。", "夜の森には近づくな。"];
        let root = crate::source::tests_scratch("bench");
        let g = game(&root);
        let d = g.join("www").join("data");
        let mut events = vec![Value::Null];
        for e in 0..12 {
            let mut list = Vec::new();
            for (i, line) in SAID.iter().enumerate() {
                list.push(json!({ "code": 101, "indent": 0, "parameters": ["", 0, 0, 2, if i % 2 == 0 { "アキ" } else { "ソラ" }] }));
                list.push(json!({ "code": 401, "indent": 0, "parameters": [format!("{}（{}）", line, e + 1)] }));
            }
            list.push(json!({ "code": 0, "indent": 0, "parameters": [] }));
            events.push(json!({ "pages": [{ "list": list }] }));
        }
        fs::write(d.join("Map001.json"), serde_json::to_vec(&json!({ "displayName": "", "events": events })).unwrap()).unwrap();
        let layout = Layout::Loose { data: "www/data".into() };
        let (ollama, own, n) = crate::ollama::Own::start("qwen3-vl:8b-instruct").unwrap();
        for workers in [1, n] {
            let (copy, work) = (root.join(format!("copy-{workers}")), root.join(format!("work-{workers}")));
            let since = std::time::Instant::now();
            let report = run(&g, &layout, &copy, &work, &Settings { workers, ..Settings::default() }, &ollama, "bench", &hooks()).unwrap();
            println!("{workers} at a time: {:.1}s, {} of {} lines, {} kept in Japanese", since.elapsed().as_secs_f32(), report.translated, report.lines, report.review.iter().filter(|r| r.kept_source).count());
        }
        // a small story, printed to be read
        let story: [&[(&str, &str)]; 5] = [
            &[("", "夜明けの港。アキは桟橋に立っていた。"), ("", "ソラ\n「アキ、こんなに早くどうしたの？」"), ("", "アキ\n「眠れなかったんだ。灯台の明かりが消えてたから。」"), ("", "「……お父さん、まだ帰ってないの？」"), ("", "「うん。もう三日になる。」"), ("", "「一緒に探しに行こう。姉さんにも頼んでみるから。」")],
            &[("", "村長\n「おお、アキか。灯台の話は聞いたぞ。」"), ("", "「村長さん、父さんの船を見ませんでしたか？」"), ("", "「いいや。だが漁師のゲンが何か見たと言っておった。」"), ("", "「彼なら浜の小屋におるじゃろう。薬草を持っていけ。」")],
            &[("", "ゲン\n「なんだ、坊主。俺に用か？」"), ("", "「父さんの船を見たって、本当ですか？」"), ("", "「ああ。霧の中で、岬のほうへ流されていった。」"), ("", "「止めたんだがな。あいつは聞かなかった。」"), ("", "灯台の鍵を手に入れた。")],
            &[("", "宝箱は空っぽだ。")],
            // lines with codes: none may reach the model, all must come back
            &[
                ("", "\\N<ゲン>\\C[2]灯台の鍵\\C[0]を\\V[3]本持っているぞ。"),
                ("", "\\F\\N<アキ>\\N[1]、ありがとう！\\.本当に助かった。\\|"),
                ("", "\\AA[2]\\N<ゲン>\\I[5]薬草は一つ\\C[4]\\V[1]\\G\\C[0]だ。\\!買うか？"),
                ("", "\\N<アキ>%1は\\{本当に\\}強いね。<br>\\P[2]もそう思うでしょ？"),
                ("", "\\N<ゲン>霧の岬には\\C[2]近づくな\\C[0]。\\N[1]、\\C[3]約束\\C[0]だぞ。"),
                ("", "\\N<アキ>\\V[2]日後に\\XYZ[7]\\C[6]港\\C[0]で会おう。"),
            ],
        ];
        let events: Vec<Vec<(&str, String)>> = story.iter().map(|e| e.iter().map(|(w, t)| (*w, t.to_string())).collect()).collect();
        let g = game_of(&root.join("story"), &events);
        let work = root.join("story-work");
        let since = std::time::Instant::now();
        run(&g, &layout, &root.join("story-copy"), &work, &Settings { workers: n, ..Settings::default() }, &ollama, "bench", &hooks()).unwrap();
        println!("the story: {:.1}s", since.elapsed().as_secs_f32());
        let (ctx, done): (ContextCache, BTreeMap<String, Done>) = (load(&work.join("context.json")), load(&work.join("translations.json")));
        for (scene, units) in read(&g, &layout).unwrap().0 {
            println!("{scene}: {}", ctx.scenes.get(&scene).map(|c| c.summary.as_str()).unwrap_or("-"));
            for u in units {
                let h = ctx.scenes.get(&scene).and_then(|c| c.lines.get(&u.id)).cloned().unwrap_or_default();
                println!("  [{} -> {}] {} => {}{}", h.0, h.1, u.source.replace('\n', " / "), done[&u.id].text.replace('\n', " / "), if done[&u.id].problem.is_empty() { String::new() } else { format!("   !! {}{}", if done[&u.id].kept_source { "KEPT: " } else { "" }, done[&u.id].problem) });
            }
        }
        ollama.unload();
        drop(own);
        fs::remove_dir_all(&root).unwrap();
    }

    fn hooks() -> Hooks {
        Hooks { progress: Arc::new(Mutex::new(Progress::default())), cancel: Arc::new(AtomicBool::new(false)), pause: Arc::new(|| false) }
    }

    #[test]
    fn answers_cut_off_are_asked_again_in_halves_and_never_stop_the_run() {
        let root = crate::source::tests_scratch("job-cut");
        let g = game(&root);
        let layout = Layout::Loose { data: "www/data".into() };
        let copy = root.join("game (English)");
        let work = root.join("work");
        // more than one line at a time is cut off, and the line with 二度 always is
        let model = Stand { asked: Mutex::new(Vec::new()), break_codes: None, cut_over: Some((1, "二度")) };
        let report = run(&g, &layout, &copy, &work, &Settings::default(), &model, "stand-in", &hooks()).unwrap();
        let map: Value = serde_json::from_slice(&fs::read(copy.join("www/data/Map001.json")).unwrap()).unwrap();
        let list = map["events"][1]["pages"][0]["list"].as_array().unwrap();
        // asked one line at a time, the others are translated
        assert_eq!(list[1]["parameters"][0], "EN \\V[1]");
        // the one never answered keeps its Japanese and is listed for review
        assert!(list[5]["parameters"][0].as_str().unwrap().contains("二度"));
        assert!(report.review.iter().any(|r| r.kept_source && r.problem.contains("cut off")));

        // Translate pressed again, the model now answering: only that line is asked for
        let model = Stand { asked: Mutex::new(Vec::new()), break_codes: None, cut_over: None };
        let report = run(&g, &layout, &copy, &work, &Settings::default(), &model, "stand-in", &hooks()).unwrap();
        let asked = model.asked.lock().unwrap();
        assert_eq!(asked.len(), 1, "only the line that kept its Japanese is asked again");
        assert!(asked[0].contains("二度"));
        drop(asked);
        let map: Value = serde_json::from_slice(&fs::read(copy.join("www/data/Map001.json")).unwrap()).unwrap();
        assert!(!map["events"][1]["pages"][0]["list"][5]["parameters"][0].as_str().unwrap().contains("二度"));
        assert!(!report.review.iter().any(|r| r.kept_source));
    }

    /// The fixture game with one map of these events, each a list of
    /// (speaker's name box, text).
    fn game_of(root: &Path, events: &[Vec<(&str, String)>]) -> PathBuf {
        let g = game(root);
        let mut all = vec![Value::Null];
        for e in events {
            let list: Vec<Value> = e.iter().flat_map(|(who, text)| [json!({ "code": 101, "indent": 0, "parameters": ["", 0, 0, 2, who] }), json!({ "code": 401, "indent": 0, "parameters": [text] })]).collect();
            all.push(json!({ "pages": [{ "list": list }] }));
        }
        fs::write(g.join("www/data/Map001.json"), serde_json::to_vec(&json!({ "displayName": "", "events": all })).unwrap()).unwrap();
        g
    }

    #[test]
    fn a_name_box_codes_name_is_translated_and_what_was_refused_for_it_is_taken() {
        let root = crate::source::tests_scratch("job-namebox");
        let g = game_of(&root, &[vec![("", "\\F\\N<アキ>「もう帰った？」".into()), ("", "\\N<アキ>「薬草をどうぞ。」".into())]]);
        let layout = Layout::Loose { data: "www/data".into() };
        let (copy, work) = (root.join("copy"), root.join("work"));
        let line = |copy: &Path, at: usize| {
            let map: Value = serde_json::from_slice(&fs::read(copy.join("www/data/Map001.json")).unwrap()).unwrap();
            map["events"][1]["pages"][0]["list"][at]["parameters"][0].as_str().unwrap().to_string()
        };
        let model = Stand { asked: Mutex::new(Vec::new()), break_codes: None, cut_over: None };
        let report = run(&g, &layout, &copy, &work, &Settings::default(), &model, "stand-in", &hooks()).unwrap();
        // the model's answer has another name in the box: it is taken, and
        // the box shows the one name the speaker has
        assert_eq!(report.translated, report.lines);
        assert_eq!(line(&copy, 1), "\\F\\N<Aki>EN");
        assert_eq!(line(&copy, 3), "\\N<Aki>EN");
        // the model was told who speaks, and given the words alone
        assert!(model.asked.lock().unwrap().iter().any(|a| a.contains("\"speaker_name\":\"アキ\"") && a.contains("\"text\":\"「もう帰った？」\"")));

        // as a run before this was understood left it: refused for the name
        let mut done: BTreeMap<String, Done> = load(&work.join("translations.json"));
        let id = "Map001.json|events/1/pages/0/list/0";
        let d = done.get_mut(id).unwrap();
        (d.text, d.problem, d.kept_source) = ("Home already? \\F \\N<AKI>".into(), "control codes changed (\\F \\N<アキ> became \\F \\N<AKI>)".into(), true);
        save(&work.join("translations.json"), &done).unwrap();
        let model = Stand { asked: Mutex::new(Vec::new()), break_codes: None, cut_over: None };
        let report = run(&g, &layout, &copy, &work, &Settings::default(), &model, "stand-in", &hooks()).unwrap();
        assert!(model.asked.lock().unwrap().is_empty(), "nothing is asked again");
        assert!(!report.review.iter().any(|r| r.kept_source));
        assert_eq!(line(&copy, 1), "\\F\\N<Aki>Home already?");
    }

    #[test]
    fn copied_scenes_and_repeated_lines_are_asked_for_once_and_in_story_order() {
        let root = crate::source::tests_scratch("job-repeats");
        let long: Vec<(&str, String)> = (1..=12).map(|i| ("", format!("波の音が{i}回した。"))).collect();
        let g = game_of(&root, &[long.clone(), long.clone(), vec![("ソラ", "波の音が3回した。".into()), ("ソラ", "薬草をどうぞ。".into())]]);
        let (copy, work) = (root.join("copy"), root.join("work"));
        let model = Stand { asked: Mutex::new(Vec::new()), break_codes: None, cut_over: None };
        let report = run(&g, &Layout::Loose { data: "www/data".into() }, &copy, &work, &Settings::default(), &model, "stand-in", &hooks()).unwrap();
        assert_eq!(report.translated, report.lines);
        let asked: Vec<Value> = model.asked.lock().unwrap().iter().map(|a| serde_json::from_str(a).unwrap()).collect();
        // one context question: the copied scene once, the small one with it
        let context: Vec<&Value> = asked.iter().filter(|a| a.get("scenes").is_some()).collect();
        assert_eq!(context.len(), 1);
        assert_eq!(context[0]["scenes"].as_array().unwrap().iter().map(|s| s["lines"].as_array().unwrap().len()).collect::<Vec<_>>(), [12, 2]);
        // the lines in the order they are said, ten after nine
        let batch = asked.iter().find(|a| a["lines"].as_array().is_some_and(|l| l.len() == 12)).unwrap();
        let order: Vec<String> = batch["lines"].as_array().unwrap().iter().map(|l| l["text"].as_str().unwrap().to_string()).collect();
        assert_eq!(order, long.iter().map(|l| l.1.clone()).collect::<Vec<_>>());
        // the same words from someone else are a line of their own
        let third = asked.iter().filter(|a| a.get("scenes").is_none()).flat_map(|a| a["lines"].as_array().unwrap().clone()).filter(|l| l["text"] == "波の音が3回した。").count();
        assert_eq!(third, 2);
        // an item's name is a fixed term in the dialogue
        assert!(asked.iter().any(|a| a["glossary"]["薬草"] == "EN"));
        // the copied scene is translated too
        let map = fs::read_to_string(copy.join("www/data/Map001.json")).unwrap();
        assert!(!rpgm::japanese(&map.replace("ソラ", "")), "{map}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn lines_the_context_answer_passes_over_are_asked_for_again() {
        /// Answers the context question for at most four lines in five,
        /// and for only one line of a question over twenty lines.
        struct Lazy(Stand);
        impl Model for Lazy {
            fn ask(&self, system: &str, user: &str, schema: &Value, most: u32) -> Result<Value, String> {
                let mut v = self.0.ask(system, user, schema, most)?;
                if let Some(l) = v["lines"].as_array_mut() {
                    let n = l.len();
                    l.truncate(if n > 20 { 1 } else { n - n / 5 });
                }
                Ok(v)
            }
        }
        let root = crate::source::tests_scratch("job-lazy");
        let g = game_of(&root, &[(1..=30).map(|i| ("", format!("鐘が{i}回鳴った。"))).collect()]);
        let work = root.join("work");
        let model = Lazy(Stand { asked: Mutex::new(Vec::new()), break_codes: None, cut_over: None });
        run(&g, &Layout::Loose { data: "www/data".into() }, &root.join("copy"), &work, &Settings::default(), &model, "stand-in", &hooks()).unwrap();
        let ctx: ContextCache = load(&work.join("context.json"));
        let sc = ctx.scenes.values().next().unwrap();
        assert_eq!(sc.lines.len(), 30, "every line has its hints");
        assert!(!sc.summary.is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_long_scene_is_read_in_parts_each_told_what_came_before() {
        let root = crate::source::tests_scratch("job-long");
        let g = game_of(&root, &[(1..=90).map(|i| ("", format!("星が{i}個見えた。"))).collect()]);
        let model = Stand { asked: Mutex::new(Vec::new()), break_codes: None, cut_over: None };
        run(&g, &Layout::Loose { data: "www/data".into() }, &root.join("copy"), &root.join("work"), &Settings::default(), &model, "stand-in", &hooks()).unwrap();
        let asked: Vec<Value> = model.asked.lock().unwrap().iter().map(|a| serde_json::from_str(a).unwrap()).filter(|a: &Value| a.get("scenes").is_some()).collect();
        assert_eq!(asked.len(), 3);
        assert!(asked[0].get("just_before").is_none());
        assert_eq!(asked[1]["just_before"].as_array().unwrap().last().unwrap(), &json!({ "text": "星が40個見えた。", "speaker": "Aki" }));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn hints_name_everyone_one_way_and_nobody_talks_to_themselves() {
        let cast = BTreeMap::from([("ソラ".to_string(), CastEntry { name: "ソラ".into(), english: "Sora".into(), aliases: vec!["姉さん".into()], ..Default::default() })]);
        let forms = one_form(&cast);
        let tidy = |a: &str, b: &str| {
            let mut h = (a.to_string(), b.to_string(), String::new());
            tidy_hints(&mut h, &forms);
            (h.0, h.1)
        };
        assert_eq!(tidy("ソラ", "Aki"), ("Sora".into(), "Aki".into()));
        assert_eq!(tidy("姉さん", "sora"), ("Sora".into(), String::new()));
        assert_eq!(tidy("narration", "Sora"), ("narration".into(), String::new()));
    }

    #[test]
    fn starting_over_asks_for_everything_and_keeps_what_a_person_corrected() {
        let root = crate::source::tests_scratch("job-over");
        let g = game(&root);
        let (copy, work) = (root.join("copy"), root.join("work"));
        let go = || {
            let model = Stand { asked: Mutex::new(Vec::new()), break_codes: None, cut_over: None };
            run(&g, &Layout::Loose { data: "www/data".into() }, &copy, &work, &Settings::default(), &model, "stand-in", &hooks()).unwrap();
            model.asked.lock().unwrap().len()
        };
        assert!(!started(&work));
        let first = go();
        assert!(started(&work));
        assert_eq!(go(), 0, "all of it is kept");
        let mut c = cast(&work);
        c.insert("ソラ".into(), CastEntry { name: "ソラ".into(), english: "Sky".into(), fixed: true, ..Default::default() });
        save(&work.join("cast.json"), &c).unwrap();
        start_over(&work).unwrap();
        assert!(!started(&work));
        assert_eq!(cast(&work).keys().collect::<Vec<_>>(), ["ソラ"]);
        // the earlier work is set aside whole, and the copy is still there
        let aside = fs::read_dir(&work).unwrap().flatten().map(|e| e.path()).find(|p| p.is_dir()).unwrap();
        assert!(aside.join("translations.json").is_file() && aside.join("cast.json").is_file());
        assert!(copy.join("www/data/Map001.json").is_file());
        assert_eq!(go(), first, "everything is asked again");
        assert_eq!(cast(&work)["ソラ"].english, "Sky");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_name_written_over_speech_is_the_speaker() {
        assert_eq!(named_in_text("ソラ\n「おはよう。」").as_deref(), Some("ソラ"));
        assert_eq!(named_in_text("\\C[2]【村長】\\C[0]\n「おお、来たか。」").as_deref(), Some("村長"));
        assert_eq!(named_in_text("静かだ。\n「誰かいる？」"), None);
        assert_eq!(named_in_text("ソラは笑った。"), None);
    }

    #[test]
    fn scenes_worked_on_side_by_side_give_what_one_at_a_time_gives() {
        let root = crate::source::tests_scratch("job-workers");
        let g = game(&root);
        let layout = Layout::Loose { data: "www/data".into() };
        let mut out = Vec::new();
        for workers in [1, 3] {
            let (copy, work) = (root.join(format!("copy-{workers}")), root.join(format!("work-{workers}")));
            let model = Stand { asked: Mutex::new(Vec::new()), break_codes: Some("二度"), cut_over: None };
            let settings = Settings { workers, ..Settings::default() };
            let report = run(&g, &layout, &copy, &work, &settings, &model, "stand-in", &hooks()).unwrap();
            let map = fs::read(copy.join("www/data/Map001.json")).unwrap();
            let mut asked = model.asked.lock().unwrap().clone();
            asked.sort();
            out.push((report.translated, report.review.len(), map, asked));
        }
        assert_eq!(out[0], out[1]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_game_is_understood_translated_checked_and_copied() {
        let root = crate::source::tests_scratch("job");
        let g = game(&root);
        let layout = Layout::Loose { data: "www/data".into() };
        let copy = root.join("game (English)");
        let work = root.join("work");
        let model = Stand { asked: Mutex::new(Vec::new()), break_codes: Some("二度"), cut_over: None };
        let h = hooks();
        let report = run(&g, &layout, &copy, &work, &Settings::default(), &model, "stand-in", &h).unwrap();
        // the copy holds the translation; the original does not
        let map: Value = serde_json::from_slice(&fs::read(copy.join("www/data/Map001.json")).unwrap()).unwrap();
        let list = map["events"][1]["pages"][0]["list"].as_array().unwrap();
        assert_eq!(list[1]["parameters"][0], "EN \\V[1]");
        assert_eq!(list[2]["parameters"][0], json!(["EN", "EN"]));
        assert_eq!(list[3]["parameters"][1], "EN");
        // the line whose code was dropped twice keeps its Japanese, and is reported
        assert!(list.iter().any(|c| c["parameters"][0].as_str().is_some_and(|s| s.contains("二度"))));
        assert_eq!(report.review.iter().filter(|r| r.kept_source).count(), 1);
        assert_eq!(report.lines, 8);
        assert_eq!(report.translated, 7);
        assert!(fs::read_to_string(g.join("www/data/Map001.json")).unwrap().contains("もう帰った"));
        let items: Value = serde_json::from_slice(&fs::read(copy.join("www/data/Items.json")).unwrap()).unwrap();
        assert_eq!(items[1]["name"], "EN");
        // the context reached the translator
        let asked = model.asked.lock().unwrap().clone();
        assert!(asked.iter().any(|a| a.contains("\"hints\"") && a.contains("Two friends")));
        // the cast was kept, with the speaker's English name in the glossary
        assert_eq!(cast(&work)["アキ"].english, "Aki");
        assert!(asked.iter().any(|a| a.contains("\"glossary\":{\"アキ\":\"Aki\"}")));
        // a second run asks again only for the line that kept its Japanese
        // (in its batch, then alone as its code is still dropped)
        let before = asked.len();
        run(&g, &layout, &copy, &work, &Settings::default(), &model, "stand-in", &h).unwrap();
        let second: Vec<String> = model.asked.lock().unwrap()[before..].to_vec();
        assert!(!second.is_empty() && second.iter().all(|a| a.contains("二度")), "{second:?}");
        let before = model.asked.lock().unwrap().len();
        // a cast entry corrected by hand: that scene is translated again, not the database
        let mut c = cast(&work);
        let aki = c.get_mut("アキ").unwrap();
        (aki.pronouns, aki.fixed) = ("she".into(), true);
        save(&work.join("cast.json"), &c).unwrap();
        run(&g, &layout, &copy, &work, &Settings::default(), &model, "stand-in", &h).unwrap();
        let again: Vec<String> = model.asked.lock().unwrap()[before..].to_vec();
        assert!(!again.is_empty() && again.iter().all(|a| a.contains("Map001")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_cancel_stops_and_keeps_what_was_done() {
        let root = crate::source::tests_scratch("cancel");
        let g = game(&root);
        let h = hooks();
        h.cancel.store(true, Ordering::SeqCst);
        let model = Stand { asked: Mutex::new(Vec::new()), break_codes: None, cut_over: None };
        let got = run(&g, &Layout::Loose { data: "www/data".into() }, &root.join("copy"), &root.join("work"), &Settings::default(), &model, "m", &h);
        assert!(got.is_err());
        assert_eq!(h.progress.lock().unwrap().stage, Stage::Cancelled);
        assert!(!root.join("copy").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn checks() {
        let u = Unit { id: "x".into(), kind: Kind::Choice, source: "\\V[1]個".into(), speaker: String::new(), face: String::new(), scene: "s".into(), route: vec![], order: 0 };
        assert_eq!(check(&u, "{1} of them").unwrap(), ("\\V[1] of them".to_string(), None));
        assert!(check(&u, "some").is_err());
        assert!(check(&u, "{1}\nx").is_err());
        assert!(check(&u, "\\V[1] of them").is_err());
        assert!(check(&u, "{1} 個").unwrap().1.is_some());
        // what an earlier run kept, written with the code itself
        assert_eq!(check_kept(&u, "\\V[1] of them").unwrap().0, "\\V[1] of them");
        assert!(check_kept(&u, "\\V[2] of them").is_err());
    }
}
