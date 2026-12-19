//! Moving from GameVault: a one-time import of its games into Nexus.
//!
//! GameVault keeps a SQLite database (`gamevault.db`, or one of its
//! backups) and a `covers` folder beside it. This reads the database with
//! `hyrust-sqlite` (it never writes to it) and copies the pictures in.
//!
//! What becomes what:
//! - a game's columns become the game's fields (`authors` the developers,
//!   `format` the engine, `installed_version` your version,
//!   `completion_status` progress, `walkthrough` the notes,
//!   `manual_fields` the fields set by hand);
//! - its tags, with GameVault's accepted aliases followed, become tags;
//! - each collection becomes a `collection:<name>` tag, and a collection
//!   whose members were put in an order keeps it (`positions`);
//! - the cover, the banner and the screenshots GameVault cached
//!   (`/covers/...`) are copied; web addresses are kept to be fetched later;
//! - `created_at` and `updated_at` are kept, so "Recently added" and
//!   "Recently updated" go in GameVault's order;
//! - GameVault's game library folder (its `/library`), when given, becomes
//!   Nexus's: `rel_path` is relative to it.
//!
//! Importing again brings the same games up to date (they are matched by
//! GameVault's id) rather than adding them twice.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use hyrust_core::now_ms;
use hyrust_sqlite::{Database, Row};

use crate::nexus::{CATEGORIES, PROGRESS, source_of, tags_from};
use crate::types::{Change, Game, GameRelease, GameVaultImport, GameVaultImportBody};
use crate::{Library, LibraryError, Result};

const PREFIX: &str = "gamevault:";

fn sqlite(e: hyrust_sqlite::SqliteError) -> LibraryError {
    match e {
        hyrust_sqlite::SqliteError::WalPresent => LibraryError::Invalid(
            "GameVault is still writing to that database (it has a -wal file beside it): \
             use one of GameVault's backups of it, or stop GameVault first"
                .into(),
        ),
        e => LibraryError::Invalid(format!("GameVault's database: {e}")),
    }
}

fn text(row: &Row, table: &hyrust_sqlite::TableInfo, col: &str) -> String {
    table
        .column(col)
        .ok()
        .and_then(|i| row.text(i).ok().flatten())
        .unwrap_or_default()
}

fn int(row: &Row, table: &hyrust_sqlite::TableInfo, col: &str) -> i64 {
    table.column(col).ok().and_then(|i| row.i64(i).ok().flatten()).unwrap_or(0)
}

fn real(row: &Row, table: &hyrust_sqlite::TableInfo, col: &str) -> f64 {
    table.column(col).ok().and_then(|i| row.f64(i).ok().flatten()).unwrap_or(0.0)
}

/// A JSON list of strings (or of objects with a `url`), as GameVault keeps
/// its lists.
fn strings(json: &str) -> Vec<String> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter_map(|v| match v {
            serde_json::Value::String(s) => Some(s),
            serde_json::Value::Object(o) => o.get("url").and_then(|u| u.as_str()).map(str::to_string),
            _ => None,
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Milliseconds since 1970 of GameVault's times
/// (`2026-11-27T10:20:30.123456Z`); None for anything else.
pub(crate) fn iso_ms(s: &str) -> Option<u64> {
    let s = s.trim();
    let num = |a: usize, b: usize| -> Option<i64> { s.get(a..b)?.parse().ok() };
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, sec) = if s.len() >= 19 { (num(11, 13)?, num(14, 16)?, num(17, 19)?) } else { (0, 0, 0) };
    let frac_ms = s
        .get(19..)
        .and_then(|r| r.strip_prefix('.'))
        .map(|r| r.chars().take_while(char::is_ascii_digit).chain("000".chars()).take(3).collect::<String>())
        .and_then(|f| f.parse::<i64>().ok())
        .unwrap_or(0);
    // offsets other than UTC: GameVault writes UTC only
    let yy = if mo <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy.rem_euclid(400);
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let ms = ((days * 86_400 + h * 3600 + mi * 60 + sec) * 1000) + frac_ms;
    u64::try_from(ms).ok()
}

/// An engine in Nexus's words, from GameVault's `format` (`rpgmaker-mv`,
/// `twine`, ...); what Nexus has no word for is kept as it is, `unknown`
/// as nothing.
fn engine(format: &str) -> String {
    let raw = format.trim().to_lowercase();
    let squeezed: String = raw.chars().filter(|c| !matches!(c, '\'' | ' ' | '-' | '.' | '_')).collect();
    match squeezed.as_str() {
        "" | "unknown" => String::new(),
        s if s.starts_with("rpgmaker") || s == "rpgm" => "rpgm".into(),
        "html" | "html5" | "twine" | "sugarcube" => "html".into(),
        "renpy" => "renpy".into(),
        "wolfrpg" | "wolf" => "wolf".into(),
        "tyrano" | "tyranobuilder" => "tyrano".into(),
        "unreal" | "unrealengine" | "ue4" | "ue5" => "unreal".into(),
        _ => raw,
    }
}

/// When each game was added, ms since 1970, by GameVault's id. GameVault
/// lists newest first and games added in the same moment (its first scan
/// adds hundreds in one second) in its table's order; Nexus breaks ties the
/// other way round, so games that share a moment are spread over as many
/// milliseconds, the first in the table the newest, never past the next
/// game's time.
fn added_times(found: &[(String, u64)]) -> HashMap<String, u64> {
    let mut by_time: BTreeMap<u64, Vec<&str>> = BTreeMap::new();
    for (id, ms) in found {
        by_time.entry(*ms).or_default().push(id);
    }
    let times: Vec<u64> = by_time.keys().copied().collect();
    let mut out = HashMap::new();
    for (i, (ms, ids)) in by_time.iter().enumerate() {
        let room = times.get(i + 1).map_or(u64::MAX, |next| next - ms - 1);
        let n = ids.len() as u64;
        for (k, id) in ids.iter().enumerate() {
            let spread = (n - 1 - k as u64).min(room);
            out.insert((*id).to_string(), ms + spread);
        }
    }
    out
}

/// Folders up to three deep in the game library, by their name in lower
/// case: where a game's folder went when GameVault's is no longer there.
fn folders_by_name(root: &Path) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let mut walk = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, rel, depth)) = walk.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            if !e.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let here = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            out.entry(name.to_lowercase()).or_default().push(here.clone());
            if depth < 2 {
                walk.push((e.path(), here, depth + 1));
            }
        }
    }
    out
}

/// GameVault's names for the fields a hand edit protects, as Nexus's.
fn hand_field(gv: &str) -> Option<&'static str> {
    Some(match gv {
        "title" => "title",
        "authors" => "developers",
        "description" => "description",
        "format" => "engine",
        "tags" => "tags",
        "thumbnail" => "cover",
        "version" => "version",
        _ => return None,
    })
}

/// Accepted aliases, chains followed: alias -> what it stands for.
fn aliases(db: &Database) -> HashMap<String, String> {
    let mut direct = HashMap::new();
    let Ok(t) = db.table("tag_aliases") else {
        return direct;
    };
    for row in db.scan(t).flatten() {
        if text(&row, t, "state") == "accepted" {
            direct.insert(text(&row, t, "alias"), text(&row, t, "canonical"));
        }
    }
    let mut out = HashMap::new();
    for alias in direct.keys() {
        let mut at = alias.clone();
        let mut seen = vec![at.clone()];
        while let Some(next) = direct.get(&at) {
            if seen.contains(next) {
                break;
            }
            seen.push(next.clone());
            at = next.clone();
        }
        out.insert(alias.clone(), at);
    }
    out
}

/// Why `path` cannot be read as GameVault's database, in words that say
/// what to do: `is_file` alone says "no file" for a folder the server may
/// not enter (the owner's GameVault folder, 2026-12-12) and for a folder.
fn not_a_database(path: &Path) -> Option<String> {
    let shown = path.display();
    match std::fs::metadata(path) {
        Ok(m) if m.is_dir() => {
            let inside = path.join("gamevault.db");
            Some(if inside.is_file() {
                format!("{shown} is a folder: give the database file in it, {}", inside.display())
            } else {
                format!("{shown} is a folder: give GameVault's database file (gamevault.db, or one of its backups)")
            })
        }
        Ok(m) if m.is_file() => match std::fs::File::open(path) {
            Ok(_) => None,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Some(format!("the server may not read {shown}: let the account it runs as read the file")),
            Err(e) => Some(format!("{shown} cannot be opened: {e}")),
        },
        Ok(_) => Some(format!("{shown} is not a file")),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Some(format!(
            "the server may not look inside {}: let the account it runs as read that folder",
            path.parent().map_or(shown.to_string(), |p| p.display().to_string())
        )),
        Err(_) => Some(format!("no file at {shown}")),
    }
}

impl Library {
    /// Import GameVault's games (see the module's notes).
    pub fn import_gamevault(&self, body: &GameVaultImportBody, client: Option<&str>) -> Result<GameVaultImport> {
        let db_path = PathBuf::from(body.db.trim());
        if let Some(why) = not_a_database(&db_path) {
            return Err(LibraryError::Invalid(why));
        }
        let covers = match body.covers.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => PathBuf::from(c),
            None => db_path.parent().map(|p| p.join("covers")).unwrap_or_default(),
        };
        let library = body.library.as_deref().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from);
        if let Some(l) = &library {
            if !l.is_absolute() {
                return Err(LibraryError::Invalid(format!("GameVault's game library folder must be a full path on the server, not {}", l.display())));
            }
            if !l.is_dir() {
                return Err(LibraryError::Invalid(format!("{} is not a folder the server can open", l.display())));
            }
        }
        let db = Database::open(&db_path).map_err(sqlite)?;
        let games_t = db.table("games").map_err(sqlite)?;
        let mut report = GameVaultImport::default();
        let aliases = aliases(&db);

        // tags and collections by GameVault's game id
        let mut tags: HashMap<String, Vec<String>> = HashMap::new();
        if let Ok(t) = db.table("game_tags") {
            for row in db.scan(t) {
                match row {
                    Ok(row) => {
                        let tag = text(&row, t, "tag");
                        let tag = aliases.get(&tag).cloned().unwrap_or(tag);
                        tags.entry(text(&row, t, "game_id")).or_default().push(tag);
                    }
                    Err(e) => report.problems.push(format!("a tag: {e}")),
                }
            }
        }
        let mut names: HashMap<String, String> = HashMap::new();
        if let Ok(t) = db.table("collections") {
            for row in db.scan(t).flatten() {
                names.insert(text(&row, t, "id"), text(&row, t, "name"));
            }
        }
        report.collections = names.len() as u64;
        // collection name -> (game id, place)
        let mut members: HashMap<String, Vec<(String, i64)>> = HashMap::new();
        if let Ok(t) = db.table("collection_members") {
            for row in db.scan(t).flatten() {
                if let Some(name) = names.get(&text(&row, t, "collection_id")) {
                    members.entry(name.clone()).or_default().push((text(&row, t, "game_id"), int(&row, t, "idx")));
                }
            }
        }
        let mut positions: HashMap<String, BTreeMap<String, u32>> = HashMap::new();
        for (name, list) in &members {
            let tag = format!("collection:{name}");
            for (game, _) in list {
                tags.entry(game.clone()).or_default().push(tag.clone());
            }
            // an order only where one was set: not every place 0
            if list.iter().any(|(_, idx)| *idx != 0) {
                report.ordered_collections += 1;
                let mut sorted = list.clone();
                sorted.sort_by_key(|(_, idx)| *idx);
                let key = crate::nexus::clean_tag(&tag).and_then(|t| t.split_once(':').map(|(_, n)| n.to_string())).unwrap_or_else(|| name.to_lowercase());
                for (place, (game, _)) in sorted.into_iter().enumerate() {
                    positions.entry(game).or_default().insert(key.clone(), u32::try_from(place).unwrap_or(u32::MAX));
                }
            }
        }

        if let Some(l) = &library {
            let mut s = self.nexus_settings_kept()?;
            s.library = l.to_string_lossy().into_owned();
            self.set_nexus_settings(s)?;
        }
        let root = self.game_library_root()?;
        report.library = root.to_string_lossy().into_owned();
        let mut created = Vec::new();
        for row in db.scan(games_t).flatten() {
            if let Some(ms) = iso_ms(&text(&row, games_t, "created_at")) {
                created.push((text(&row, games_t, "id"), ms));
            }
        }
        let added_at = added_times(&created);
        let mut elsewhere: Option<HashMap<String, Vec<String>>> = None;
        let _one = self.games_write.lock().unwrap_or_else(|e| e.into_inner());
        let existing: HashMap<String, Game> = self
            .games_all()?
            .iter()
            .filter(|g| g.imported_from.starts_with(PREFIX))
            .map(|g| (g.imported_from.clone(), g.clone()))
            .collect();
        let deleted: std::collections::HashSet<String> = self.deleted_games()?.into_iter().filter(|d| d.bad).map(|d| d.imported_from).filter(|f| !f.is_empty()).collect();
        let mut changed = Vec::new();
        for row in db.scan(games_t) {
            let row = match row {
                Ok(r) => r,
                Err(e) => {
                    report.problems.push(format!("a game: {e}"));
                    continue;
                }
            };
            let t = games_t;
            report.games += 1;
            let gv_id = text(&row, t, "id");
            let title = text(&row, t, "title");
            if gv_id.is_empty() || title.trim().is_empty() {
                report.problems.push(format!("a game with no {}", if gv_id.is_empty() { "id" } else { "title" }));
                continue;
            }
            let from = format!("{PREFIX}{gv_id}");
            let before = existing.get(&from);
            // one you deleted from Nexus as bad is not imported again
            if before.is_none() && deleted.contains(&from) {
                continue;
            }
            let now = now_ms();
            let id = match before {
                Some(g) => g.id,
                None => self.allocate_game_id()?,
            };
            let added_ms = before.map(|g| g.added_ms).or_else(|| added_at.get(&gv_id).copied()).unwrap_or(now);
            let engine = engine(&text(&row, t, "format"));
            let category = text(&row, t, "category").to_lowercase();
            let progress = text(&row, t, "completion_status").to_lowercase();
            let version = text(&row, t, "version").trim().to_string();
            let updated = iso_ms(&text(&row, t, "updated_at")).unwrap_or(now);
            let mut hand: Vec<String> = Vec::new();
            for f in strings(&text(&row, t, "manual_fields")) {
                if let Some(h) = hand_field(&f)
                    && !hand.iter().any(|x| x == h)
                {
                    hand.push(h.to_string());
                }
            }
            let mut game = Game {
                id,
                title: title.trim().to_string(),
                developers: strings(&text(&row, t, "authors")),
                description: text(&row, t, "description"),
                engine,
                category: if CATEGORIES.contains(&category.as_str()) { category } else { "game".into() },
                progress: if PROGRESS.contains(&progress.as_str()) { progress } else { "not-started".into() },
                tags: tags_from(tags.get(&gv_id).map(Vec::as_slice).unwrap_or(&[])),
                rating: (real(&row, t, "rating") as f32).clamp(0.0, 5.0),
                favourite: int(&row, t, "favorite") != 0,
                disliked: int(&row, t, "bad") != 0,
                sources: {
                    let mut s: Vec<_> = Vec::new();
                    for u in strings(&text(&row, t, "source_urls")) {
                        let src = source_of(&u);
                        if !s.iter().any(|o: &crate::types::GameSource| o.url == src.url) {
                            s.push(src);
                        }
                    }
                    s
                },
                links: strings(&text(&row, t, "download_urls")),
                releases: if version.is_empty() {
                    Vec::new()
                } else {
                    vec![GameRelease { version: version.clone(), date_ms: None, notes: String::new(), seen_ms: updated, links: Vec::new() }]
                },
                version,
                your_version: text(&row, t, "installed_version").trim().to_string(),
                folder: text(&row, t, "rel_path"),
                size_bytes: u64::try_from(int(&row, t, "size_bytes")).unwrap_or(0),
                launch: text(&row, t, "launch_target"),
                play_seconds: u64::try_from(int(&row, t, "playtime_seconds")).unwrap_or(0),
                last_played_ms: iso_ms(&text(&row, t, "last_played_at")),
                notes: text(&row, t, "walkthrough"),
                hand_edited: hand,
                imported_from: from,
                positions: positions.remove(&gv_id).unwrap_or_default(),
                added_ms,
                updated_ms: updated,
                ..Default::default()
            };
            if !game.folder.trim().is_empty() {
                let there = crate::nexus_work::clean_folder_rel(&game.folder).is_ok_and(|rel| root.join(rel).is_dir());
                // moved since: the one folder of the same name elsewhere
                let name = game.folder.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
                let moved = if there || name.is_empty() {
                    None
                } else {
                    let found = elsewhere.get_or_insert_with(|| folders_by_name(&root));
                    match found.get(&name).map(Vec::as_slice) {
                        Some([only]) => Some(only.clone()),
                        _ => None,
                    }
                };
                if there {
                    report.folders_found += 1;
                } else if let Some(m) = moved {
                    game.folder = m;
                    report.folders_found += 1;
                    report.folders_moved += 1;
                } else {
                    report.folders_missing += 1;
                }
            }
            // pictures: the cover (or the banner when there is none), the
            // banner, then the screenshots
            let banner = text(&row, t, "banner");
            let mut cover = text(&row, t, "thumbnail");
            if cover.trim().is_empty() {
                cover = banner.clone();
            }
            game.cover = self.picture_in(&covers, id, "cover", &cover, &mut report);
            if banner.trim() != cover.trim() {
                game.banner = self.picture_in(&covers, id, "banner", &banner, &mut report);
            }
            for (n, shot) in strings(&text(&row, t, "gallery")).into_iter().enumerate().take(40) {
                let kept = self.picture_in(&covers, id, &format!("shot{n}"), &shot, &mut report);
                if !kept.is_empty() {
                    game.screenshots.push(kept);
                }
            }
            let json = serde_json::to_vec(&game).map_err(|e| LibraryError::Invalid(e.to_string()))?;
            let mut w = self.store.write()?;
            w.put_game(id, &json)?;
            w.commit()?;
            if before.is_some() {
                report.updated += 1;
            } else {
                report.added += 1;
            }
            changed.push(id);
        }
        if !changed.is_empty() {
            self.emit_by(Change::GamesChanged { ids: changed }, client);
        }
        Ok(report)
    }

    /// One of GameVault's pictures for a game: a cached one (`/covers/...`)
    /// copied in, giving its name here; a web address kept as it is; an
    /// empty string when there is none or it is gone.
    fn picture_in(&self, covers: &Path, game: u64, what: &str, value: &str, report: &mut GameVaultImport) -> String {
        let value = value.trim();
        if value.is_empty() {
            return String::new();
        }
        if value.starts_with("http://") || value.starts_with("https://") {
            report.pictures_remote += 1;
            return value.to_string();
        }
        let Some(rest) = value.strip_prefix("/covers/") else {
            report.pictures_missing += 1;
            return String::new();
        };
        if rest.split('/').any(|part| part.is_empty() || part == "." || part == "..") || rest.contains('\\') {
            report.pictures_missing += 1;
            return String::new();
        }
        let path = covers.join(rest);
        let bytes = match std::fs::metadata(&path) {
            Ok(m) if m.is_file() && m.len() <= 32 * 1024 * 1024 => std::fs::read(&path),
            _ => {
                report.pictures_missing += 1;
                return String::new();
            }
        };
        match bytes.map_err(LibraryError::from).and_then(|b| self.keep_game_image(game, what, &b)) {
            Ok(name) => {
                report.pictures += 1;
                name
            }
            Err(e) => {
                report.problems.push(format!("{value}: {e}"));
                String::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::GameSearch;

    #[test]
    fn engines_are_named_as_nexus_names_them() {
        for (gv, nexus) in [("rpgmaker-mv", "rpgm"), ("rpgmaker-vx", "rpgm"), ("twine", "html"), ("renpy", "renpy"), ("unknown", ""), ("exe", "exe"), ("Godot", "godot")] {
            assert_eq!(engine(gv), nexus, "{gv}");
        }
    }

    #[test]
    fn games_added_together_keep_gamevaults_order() {
        let found: Vec<(String, u64)> = [("a", 1000), ("b", 5000), ("c", 5000), ("d", 5000), ("e", 5001), ("f", 5001), ("g", 9000)]
            .iter()
            .map(|(id, ms)| ((*id).to_string(), *ms))
            .collect();
        let at = added_times(&found);
        let mut newest: Vec<&str> = found.iter().map(|(id, _)| id.as_str()).collect();
        newest.sort_by_key(|id| std::cmp::Reverse(at[*id]));
        // GameVault: newest first, a moment's games in its table's order;
        // e f spread (e first in the table, so newest); b c d have no
        // room before e's moment, so they stay tied
        assert_eq!(&newest[..3], ["g", "e", "f"]);
        assert_eq!((at["e"], at["f"]), (5002, 5001));
        assert_eq!((at["b"], at["c"], at["d"]), (5000, 5000, 5000));
        assert_eq!(at["a"], 1000);
        let spaced: Vec<(String, u64)> = [("x", 1000), ("y", 1000), ("z", 1000)].iter().map(|(id, ms)| ((*id).to_string(), *ms)).collect();
        let at = added_times(&spaced);
        assert_eq!((at["x"], at["y"], at["z"]), (1002, 1001, 1000));
    }

    #[test]
    fn times_are_read() {
        assert_eq!(iso_ms("1970-01-01T00:00:01.5Z"), Some(1500));
        assert_eq!(iso_ms("2026-11-27T10:20:30.123456Z"), Some(1_795_774_830_123));
        assert_eq!(iso_ms("nonsense"), None);
    }

    /// A made-up GameVault database (`tests/data/gamevault-sample.db`, made
    /// by `tests/data/make_gamevault_sample.py`): three games, aliases, an
    /// ordered collection and an unordered one, a cached cover.
    #[test]
    fn a_gamevault_database_comes_in_once() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("data");
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path().join("lib")).unwrap();
        // a folder given for the file says which file
        let said = lib.import_gamevault(&GameVaultImportBody { db: dir.path().to_string_lossy().into_owned(), covers: None, library: None }, None).unwrap_err().to_string();
        assert!(said.contains("is a folder"), "{said}");
        // the covers folder, as GameVault keeps it
        let covers = dir.path().join("covers");
        std::fs::create_dir_all(covers.join("g1")).unwrap();
        let mut png = Vec::new();
        image::RgbImage::new(4, 6).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        std::fs::write(covers.join("g1").join("abc.png"), &png).unwrap();
        // GameVault's game library, with the one game that has a folder
        let games = dir.path().join("gamevault-library");
        std::fs::create_dir_all(games.join("Ren'Py").join("First Game")).unwrap();
        let body = GameVaultImportBody {
            db: here.join("gamevault-sample.db").to_string_lossy().into_owned(),
            covers: Some(covers.to_string_lossy().into_owned()),
            library: Some(games.to_string_lossy().into_owned()),
        };
        let r = lib.import_gamevault(&body, None).unwrap();
        assert_eq!((r.folders_found, r.folders_missing), (1, 0), "{r:?}");
        assert_eq!(lib.nexus_settings().unwrap().library, games.to_string_lossy(), "GameVault's library became Nexus's");
        assert_eq!((r.games, r.added, r.updated), (3, 3, 0), "{r:?}");
        assert_eq!((r.pictures, r.pictures_remote, r.pictures_missing), (1, 1, 1), "{r:?}");
        assert_eq!((r.collections, r.ordered_collections), (2, 1));
        let all = lib.games_all().unwrap();
        let by = |t: &str| all.iter().find(|g| g.title == t).unwrap().clone();
        let one = by("First Game");
        assert_eq!(one.developers, ["Dev One"]);
        assert_eq!(one.engine, "renpy");
        assert_eq!((one.version.as_str(), one.your_version.as_str()), ("0.5", "0.4"));
        assert_eq!(one.progress, "in-progress");
        assert!(one.favourite && !one.disliked);
        assert_eq!(one.play_seconds, 3600);
        assert_eq!(one.sources[0].site, "f95");
        assert_eq!(one.sources[0].id, "12345");
        // the alias "sci_fi" -> "science fiction" followed; collections as tags
        assert!(one.tags.contains(&"science fiction".to_string()), "{:?}", one.tags);
        assert!(one.tags.contains(&"collection:favourite rpgs".to_string()));
        assert!(one.tags.contains(&"collection:later".to_string()));
        assert_eq!(one.hand_edited, ["title"]);
        assert!(lib.game_image(&one.cover).is_ok(), "the cached cover was copied");
        assert!(lib.game_library_folder(&one).is_ok(), "the game finds its folder");
        assert_eq!(one.added_ms, iso_ms("2026-02-01T00:00:00Z").unwrap());
        assert_eq!(one.updated_ms, iso_ms("2026-11-01T12:00:00Z").unwrap(), "GameVault's update time, not the import's");
        // newest first, as GameVault lists them
        let newest = lib.search_games(&GameSearch { sort: crate::types::GameSort::Added, descending: true, ..Default::default() }, &[]).unwrap();
        assert_eq!(newest.games.iter().map(|g| g.title.as_str()).collect::<Vec<_>>(), ["Second Game", "First Game", "Third Game"]);
        // the ordered collection keeps its order, the unordered none
        let two = by("Second Game");
        assert_eq!(one.positions.get("favourite rpgs"), Some(&1));
        assert_eq!(two.positions.get("favourite rpgs"), Some(&0));
        assert!(!one.positions.contains_key("later"));
        assert!(two.cover.starts_with("https://"), "a web cover is kept to fetch later");
        let sorted = lib
            .search_games(&GameSearch { terms: vec!["collection:favourite_rpgs".into()], sort: crate::types::GameSort::Collection, ..Default::default() }, &[])
            .unwrap();
        assert_eq!(sorted.games.iter().map(|g| g.title.as_str()).collect::<Vec<_>>(), ["Second Game", "First Game"]);
        // again: the same games, brought up to date
        let again = lib.import_gamevault(&body, None).unwrap();
        assert_eq!((again.added, again.updated), (0, 3));
        assert_eq!(lib.games_all().unwrap().len(), 3);
        assert_eq!(by("First Game").id, one.id);
    }
}
