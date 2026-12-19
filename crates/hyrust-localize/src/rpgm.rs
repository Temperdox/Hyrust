//! RPG Maker MV and MZ: the text a player sees, read out of the game's
//! `data/*.json` with where each piece came from, and written back.
//!
//! What is read:
//! - event lists (maps' events, common events, troops' battle events):
//!   messages (101 then its 401 lines; MZ's speaker name is the 101's
//!   fifth value), choices (102, and the 402 "when" lines that repeat
//!   them), scrolling text (105 and 405), and the actor name, nickname
//!   and profile changes (320, 324, 325);
//! - the database: actors, classes, skills, items, weapons, armours,
//!   enemies and states (names, descriptions, messages);
//! - System.json's terms, types and title; maps' display names.
//!
//! Not read: scripts (355/655), plugin commands (356/357) and
//! `js/plugins.js`: their strings can be logic as well as text. They are
//! counted for the report.
//!
//! Every unit has an id that says exactly where it goes back. A message is
//! one unit (its lines joined by `\n`); written back it is wrapped again
//! to the window, and split into more windows when it no longer fits.

use std::collections::BTreeMap;

use serde_json::Value;

/// What a unit of text is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Message,
    Choice,
    Scroll,
    /// A name: of an actor, item, skill, map...
    Name,
    /// A description, profile, or a battle message.
    Description,
    /// A menu word or a system message.
    Term,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Unit {
    /// Where it goes back: `<file>|<path>`, e.g. `Map003.json|e/4/p/0/c/12`.
    pub id: String,
    pub kind: Kind,
    pub source: String,
    /// The speaker's name as the game gives it (MZ), empty if none.
    #[serde(default)]
    pub speaker: String,
    /// The face shown (`Actor1:3`), empty if none: a clue, not proof.
    #[serde(default)]
    pub face: String,
    /// The scene it is in: one event page, common event, battle page, or
    /// a part of the database.
    pub scene: String,
    /// Which branch it is on: one label for each choice or condition it is
    /// inside, outermost first. Lines on different branches are never
    /// context for each other.
    #[serde(default)]
    pub route: Vec<String>,
    /// Its place in its scene.
    pub order: u32,
}

/// Does it hold Japanese (kana or kanji)?
pub fn japanese(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xFF66..=0xFF9F))
}

/// How much of a game's text is Japanese, 0 to 1.
pub fn japanese_share(units: &[Unit]) -> f32 {
    let with: usize = units.iter().filter(|u| !u.source.trim().is_empty()).count();
    if with == 0 {
        return 0.0;
    }
    units.iter().filter(|u| japanese(&u.source)).count() as f32 / with as f32
}

/// The data files read, in the order scenes are numbered.
pub fn wanted(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    (n.starts_with("map") && n.ends_with(".json") && n != "mapinfos.json")
        || matches!(
            n.as_str(),
            "system.json" | "actors.json" | "classes.json" | "skills.json" | "items.json" | "weapons.json" | "armors.json" | "enemies.json" | "states.json" | "commonevents.json" | "troops.json"
        )
}

/// Every unit of one data file.
pub fn units_of(file: &str, json: &Value) -> Vec<Unit> {
    let mut out = Vec::new();
    let lower = file.to_ascii_lowercase();
    let push = |out: &mut Vec<Unit>, path: String, kind: Kind, source: &str, scene: &str| {
        if !source.trim().is_empty() {
            let order = out.iter().filter(|u: &&Unit| u.scene == scene).count() as u32;
            out.push(Unit { id: format!("{file}|{path}"), kind, source: source.to_string(), speaker: String::new(), face: String::new(), scene: scene.to_string(), route: Vec::new(), order });
        }
    };
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    match lower.as_str() {
        "system.json" => {
            let scene = "System";
            push(&mut out, "gameTitle".into(), Kind::Name, &s(&json["gameTitle"]), scene);
            push(&mut out, "currencyUnit".into(), Kind::Term, &s(&json["currencyUnit"]), scene);
            for list in ["elements", "skillTypes", "weaponTypes", "armorTypes", "equipTypes"] {
                for (i, v) in json[list].as_array().into_iter().flatten().enumerate() {
                    push(&mut out, format!("{list}/{i}"), Kind::Term, &s(v), scene);
                }
            }
            for list in ["basic", "commands", "params"] {
                for (i, v) in json["terms"][list].as_array().into_iter().flatten().enumerate() {
                    push(&mut out, format!("terms/{list}/{i}"), Kind::Term, &s(v), scene);
                }
            }
            if let Some(m) = json["terms"]["messages"].as_object() {
                for (k, v) in m {
                    push(&mut out, format!("terms/messages/{k}"), Kind::Term, &s(v), scene);
                }
            }
        }
        "commonevents.json" => {
            for (i, ev) in json.as_array().into_iter().flatten().enumerate() {
                if let Some(list) = ev["list"].as_array() {
                    list_units(file, &format!("{i}/list"), &format!("Common event {i}"), list, &mut out);
                }
            }
        }
        "troops.json" => {
            for (i, t) in json.as_array().into_iter().flatten().enumerate() {
                for (p, page) in t["pages"].as_array().into_iter().flatten().enumerate() {
                    if let Some(list) = page["list"].as_array() {
                        list_units(file, &format!("{i}/pages/{p}/list"), &format!("Troop {i} page {p}"), list, &mut out);
                    }
                }
            }
        }
        n if n.starts_with("map") => {
            let stem = file.trim_end_matches(".json");
            push(&mut out, "displayName".into(), Kind::Name, &s(&json["displayName"]), &format!("{stem} name"));
            for (e, ev) in json["events"].as_array().into_iter().flatten().enumerate() {
                for (p, page) in ev["pages"].as_array().into_iter().flatten().enumerate() {
                    if let Some(list) = page["list"].as_array() {
                        list_units(file, &format!("events/{e}/pages/{p}/list"), &format!("{stem} event {e} page {p}"), list, &mut out);
                    }
                }
            }
        }
        _ => {
            // the database: an array of records with null first
            let scene = file.trim_end_matches(".json").to_string();
            let fields: &[(&str, Kind)] = match lower.as_str() {
                "actors.json" => &[("name", Kind::Name), ("nickname", Kind::Name), ("profile", Kind::Description)],
                "classes.json" | "enemies.json" => &[("name", Kind::Name)],
                "skills.json" => &[("name", Kind::Name), ("description", Kind::Description), ("message1", Kind::Description), ("message2", Kind::Description)],
                "items.json" | "weapons.json" | "armors.json" => &[("name", Kind::Name), ("description", Kind::Description)],
                "states.json" => &[("name", Kind::Name), ("message1", Kind::Description), ("message2", Kind::Description), ("message3", Kind::Description), ("message4", Kind::Description)],
                _ => &[],
            };
            for (i, rec) in json.as_array().into_iter().flatten().enumerate() {
                for (f, kind) in fields {
                    push(&mut out, format!("{i}/{f}"), *kind, &s(&rec[*f]), &scene);
                }
            }
        }
    }
    out
}

/// The units of one event list.
fn list_units(file: &str, base: &str, scene: &str, list: &[Value], out: &mut Vec<Unit>) {
    let mut order = 0u32;
    // a label for each level of indent that is inside a branch
    let mut labels: Vec<String> = Vec::new();
    // the latest choice and condition at each indent, for the branches under them
    let mut choices: BTreeMap<u64, usize> = BTreeMap::new();
    let mut ifs: BTreeMap<u64, usize> = BTreeMap::new();
    let mut i = 0;
    while i < list.len() {
        let c = &list[i];
        let code = c["code"].as_u64().unwrap_or(0);
        let indent = c["indent"].as_u64().unwrap_or(0);
        let params = c["parameters"].as_array().cloned().unwrap_or_default();
        let route = |labels: &Vec<String>| labels.iter().take(indent as usize).cloned().collect::<Vec<_>>();
        let mut unit = |kind: Kind, path: String, source: String, speaker: String, face: String, route: Vec<String>| {
            if !source.trim().is_empty() {
                out.push(Unit { id: format!("{file}|{base}/{path}"), kind, source, speaker, face, scene: scene.to_string(), route, order });
                order += 1;
            }
        };
        match code {
            101 | 105 => {
                let (line_code, kind) = if code == 101 { (401, Kind::Message) } else { (405, Kind::Scroll) };
                let mut lines = Vec::new();
                let mut j = i + 1;
                while j < list.len() && list[j]["code"].as_u64() == Some(line_code) {
                    lines.push(list[j]["parameters"][0].as_str().unwrap_or("").to_string());
                    j += 1;
                }
                let (speaker, face) = if code == 101 {
                    let face = params.first().and_then(Value::as_str).unwrap_or("");
                    let index = params.get(1).and_then(Value::as_u64).unwrap_or(0);
                    (params.get(4).and_then(Value::as_str).unwrap_or("").to_string(), if face.is_empty() { String::new() } else { format!("{face}:{index}") })
                } else {
                    (String::new(), String::new())
                };
                unit(kind, i.to_string(), lines.join("\n"), speaker, face, route(&labels));
                i = j;
                continue;
            }
            102 => {
                choices.insert(indent, i);
                for (k, v) in params.first().and_then(Value::as_array).into_iter().flatten().enumerate() {
                    unit(Kind::Choice, format!("{i}/{k}"), v.as_str().unwrap_or("").to_string(), String::new(), String::new(), route(&labels));
                }
            }
            402 | 403 => {
                let at = choices.get(&indent).copied().unwrap_or(0);
                let which = if code == 402 { params.first().and_then(Value::as_u64).unwrap_or(0).to_string() } else { "cancel".into() };
                labels.truncate(indent as usize);
                labels.resize(indent as usize, String::new());
                labels.push(format!("choice {at}:{which}"));
            }
            111 => {
                ifs.insert(indent, i);
                labels.truncate(indent as usize);
                labels.resize(indent as usize, String::new());
                labels.push(format!("if {i}"));
            }
            411 => {
                let at = ifs.get(&indent).copied().unwrap_or(0);
                labels.truncate(indent as usize);
                labels.resize(indent as usize, String::new());
                labels.push(format!("else {at}"));
            }
            320 | 324 | 325 => {
                let what = match code {
                    320 => Kind::Name,
                    324 => Kind::Name,
                    _ => Kind::Description,
                };
                unit(what, format!("{i}/p1"), params.get(1).and_then(Value::as_str).unwrap_or("").to_string(), String::new(), String::new(), route(&labels));
            }
            _ => {}
        }
        i += 1;
    }
}

/// Japanese strings left alone because they may be logic: scripts and
/// plugin commands in the event lists. A count, for the report.
pub fn untouched_count(json: &Value) -> usize {
    let mut n = 0;
    walk_lists(json, &mut |list| {
        for c in list {
            if matches!(c["code"].as_u64(), Some(355 | 655 | 356 | 357 | 657)) {
                n += c["parameters"].as_array().into_iter().flatten().filter(|v| v.as_str().is_some_and(japanese)).count();
            }
        }
    });
    n
}

fn walk_lists(v: &Value, f: &mut dyn FnMut(&[Value])) {
    match v {
        Value::Object(m) => {
            if let Some(Value::Array(list)) = m.get("list")
                && list.first().is_some_and(|c| c.get("code").is_some())
            {
                f(list);
            }
            for x in m.values() {
                walk_lists(x, f);
            }
        }
        Value::Array(a) => {
            for x in a {
                walk_lists(x, f);
            }
        }
        _ => {}
    }
}

// ------------------------------------------------------------ writing back

/// How a message is fitted to the window: characters on a line with a
/// face and without, and lines a window.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub with_face: usize,
    pub without_face: usize,
    pub lines: usize,
}

impl Default for Window {
    /// MV and MZ's own window (816 wide, 28-point text): about 46
    /// characters of English beside a face and 56 without, four lines.
    fn default() -> Self {
        Self { with_face: 46, without_face: 56, lines: 4 }
    }
}

/// How wide text looks on a line: control codes take no room, except
/// those that put words in (a variable, a name), which are guessed.
pub fn shown_width(s: &str) -> usize {
    use crate::codes::Role;
    let mut w = 0;
    let mut last = 0;
    for c in crate::codes::find(s) {
        w += s[last..c.at.start].chars().count();
        let code = s[c.at.clone()].to_ascii_uppercase();
        w += match c.role {
            Role::Word if code.starts_with("\\V[") => 4,
            Role::Word if code.starts_with("\\G") => 1,
            Role::Word => 8,
            Role::Icon => 2,
            _ => 0,
        };
        last = c.at.end;
    }
    w + s[last..].chars().count()
}

/// Wrap `text` to `width`, keeping its own line breaks.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ').filter(|w| !w.is_empty()) {
            if !line.is_empty() && shown_width(&line) + 1 + shown_width(word) > width {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        lines.push(line);
    }
    lines
}

/// The game's control codes: `\V[1]`, `\N[2]`, `\C[3]`, `\I[4]`, `\{`, `\.` ...
pub fn codes_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\\[A-Za-z]+\[[^\]]*\]|\\[A-Za-z]+<[^>]*>|\\[{}.|!><^$\\]|\\[A-Za-z]+").unwrap_or_else(|_| unreachable!()))
}

/// A code that shows a name: the name box of the message plugins most MV
/// games use (YEP Message Core's `\N<name>`, `\NC<name>`, `\NR<name>` and
/// their kin). What is between the brackets is text for the player, not
/// part of the code.
fn name_tag_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?i)\\(N[CRDT]?[CR]?)<([^>]*)>").unwrap_or_else(|_| unreachable!()))
}

/// The names shown by `s`'s name box codes, in order.
pub fn tag_names(s: &str) -> Vec<String> {
    name_tag_re().captures_iter(s).map(|c| c[2].trim().to_string()).collect()
}

/// `s` without what its name box codes show.
pub fn without_tag_names(s: &str) -> String {
    name_tag_re().replace_all(s, "").into_owned()
}

/// `text` (a translation of `source`) with each name box code showing the
/// name `names` has for the one `source` shows there, so that a speaker is
/// called one thing all through the game. Left alone when the two do not
/// have the same name box codes.
pub fn with_names(source: &str, text: &str, names: &BTreeMap<String, String>) -> String {
    let from = tag_names(source);
    if from.is_empty() || from.len() != name_tag_re().find_iter(text).count() {
        return text.to_string();
    }
    let mut n = 0;
    name_tag_re()
        .replace_all(text, |c: &regex::Captures| {
            let to = names.get(&from[n]).filter(|t| !t.trim().is_empty());
            n += 1;
            match to {
                Some(to) => format!("\\{}<{}>", &c[1], to.trim()),
                None => c[0].to_string(),
            }
        })
        .into_owned()
}

/// The control codes of `s`, sorted (their order may change in another
/// language). A name box code is the code alone: the name it shows is
/// translated like any other text.
pub fn codes(s: &str) -> Vec<String> {
    let mut v: Vec<String> = codes_re()
        .find_iter(s)
        .map(|m| match name_tag_re().captures(m.as_str()) {
            Some(c) if c[0].len() == m.as_str().len() => format!("\\{}<>", c[1].to_ascii_uppercase()),
            _ => m.as_str().to_ascii_uppercase(),
        })
        .collect();
    v.sort();
    v
}

/// What happened writing a unit back, for the report.
#[derive(Clone, Debug, PartialEq)]
pub enum Wrote {
    Fine,
    /// The message took more windows than it did.
    MoreWindows(usize, usize),
}

/// Write `done` (unit id to its translation) into one data file. Gives
/// what each unit written back needs noting.
pub fn write_back(file: &str, json: &mut Value, done: &BTreeMap<String, String>, window: Window) -> Vec<(String, Wrote)> {
    let mut notes = Vec::new();
    let prefix = format!("{file}|");
    // by path, inside this file
    let mine: BTreeMap<&str, &String> = done.iter().filter_map(|(id, t)| id.strip_prefix(&prefix).map(|p| (p, t))).collect();
    if mine.is_empty() {
        return notes;
    }
    // the plain fields: set where the path points
    for (path, text) in &mine {
        if path.contains("/list/") {
            continue;
        }
        if let Some(slot) = pointer(json, path) {
            *slot = Value::String((*text).clone());
        }
    }
    // the event lists: grouped by list
    let mut lists: BTreeMap<String, Vec<(&str, &String)>> = BTreeMap::new();
    for (path, text) in &mine {
        if let Some(at) = path.find("/list/") {
            lists.entry(path[..at + 5].to_string()).or_default().push((&path[at + 6..], text));
        }
    }
    for (list_path, edits) in lists {
        let Some(Value::Array(list)) = pointer(json, &list_path) else { continue };
        // choices first (they change no command count), then the rest from
        // the bottom up so a change does not move what is above it
        let mut by_cmd: BTreeMap<usize, Vec<(&str, &String)>> = BTreeMap::new();
        for (rest, text) in edits {
            let cmd: usize = rest.split('/').next().and_then(|n| n.parse().ok()).unwrap_or(usize::MAX);
            by_cmd.entry(cmd).or_default().push((rest, text));
        }
        for (&i, parts) in by_cmd.iter().rev() {
            if i >= list.len() {
                continue;
            }
            let code = list[i]["code"].as_u64().unwrap_or(0);
            let indent = list[i]["indent"].clone();
            match code {
                101 | 105 => {
                    let Some((_, text)) = parts.first() else { continue };
                    let line_code = if code == 101 { 401 } else { 405 };
                    let mut j = i + 1;
                    while j < list.len() && list[j]["code"].as_u64() == Some(line_code) {
                        j += 1;
                    }
                    let old_windows = (j - i - 1).div_ceil(window.lines).max(1);
                    let face = code == 101 && list[i]["parameters"][0].as_str().is_some_and(|f| !f.is_empty());
                    let width = if face { window.with_face } else { window.without_face };
                    let lines = if code == 105 { text.split('\n').map(str::to_string).collect() } else { wrap(text, width) };
                    let pages: Vec<&[String]> = if code == 105 { vec![&lines[..]] } else { lines.chunks(window.lines).collect() };
                    let mut new_cmds = Vec::new();
                    for (p, page) in pages.iter().enumerate() {
                        if p == 0 || code == 101 {
                            new_cmds.push(list[i].clone());
                        }
                        for l in page.iter() {
                            new_cmds.push(serde_json::json!({ "code": line_code, "indent": indent, "parameters": [l] }));
                        }
                    }
                    if pages.len() > old_windows {
                        notes.push((format!("{prefix}{list_path}/{i}"), Wrote::MoreWindows(old_windows, pages.len())));
                    } else {
                        notes.push((format!("{prefix}{list_path}/{i}"), Wrote::Fine));
                    }
                    list.splice(i..j, new_cmds);
                }
                102 => {
                    // the options, and the "when" lines of this choice that repeat them
                    let mut set: BTreeMap<usize, String> = BTreeMap::new();
                    for (rest, text) in parts {
                        if let Some(k) = rest.split('/').nth(1).and_then(|k| k.parse().ok()) {
                            if let Some(slot) = list[i]["parameters"][0].get_mut(k) {
                                *slot = Value::String((*text).clone());
                            }
                            set.insert(k, (*text).clone());
                        }
                    }
                    let mut j = i + 1;
                    while j < list.len() {
                        let c = list[j]["code"].as_u64().unwrap_or(0);
                        if list[j]["indent"] == indent {
                            if c == 404 {
                                break;
                            }
                            if c == 402
                                && let Some(k) = list[j]["parameters"][0].as_u64()
                                && let Some(t) = set.get(&(k as usize))
                                && let Some(slot) = list[j]["parameters"].get_mut(1)
                            {
                                *slot = Value::String(t.clone());
                            }
                        }
                        j += 1;
                    }
                    notes.push((format!("{prefix}{list_path}/{i}"), Wrote::Fine));
                }
                320 | 324 | 325 => {
                    if let Some((_, text)) = parts.first()
                        && let Some(slot) = list[i]["parameters"].get_mut(1)
                    {
                        *slot = Value::String((*text).clone());
                    }
                }
                _ => {}
            }
        }
    }
    notes
}

/// Put the speakers' names (MZ's name box, a message's fifth value) into
/// every message of the file, translated as `names` has them.
pub fn rename_speakers(v: &mut Value, names: &BTreeMap<String, String>) {
    match v {
        Value::Object(m) => {
            if m.get("code").and_then(Value::as_u64) == Some(101)
                && let Some(Value::Array(p)) = m.get_mut("parameters")
                && let Some(slot) = p.get_mut(4)
                && let Some(to) = slot.as_str().and_then(|n| names.get(n))
            {
                *slot = Value::String(to.clone());
                return;
            }
            for x in m.values_mut() {
                rename_speakers(x, names);
            }
        }
        Value::Array(a) => {
            for x in a {
                rename_speakers(x, names);
            }
        }
        _ => {}
    }
}

/// The value at `a/b/0/c` in `v`.
fn pointer<'a>(v: &'a mut Value, path: &str) -> Option<&'a mut Value> {
    let mut at = v;
    for part in path.split('/') {
        at = match at {
            Value::Object(m) => m.get_mut(part)?,
            Value::Array(a) => a.get_mut(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map() -> Value {
        json!({
            "displayName": "灯台",
            "events": [null, {
                "pages": [{ "list": [
                    { "code": 101, "indent": 0, "parameters": ["Actor1", 2, 0, 2, "アキ"] },
                    { "code": 401, "indent": 0, "parameters": ["もう帰った？"] },
                    { "code": 401, "indent": 0, "parameters": ["\\V[1]個あるよ。"] },
                    { "code": 102, "indent": 0, "parameters": [["はい", "いいえ"], 1, 0, 2, 0] },
                    { "code": 402, "indent": 0, "parameters": [0, "はい"] },
                    { "code": 101, "indent": 1, "parameters": ["", 0, 0, 2, ""] },
                    { "code": 401, "indent": 1, "parameters": ["よかった。"] },
                    { "code": 0, "indent": 1, "parameters": [] },
                    { "code": 402, "indent": 0, "parameters": [1, "いいえ"] },
                    { "code": 355, "indent": 1, "parameters": ["$gameVariables.setValue(1, 'ねこ')"] },
                    { "code": 0, "indent": 1, "parameters": [] },
                    { "code": 404, "indent": 0, "parameters": [] },
                    { "code": 0, "indent": 0, "parameters": [] }
                ]}]
            }]
        })
    }

    #[test]
    fn a_maps_text_is_read_with_its_place_speaker_and_branch() {
        let units = units_of("Map001.json", &map());
        let ids: Vec<&str> = units.iter().map(|u| u.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "Map001.json|displayName",
                "Map001.json|events/1/pages/0/list/0",
                "Map001.json|events/1/pages/0/list/3/0",
                "Map001.json|events/1/pages/0/list/3/1",
                "Map001.json|events/1/pages/0/list/5",
            ]
        );
        let first = &units[1];
        assert_eq!((first.kind, first.source.as_str(), first.speaker.as_str(), first.face.as_str()), (Kind::Message, "もう帰った？\n\\V[1]個あるよ。", "アキ", "Actor1:2"));
        assert_eq!(units[4].route, ["choice 3:0"]);
        assert!(units[1].route.is_empty());
        assert_eq!(untouched_count(&map()), 1);
        assert!(japanese("もう") && !japanese("Already \\V[1]"));
    }

    #[test]
    fn translations_go_back_wrapped_with_choices_and_their_branches() {
        let mut m = map();
        let mut done = BTreeMap::new();
        let long = "Did Aki go home already? I waited by the lighthouse until the lamps were lit and the boats came in, and there are \\V[1] of them now, counted twice over to be sure of it, and then once more for luck.";
        done.insert("Map001.json|displayName".to_string(), "Lighthouse".to_string());
        done.insert("Map001.json|events/1/pages/0/list/0".to_string(), long.to_string());
        done.insert("Map001.json|events/1/pages/0/list/3/0".to_string(), "Yes".to_string());
        done.insert("Map001.json|events/1/pages/0/list/3/1".to_string(), "No".to_string());
        done.insert("Map001.json|events/1/pages/0/list/5".to_string(), "Good.".to_string());
        let notes = write_back("Map001.json", &mut m, &done, Window::default());
        assert_eq!(m["displayName"], "Lighthouse");
        let list = m["events"][1]["pages"][0]["list"].as_array().unwrap();
        // the long message is wrapped to the face width
        let lines: Vec<&str> = list.iter().take_while(|c| c["code"] != 102).filter(|c| c["code"] == 401).map(|c| c["parameters"][0].as_str().unwrap()).collect();
        assert!(lines.len() >= 4 && lines.iter().all(|l| shown_width(l) <= 46), "{lines:?}");
        assert_eq!(lines.join(" "), long);
        // more than four lines: a second window with the same face
        let headers = list.iter().take_while(|c| c["code"] != 102).filter(|c| c["code"] == 101).count();
        assert_eq!(headers, lines.len().div_ceil(4));
        assert!(notes.iter().any(|(_, w)| matches!(w, Wrote::MoreWindows(1, _))));
        // the choice and the "when" lines that repeat it
        let choice = list.iter().find(|c| c["code"] == 102).unwrap();
        assert_eq!(choice["parameters"][0], json!(["Yes", "No"]));
        let whens: Vec<&Value> = list.iter().filter(|c| c["code"] == 402).map(|c| &c["parameters"][1]).collect();
        assert_eq!(whens, [&json!("Yes"), &json!("No")]);
        assert!(list.iter().any(|c| c["code"] == 401 && c["parameters"][0] == "Good."));
        // the speaker's name box
        rename_speakers(&mut m, &BTreeMap::from([("アキ".to_string(), "Aki".to_string())]));
        let list = m["events"][1]["pages"][0]["list"].as_array().unwrap();
        assert!(list.iter().filter(|c| c["code"] == 101).all(|c| c["parameters"][4] == "Aki" || c["parameters"][4] == ""));
        assert_eq!(list[0]["parameters"][4], "Aki");
        // the script is untouched
        assert!(list.iter().any(|c| c["code"] == 355 && c["parameters"][0].as_str().unwrap().contains("ねこ")));
    }

    #[test]
    fn database_and_system_text() {
        let items = json!([null, { "name": "薬草", "description": "HPを回復する。", "price": 10 }]);
        let u = units_of("Items.json", &items);
        assert_eq!(u.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(), ["Items.json|1/name", "Items.json|1/description"]);
        let mut items = items;
        let done = BTreeMap::from([("Items.json|1/name".to_string(), "Herb".to_string())]);
        write_back("Items.json", &mut items, &done, Window::default());
        assert_eq!(items[1]["name"], "Herb");
        assert_eq!(items[1]["price"], 10);
        let system = json!({ "gameTitle": "灯台", "terms": { "basic": ["レベル", "Lv"], "commands": [null, "戦う"], "messages": { "victory": "%1の勝利！" } }, "elements": ["", "炎"] });
        let ids: Vec<String> = units_of("System.json", &system).into_iter().map(|u| u.id).collect();
        assert!(ids.contains(&"System.json|terms/messages/victory".to_string()) && ids.contains(&"System.json|elements/1".to_string()) && ids.contains(&"System.json|terms/commands/1".to_string()));
    }

    #[test]
    fn control_codes_are_counted_and_take_no_room() {
        assert_eq!(codes("\\C[2]Aki\\C[0] has \\V[1] \\{coins\\}"), ["\\C[0]", "\\C[2]", "\\V[1]", "\\{", "\\}"]);
        assert_eq!(shown_width("\\C[2]Aki\\C[0]"), 3);
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
    }

    #[test]
    fn a_name_box_code_shows_a_name_that_is_translated() {
        // the name changes, the code does not
        assert_eq!(codes("\\AA[1]\\F\\N<アキ>「もう帰った？」"), codes("\\AA[1]\\F\\N<Aki>\"Home already?\""));
        assert_ne!(codes("\\N<アキ>はい"), codes("Yes"));
        assert_eq!(codes("\\msgposx<3>"), ["\\MSGPOSX<3>"]);
        assert_eq!(tag_names("\\F\\N<アキ>はい\\nc<ソラ>"), ["アキ", "ソラ"]);
        assert_eq!(without_tag_names("\\N<アキ>Yes"), "Yes");
        let names = BTreeMap::from([("アキ".to_string(), "Aki".to_string())]);
        assert_eq!(with_names("\\F\\N<アキ>はい", "\\F\\N<AKI-san>Yes", &names), "\\F\\N<Aki>Yes");
        assert_eq!(with_names("\\N<ソラ>はい", "\\N<Sora>Yes", &names), "\\N<Sora>Yes");
        assert_eq!(with_names("\\N<アキ>はい", "Yes", &names), "Yes");
    }
}
