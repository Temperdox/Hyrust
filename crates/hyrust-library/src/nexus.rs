//! Nexus, the game library: games kept beside the files, in the same
//! database (so backups hold them), with tags in the tag system's form.
//!
//! A game is one JSON record in the store's `games` table. There are a
//! few thousand at most, so a search reads them all (kept in memory until
//! the store next changes) and tests each: no index is needed.
//!
//! Tags work as they do for files. A search takes the same terms (`-` for
//! must not have, `*` for anything, `namespace:*`), and the content rules
//! and a key's "which files" hide games the same way they hide files:
//! [`Library::games_hidden_by`] takes the caller's hidden list. Collections
//! are `collection:<name>` tags.
//!
//! Pictures (covers, screenshots) are kept in `nexus/images/` under the
//! library root, named `<game>-<what>.<ext>`.

use std::path::PathBuf;
use std::sync::Arc;

use hyrust_core::{Mime, Tag, now_ms};
use hyrust_index::{Predicate, parse_term, tag_glob};

use crate::types::{
    Change, Game, GameBody, GameCard, GameList, GameSearch, GameSort, GameSource, GameTag,
};
use crate::{Library, LibraryError, Result};

/// Most games one search answers with.
const MOST_AT_ONCE: usize = 2_000;
/// The largest picture kept.
const LARGEST_PICTURE: usize = 32 * 1024 * 1024;

pub const PROGRESS: [&str; 5] = ["not-started", "in-progress", "finished", "on-hold", "dropped"];
pub const CATEGORIES: [&str; 5] = ["game", "comic", "animation", "asset", "mod"];

/// A tag as games keep it: the tag system's form, or None when it is not
/// a tag at all.
pub fn clean_tag(raw: &str) -> Option<String> {
    Tag::parse(raw).ok().map(|t| t.to_string())
}

/// `_` and a space are the same inside a tag, as in file searches.
fn same(text: &str) -> String {
    text.replace('_', " ")
}

/// Whether a game's tags (already put through [`same`]) answer a term.
fn answers(p: &Predicate, tags: &[String]) -> bool {
    match p {
        Predicate::Tag(t) => {
            let t = same(&t.to_string());
            tags.contains(&t)
        }
        Predicate::Namespace(ns) => {
            let ns = same(ns);
            tags.iter().any(|g| g.split_once(':').is_some_and(|(n, _)| n == ns))
        }
        Predicate::Wildcard(w) => tags.iter().any(|g| tag_glob(w, g)),
        Predicate::Not(inner) => !answers(inner, tags),
        Predicate::And(all) => all.iter().all(|p| answers(p, tags)),
        Predicate::Or(any) => any.iter().any(|p| answers(p, tags)),
        // the file searches' system: terms say nothing about a game
        Predicate::System(_) => false,
    }
}

fn tags_of(game: &Game) -> Vec<String> {
    game.tags.iter().map(|t| same(t)).collect()
}

/// The hidden list's terms that parse; one that does not hides nothing,
/// as for files.
fn hiding(hidden: &[String]) -> Vec<Predicate> {
    hidden.iter().filter_map(|t| parse_term(t).ok()).collect()
}

fn is_hidden(game: &Game, hiding: &[Predicate]) -> bool {
    if hiding.is_empty() {
        return false;
    }
    let tags = tags_of(game);
    hiding.iter().any(|p| answers(p, &tags))
}

pub(crate) fn card(g: &Game) -> GameCard {
    GameCard {
        id: g.id,
        title: g.title.clone(),
        cover: if g.cover.contains("://") { String::new() } else { g.cover.clone() },
        developer: g.developers.first().cloned().unwrap_or_default(),
        engine: g.engine.clone(),
        progress: g.progress.clone(),
        version: g.version.clone(),
        your_version: g.your_version.clone(),
        update: has_update(g),
        favourite: g.favourite,
        rating: g.rating,
        play_seconds: g.play_seconds,
        released_ms: g.releases.first().map(|r| r.seen_ms),
        installed: g.install.is_some(),
        installed_on: g.install.as_ref().map(|i| i.pc.clone()).unwrap_or_default(),
        installed_in: g.install.as_ref().map(|i| i.folder.clone()).unwrap_or_default(),
        // saves alone are no copy of the game
        archives: g.archives.iter().filter(|a| a.kind != "saves").count() as u32,
        has_folder: !g.folder.trim().is_empty(),
    }
}

/// The site offers a newer version than the one you have.
pub fn has_update(g: &Game) -> bool {
    !g.version.trim().is_empty() && !g.your_version.trim().is_empty() && newer(&g.version, &g.your_version)
}

/// Whether version `a` is newer than `b`: their numbers compared in turn
/// (0.10 after 0.9.1, Ch. 4 after Ch. 3, 2024-06-01 after 2024-05-30).
/// Without numbers in both, any difference counts.
pub fn newer(a: &str, b: &str) -> bool {
    let numbers = |v: &str| -> Vec<u64> { v.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).filter_map(|p| p.parse().ok()).collect() };
    let (x, y) = (numbers(a), numbers(b));
    if x.is_empty() || y.is_empty() {
        let norm = |v: &str| v.trim().trim_start_matches(['v', 'V']).to_lowercase();
        return norm(a) != norm(b);
    }
    x > y
}

/// The one collection a search is for, when it names exactly one.
fn one_collection(terms: &[String]) -> Option<String> {
    let mut found = terms.iter().filter_map(|t| {
        let t = Tag::parse(t).ok()?;
        (t.namespace() == "collection" && !t.subtag().contains('*')).then(|| same(t.subtag()))
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// A field a hand edit protects from reading the site.
const SITE_FIELDS: [&str; 8] = ["title", "developers", "description", "engine", "tags", "cover", "banner", "version"];

fn text_of(v: &str, longest: usize) -> String {
    v.trim().chars().take(longest).collect()
}

fn list_of(v: &[String], longest: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in v {
        let s = text_of(s, longest);
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// A place in a site's top list, not a tag: one or two digits, then a
/// space ("1 sailing"). "2d game" and "2dcg" are tags. No game keeps one
/// (the owner's rule, 2026-12-16).
pub(crate) fn ranked(tag: &str) -> bool {
    let digits = tag.bytes().take_while(u8::is_ascii_digit).count();
    (1..=2).contains(&digits) && tag.as_bytes().get(digits) == Some(&b' ')
}

pub(crate) fn tags_from(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = raw.iter().filter_map(|t| clean_tag(t)).filter(|t| !ranked(t)).collect();
    out.sort();
    out.dedup();
    out
}

fn check_choice(what: &str, v: &str, of: &[&str]) -> Result<String> {
    let v = v.trim().to_lowercase();
    if v.is_empty() || of.contains(&v.as_str()) {
        Ok(v)
    } else {
        Err(LibraryError::Invalid(format!("{what} is one of {}", of.join(", "))))
    }
}

/// The same page: the same address, or the same game on the same site.
pub(crate) fn same_page(a: &GameSource, b: &GameSource) -> bool {
    let key = |u: &str| u.trim().trim_end_matches('/').to_lowercase();
    key(&a.url) == key(&b.url) || (!a.id.is_empty() && a.site == b.site && a.id == b.id)
}

pub(crate) fn source_of(url: &str) -> GameSource {
    let url = url.trim().to_string();
    let (site, id) = site_of(&url);
    GameSource { site, id, url, checked_ms: None }
}

/// The site a page is on, and the game's id there. The id rules follow
/// GameVault's (`external_ids_from`), which the browser extension shares.
pub fn site_of(url: &str) -> (String, String) {
    let lower = url.to_lowercase();
    let after = |marker: &str| -> Option<&str> { lower.find(marker).map(|i| &url[i + marker.len()..]) };
    let digits = |s: &str| -> String { s.chars().take_while(char::is_ascii_digit).collect() };
    if lower.contains("f95zone.to/threads/") {
        // `threads/<slug>.<id>/` or `threads/<id>/`: the slug carries the
        // version, so only the number is the game's
        let rest = after("f95zone.to/threads/").unwrap_or("");
        let seg = rest.split(['/', '?', '#']).next().unwrap_or("");
        let id = seg.rsplit('.').next().map(digits).unwrap_or_default();
        return ("f95".into(), id);
    }
    if lower.contains("dlsite.com") {
        if let Some(rest) = after("/product_id/") {
            let id: String = rest.split(['/', '.', '?', '#']).next().unwrap_or("").to_uppercase();
            return ("dlsite".into(), id);
        }
        return ("dlsite".into(), String::new());
    }
    if lower.contains("tfgames.site") {
        if let Some(rest) = after("tfgames.site/game/") {
            return ("tfgames".into(), digits(rest));
        }
        if let Some(i) = lower.find("id=") {
            return ("tfgames".into(), digits(&url[i + 3..]));
        }
        return ("tfgames".into(), String::new());
    }
    if let Some(host_end) = lower.find(".itch.io") {
        let start = lower[..host_end].rfind("://").map_or(0, |i| i + 3);
        let dev = &lower[start..host_end];
        let game = lower[host_end + ".itch.io".len()..].trim_start_matches('/').split(['/', '?', '#']).next().unwrap_or("");
        let id = if game.is_empty() { String::new() } else { format!("{dev}/{game}") };
        return ("itch".into(), id);
    }
    ("web".into(), String::new())
}

impl Library {
    /// Every game, as stored, read again only after the store changed.
    pub fn games_all(&self) -> Result<Arc<Vec<Game>>> {
        let generation = self.store.generation();
        if let Some((g, games)) = self.games.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
            && *g == generation
        {
            return Ok(Arc::clone(games));
        }
        let rows = self.store.read()?.games()?;
        let mut games = Vec::with_capacity(rows.len());
        for (id, json) in rows {
            match serde_json::from_slice::<Game>(&json) {
                Ok(mut g) => {
                    g.id = id;
                    games.push(g);
                }
                Err(e) => tracing_warn(&format!("game {id} unreadable: {e}")),
            }
        }
        let games = Arc::new(games);
        *self.games.lock().unwrap_or_else(|e| e.into_inner()) = Some((generation, Arc::clone(&games)));
        Ok(games)
    }

    /// One game, if the hidden list lets the caller see it.
    pub fn game(&self, id: u64, hidden: &[String]) -> Result<Game> {
        let hiding = hiding(hidden);
        self.games_all()?
            .iter()
            .find(|g| g.id == id && !is_hidden(g, &hiding))
            .cloned()
            .ok_or(LibraryError::NoSuchGame(id))
    }

    /// The games a caller may see, counted for the statistics page, and
    /// when each was added.
    pub fn game_stats(&self, hidden: &[String]) -> Result<(hyrust_api_types::GameStats, Vec<u64>)> {
        let hiding = hiding(hidden);
        let mut s = hyrust_api_types::GameStats::default();
        let mut engines: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
        let mut added = Vec::new();
        for g in self.games_all()?.iter().filter(|g| !is_hidden(g, &hiding)) {
            // saves alone are no copy of the game
            let archives: Vec<&hyrust_api_types::GameArchive> = g.archives.iter().filter(|a| a.kind != "saves").collect();
            let folder = !g.folder.trim().is_empty();
            s.games += 1;
            s.installed += u64::from(g.install.is_some());
            s.kept += u64::from(folder || !archives.is_empty());
            s.archives += archives.len() as u64;
            s.archive_bytes += archives.iter().map(|a| a.size_bytes).sum::<u64>();
            s.folders += u64::from(folder);
            s.folder_bytes += if folder { g.size_bytes } else { 0 };
            s.played += u64::from(g.play_seconds > 0);
            s.play_seconds += g.play_seconds;
            s.favourites += u64::from(g.favourite);
            s.rated += u64::from(g.rating > 0.0);
            s.updates += u64::from(has_update(g));
            let engine = g.engine.trim();
            *engines.entry(if engine.is_empty() { "not known".to_string() } else { engine.to_string() }).or_default() += 1;
            added.push(g.added_ms);
        }
        s.engines = crate::activity::most_first(engines);
        (s.oldest_ms, s.newest_ms) = (added.iter().min().copied(), added.iter().max().copied());
        Ok((s, added))
    }

    /// The games a hidden list hides.
    pub fn games_hidden_by(&self, hidden: &[String]) -> Result<Vec<u64>> {
        let hiding = hiding(hidden);
        Ok(self.games_all()?.iter().filter(|g| is_hidden(g, &hiding)).map(|g| g.id).collect())
    }

    pub fn search_games(&self, req: &GameSearch, hidden: &[String]) -> Result<GameList> {
        let hiding = hiding(hidden);
        let terms: Vec<Predicate> = req
            .terms
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .map(parse_term)
            .collect::<std::result::Result<_, _>>()?;
        if terms.iter().any(|p| matches!(p, Predicate::System(_)) || matches!(p, Predicate::Not(i) if matches!(**i, Predicate::System(_)))) {
            return Err(LibraryError::Invalid("system: searches are for files, not games".into()));
        }
        let words: Vec<String> = req.text.split_whitespace().map(str::to_lowercase).collect();
        let all = self.games_all()?;
        let mut found: Vec<&Game> = all
            .iter()
            .filter(|g| {
                if (req.favourites && !g.favourite) || (req.updates && !has_update(g)) {
                    return false;
                }
                if !words.is_empty() {
                    let hay = format!("{} {}", g.title, g.developers.join(" ")).to_lowercase();
                    if !words.iter().all(|w| hay.contains(w.as_str())) {
                        return false;
                    }
                }
                let tags = tags_of(g);
                terms.iter().all(|p| answers(p, &tags)) && !hiding.iter().any(|p| answers(p, &tags))
            })
            .collect();
        let title = |g: &Game| g.title.to_lowercase();
        match req.sort {
            GameSort::Title => found.sort_by_cached_key(|g| title(g)),
            // ties (games imported in the same millisecond) in the order they came in
            GameSort::Added => found.sort_by_key(|g| (g.added_ms, g.id)),
            GameSort::Updated => found.sort_by_key(|g| (g.updated_ms, g.id)),
            GameSort::LastPlayed => found.sort_by_key(|g| g.last_played_ms.unwrap_or(0)),
            GameSort::PlayTime => found.sort_by_key(|g| g.play_seconds),
            GameSort::Rating => found.sort_by(|a, b| a.rating.total_cmp(&b.rating)),
            GameSort::Collection => match one_collection(&req.terms) {
                Some(c) => found.sort_by_key(|g| g.positions.get(&c).copied().unwrap_or(u32::MAX)),
                None => found.sort_by_cached_key(|g| title(g)),
            },
        }
        // every key above sorts smallest first: `descending` turns it round
        // (newest, most played, best rated first; titles Z to A). Until
        // 2026-12-13 this was reversed for all but titles and collections,
        // so "Recently added" showed the oldest games first.
        if req.descending {
            found.reverse();
        }
        let total = found.len();
        let limit = req.limit.unwrap_or(500).clamp(1, MOST_AT_ONCE);
        let games = found.into_iter().skip(req.offset).take(limit).map(card).collect();
        Ok(GameList { total, offset: req.offset, games })
    }

    /// Tags on the games the caller can see, most used first; `like`
    /// narrows them to those starting with it (any word of it), or with
    /// `-` in front, the same for excluding.
    pub fn game_tags(&self, like: &str, hidden: &[String], limit: usize) -> Result<Vec<GameTag>> {
        let hiding = hiding(hidden);
        let like = same(like.trim().trim_start_matches('-')).to_lowercase();
        let mut counts: std::collections::HashMap<&str, u64> = std::collections::HashMap::new();
        let all = self.games_all()?;
        for g in all.iter().filter(|g| !is_hidden(g, &hiding)) {
            for t in &g.tags {
                *counts.entry(t.as_str()).or_default() += 1;
            }
        }
        let matches = |t: &str| {
            if like.is_empty() {
                return true;
            }
            let t = same(t);
            t.starts_with(&like)
                || t.split_once(':').is_some_and(|(_, sub)| sub.starts_with(&like))
                || t.split([' ', ':']).any(|w| w.starts_with(&like))
        };
        let mut out: Vec<GameTag> = counts
            .into_iter()
            .filter(|(t, _)| matches(t))
            .map(|(t, count)| GameTag { tag: t.to_string(), count })
            .collect();
        out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tag.cmp(&b.tag)));
        out.truncate(limit.clamp(1, 1000));
        Ok(out)
    }

    /// Write a game (it keeps its id) and say so.
    pub(crate) fn put_game(&self, game: &Game, client: Option<&str>) -> Result<()> {
        let json = serde_json::to_vec(game).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_game(game.id, &json)?;
        w.commit()?;
        self.emit_by(Change::GamesChanged { ids: vec![game.id] }, client);
        Ok(())
    }

    pub(crate) fn allocate_game_id(&self) -> Result<u64> {
        let mut w = self.store.write()?;
        let id = w.allocate_game_id()?;
        w.commit()?;
        Ok(id)
    }

    /// A new game: a title is needed, the rest is as given.
    pub fn add_game(&self, body: &GameBody, client: Option<&str>) -> Result<Game> {
        let _one = self.games_write.lock().unwrap_or_else(|e| e.into_inner());
        let title = text_of(body.title.as_deref().unwrap_or(""), 300);
        if title.is_empty() {
            return Err(LibraryError::Invalid("a game needs a title".into()));
        }
        let now = now_ms();
        let mut game = Game { id: self.allocate_game_id()?, title, added_ms: now, updated_ms: now, ..Default::default() };
        apply(&mut game, body, false)?;
        self.put_game(&game, client)?;
        // added by hand: it is no longer a deleted game
        self.forget_deleted(&game.sources)?;
        Ok(game)
    }

    /// The games deleted from Nexus, as remembered (`delete_game`).
    pub fn deleted_games(&self) -> Result<Vec<hyrust_api_types::DeletedGame>> {
        let mut out = Vec::new();
        for (id, json) in self.store.read()?.deleted_games()? {
            if let Ok(mut d) = serde_json::from_slice::<hyrust_api_types::DeletedGame>(&json) {
                d.id = id;
                out.push(d);
            }
        }
        out.sort_by_key(|d| std::cmp::Reverse((d.deleted_ms, d.id)));
        Ok(out)
    }

    /// Forget that a game was deleted (by the id it had), so it can be
    /// added again as any other.
    pub fn forget_deleted_game(&self, id: u64) -> Result<bool> {
        let mut w = self.store.write()?;
        let gone = w.forget_deleted_game(id)?;
        w.commit()?;
        Ok(gone)
    }

    /// Mark a deleted game as bad (adding it again is refused), or not.
    /// `false`: no such deleted game.
    pub fn mark_deleted_game(&self, id: u64, bad: bool) -> Result<bool> {
        let Some(mut d) = self.deleted_games()?.into_iter().find(|d| d.id == id) else {
            return Ok(false);
        };
        d.bad = bad;
        let json = serde_json::to_vec(&d).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_deleted_game(id, &json)?;
        w.commit()?;
        Ok(true)
    }

    /// Which of these pages are a game you deleted as bad, spelled as
    /// given (as `games_having` says which are a game here).
    pub fn deleted_among(&self, urls: &[String]) -> Result<Vec<String>> {
        let deleted: Vec<_> = self.deleted_games()?.into_iter().filter(|d| d.bad).collect();
        Ok(urls.iter().filter(|u| { let s = source_of(u); deleted.iter().any(|d| d.sources.iter().any(|mine| same_page(mine, &s))) }).cloned().collect())
    }

    /// The game deleted as bad that had one of these pages, if there is one.
    pub fn deleted_having(&self, sources: &[GameSource]) -> Result<Option<hyrust_api_types::DeletedGame>> {
        if sources.is_empty() {
            return Ok(None);
        }
        Ok(self.deleted_games()?.into_iter().filter(|d| d.bad).find(|d| d.sources.iter().any(|mine| sources.iter().any(|s| same_page(mine, s)))))
    }

    /// Forget that the games with these pages were deleted.
    fn forget_deleted(&self, sources: &[GameSource]) -> Result<()> {
        let gone: Vec<u64> = self.deleted_games()?.iter().filter(|d| d.sources.iter().any(|mine| sources.iter().any(|s| same_page(mine, s)))).map(|d| d.id).collect();
        if gone.is_empty() {
            return Ok(());
        }
        let mut w = self.store.write()?;
        for id in gone {
            w.forget_deleted_game(id)?;
        }
        w.commit()?;
        Ok(())
    }

    /// A game added from its page's address, titled from the address until
    /// the page is read. A page a game here has already gives that game
    /// back instead (`true`). The page of a game you deleted as bad is
    /// refused (the error starts with `DELETED_GAME`) unless `again`.
    pub fn add_game_from_url(&self, url: &str, again: bool, client: Option<&str>) -> Result<(Game, bool)> {
        let url = url.trim();
        let parsed = url::Url::parse(url).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some());
        let Some(parsed) = parsed else {
            return Err(LibraryError::Invalid("a game's page address starts with http:// or https://".into()));
        };
        if !self.games_having(&[url.to_string()])?.is_empty() {
            let (site, id) = site_of(url);
            let key = |u: &str| u.trim().trim_end_matches('/').to_lowercase();
            let found = self.games_all()?.iter().find(|g| g.sources.iter().any(|s| key(&s.url) == key(url) || (!id.is_empty() && s.site == site && s.id == id))).cloned();
            if let Some(g) = found {
                return Ok((g, true));
            }
        }
        if !again && let Some(d) = self.deleted_having(&[source_of(url)])? {
            return Err(LibraryError::Invalid(format!("{}: \u{201c}{}\u{201d}, so it was not added. Add it anyway to bring its page back; its files are not brought back.", hyrust_api_types::DELETED_GAME, d.title)));
        }
        let body = GameBody {
            title: Some(title_from_address(&parsed)),
            sources: Some(vec![GameSource { url: url.to_string(), ..Default::default() }]),
            progress: Some("not-started".into()),
            category: Some("game".into()),
            ..Default::default()
        };
        Ok((self.add_game(&body, client)?, false))
    }

    /// Which of these pages (a game's source pages) a game here has
    /// already, spelled as given.
    pub fn games_having(&self, urls: &[String]) -> Result<Vec<String>> {
        let key = |u: &str| u.trim().trim_end_matches('/').to_lowercase();
        let all = self.games_all()?;
        let mine: std::collections::HashSet<String> = all.iter().flat_map(|g| g.sources.iter().map(|s| key(&s.url))).collect();
        let ids: std::collections::HashSet<(String, String)> = all.iter().flat_map(|g| g.sources.iter().filter(|s| !s.id.is_empty()).map(|s| (s.site.clone(), s.id.clone()))).collect();
        Ok(urls
            .iter()
            .filter(|u| {
                let (site, id) = site_of(u);
                mine.contains(&key(u)) || (!id.is_empty() && ids.contains(&(site, id)))
            })
            .cloned()
            .collect())
    }

    /// Keep a game from someone else's library (`SharedGame`) in this
    /// one: what describes it and where it is got, never their marks.
    /// A game here with one of its source pages already only gains what
    /// it lacked. Pictures that are names on the other server are left
    /// for the app to bring (cover, banner, screenshots); web addresses
    /// are kept, to be fetched by the next check. Their collections are
    /// theirs, so `collection:` tags stay behind.
    pub fn take_game(&self, from: &hyrust_api_types::SharedGame, client: Option<&str>) -> Result<hyrust_api_types::TakenGame> {
        let _one = self.games_write.lock().unwrap_or_else(|e| e.into_inner());
        let title = text_of(&from.title, 300);
        if title.is_empty() {
            return Err(LibraryError::Invalid("a game needs a title".into()));
        }
        let web = |p: &str| p.contains("://").then(|| text_of(p, 2000));
        let tags: Vec<String> = tags_from(&from.tags).into_iter().filter(|t| !t.starts_with("collection:")).collect();
        let sources: Vec<GameSource> = from.sources.iter().filter(|s| !s.url.trim().is_empty()).map(|s| source_of(&s.url)).collect();
        let key = |u: &str| u.trim().trim_end_matches('/').to_lowercase();
        let same = |a: &GameSource, b: &GameSource| key(&a.url) == key(&b.url) || (!a.id.is_empty() && a.site == b.site && a.id == b.id);
        let all = self.games_all()?;
        let found = all.iter().find(|g| g.sources.iter().any(|mine| sources.iter().any(|s| same(mine, s)))).cloned();
        let (mut game, new) = match found {
            Some(g) => (g, false),
            None => {
                // one you deleted as bad is not kept again unasked
                if let Some(d) = self.deleted_having(&sources)? {
                    return Err(LibraryError::Invalid(format!("{}: \u{201c}{}\u{201d}, so it was not kept. To have it back, add it by its page's address (Add game).", hyrust_api_types::DELETED_GAME, d.title)));
                }
                let now = now_ms();
                (Game { id: self.allocate_game_id()?, title: title.clone(), added_ms: now, updated_ms: now, progress: "not-started".into(), ..Default::default() }, true)
            }
        };
        let fill = |mine: &mut String, theirs: &str, longest: usize| {
            if mine.trim().is_empty() {
                *mine = text_of(theirs, longest);
            }
        };
        fill(&mut game.description, &from.description, 100_000);
        fill(&mut game.engine, &from.engine.to_lowercase(), 40);
        fill(&mut game.version, &from.version, 80);
        if game.category.is_empty() {
            game.category = check_choice("category", &from.category, &CATEGORIES).unwrap_or_default();
        }
        if game.developers.is_empty() {
            game.developers = list_of(&from.developers, 200);
        }
        for t in tags {
            if !game.tags.contains(&t) {
                game.tags.push(t);
            }
        }
        game.tags.sort();
        for src in sources {
            if !game.sources.iter().any(|mine| same(mine, &src)) {
                game.sources.push(src);
            }
        }
        for l in list_of(&from.links, 2000) {
            if !game.links.contains(&l) {
                game.links.push(l);
            }
        }
        for r in &from.releases {
            if !r.version.trim().is_empty() && !game.releases.iter().any(|m| m.version == r.version) {
                game.releases.push(r.clone());
            }
        }
        game.releases.sort_by_key(|r| std::cmp::Reverse(r.seen_ms));
        if game.cover.is_empty() {
            game.cover = web(&from.cover).unwrap_or_default();
        }
        if game.banner.is_empty() {
            game.banner = web(&from.banner).unwrap_or_default();
        }
        if game.screenshots.is_empty() {
            game.screenshots = from.screenshots.iter().filter_map(|p| web(p)).take(60).collect();
        }
        game.updated_ms = now_ms();
        self.put_game(&game, client)?;
        Ok(hyrust_api_types::TakenGame { game, new })
    }

    /// Change what the body gives. Site fields changed here are marked as
    /// set by hand, so reading the site leaves them alone.
    pub fn edit_game(&self, id: u64, body: &GameBody, hidden: &[String], client: Option<&str>) -> Result<Game> {
        let _one = self.games_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut game = self.game(id, hidden)?;
        apply(&mut game, body, true)?;
        game.updated_ms = now_ms();
        self.put_game(&game, client)?;
        Ok(game)
    }

    /// Delete a game: its files in the game library, its archives and saves
    /// on the server, its pictures and its page all go. What it was (title,
    /// developers, source pages) is remembered; marked `bad`, it is not
    /// added again unasked (`deleted_having`). Its files go first: when
    /// they cannot be deleted the game stays. A game marked Disliked (the
    /// "bad" mark) is deleted as bad whatever is asked.
    pub fn delete_game(&self, id: u64, bad: bool, hidden: &[String], client: Option<&str>) -> Result<bool> {
        let _one = self.games_write.lock().unwrap_or_else(|e| e.into_inner());
        let game = self.game(id, hidden)?;
        let bad = bad || game.disliked;
        self.delete_game_files(&game)?;
        let record = hyrust_api_types::DeletedGame {
            id,
            title: game.title.clone(),
            developers: game.developers.clone(),
            sources: game.sources.iter().map(|s| GameSource { checked_ms: None, ..s.clone() }).collect(),
            imported_from: game.imported_from.clone(),
            deleted_ms: now_ms(),
            bad,
        };
        let json = serde_json::to_vec(&record).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let existed = {
            let mut w = self.store.write()?;
            let existed = w.delete_game(id)?;
            w.put_deleted_game(id, &json)?;
            w.commit()?;
            existed
        };
        self.drop_game_tasks(id);
        for name in [&game.cover, &game.banner].into_iter().chain(game.screenshots.iter()) {
            if let Ok(path) = self.game_image(name) {
                let _ = std::fs::remove_file(path);
            }
        }
        self.emit_by(Change::GamesChanged { ids: vec![id] }, client);
        Ok(existed)
    }

    /// Empty Nexus to import again: every game, every task and every
    /// picture Nexus keeps goes. Settings, archives and game folders stay.
    /// Returns (games, tasks, pictures) removed. For the CLI, with the
    /// daemon stopped.
    pub fn clear_games(&self) -> Result<(u64, u64, u64)> {
        let _one = self.games_write.lock().unwrap_or_else(|e| e.into_inner());
        let (games, tasks) = {
            let r = self.store.read()?;
            (r.games()?, r.nexus_tasks()?)
        };
        let mut w = self.store.write()?;
        for (id, _) in &games {
            w.delete_game(*id)?;
        }
        for (id, _) in &tasks {
            w.delete_nexus_task(*id)?;
        }
        w.commit()?;
        let mut pictures = 0;
        if let Ok(dir) = std::fs::read_dir(self.game_images_dir()) {
            for entry in dir.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                // only what Nexus names: its pictures and their hidden
                // JPEG copies and half-written files
                let ours = name.len() <= 110 && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
                if ours && entry.file_type().is_ok_and(|t| t.is_file()) && std::fs::remove_file(entry.path()).is_ok() {
                    pictures += 1;
                }
            }
        }
        self.emit(Change::GamesChanged { ids: games.iter().map(|(id, _)| *id).collect() });
        Ok((games.len() as u64, tasks.len() as u64, pictures))
    }

    /// Where Nexus keeps its pictures.
    pub fn game_images_dir(&self) -> PathBuf {
        match self.nexus_settings_kept() {
            Ok(s) if !s.images.trim().is_empty() => PathBuf::from(s.images.trim()),
            _ => self.root().join("nexus").join("images"),
        }
    }

    /// A picture Nexus keeps, by its name (never a path).
    pub fn game_image(&self, name: &str) -> Result<PathBuf> {
        let ok = !name.is_empty()
            && name.len() <= 100
            && !name.starts_with('.')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        if !ok {
            return Err(LibraryError::Invalid(format!("no picture {name:?}")));
        }
        let path = self.game_images_dir().join(name);
        if !path.is_file() {
            return Err(LibraryError::Invalid(format!("no picture {name:?}")));
        }
        Ok(path)
    }

    /// A picture's bytes and its type, by its name. An AVIF (what F95zone
    /// and GameVault's covers often are) is handed out as a JPEG copy made
    /// once with ffmpeg and kept beside it (`.<name>.jpg`, never listed):
    /// the desktop app cannot decode AVIF. Without ffmpeg, as it is.
    pub fn game_image_bytes(&self, name: &str) -> Result<(Vec<u8>, String)> {
        let path = self.game_image(name)?;
        let bytes = std::fs::read(&path)?;
        let mime = hyrust_media::sniff::detect_mime(&bytes);
        if matches!(mime, Mime::ImageAvif | Mime::ImageAvifSequence)
            && let Some(jpeg) = self.avif_as_jpeg(&path, name)
        {
            return Ok((jpeg, "image/jpeg".into()));
        }
        Ok((bytes, mime.mime_type().to_string()))
    }

    /// The JPEG copy of a kept AVIF picture, made on first ask.
    fn avif_as_jpeg(&self, path: &std::path::Path, name: &str) -> Option<Vec<u8>> {
        let copy = self.game_images_dir().join(format!(".{name}.jpg"));
        if let Ok(b) = std::fs::read(&copy) {
            return Some(b);
        }
        let out = self.video.as_ref()?.still_as_jpeg(path).ok()?;
        let tmp = self.game_images_dir().join(format!(".{name}.jpg.tmp"));
        if std::fs::write(&tmp, &out).is_ok() {
            let _ = std::fs::rename(&tmp, &copy);
        }
        Some(out)
    }

    /// Keep a picture for a game: `<game>-<what>.<ext>`, the kind read from
    /// its bytes. Gives its name.
    pub fn keep_game_image(&self, game: u64, what: &str, bytes: &[u8]) -> Result<String> {
        if bytes.len() > LARGEST_PICTURE {
            return Err(LibraryError::Invalid("that picture is over 32 MB".into()));
        }
        let mime = hyrust_media::sniff::detect_mime(bytes);
        if !(mime.is_image() || mime.is_animation()) {
            return Err(LibraryError::Invalid("that is not a picture".into()));
        }
        let dir = self.game_images_dir();
        std::fs::create_dir_all(&dir)?;
        let name = format!("{game}-{what}.{}", mime.extension());
        let tmp = dir.join(format!(".{name}.tmp"));
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, dir.join(&name))?;
        Ok(name)
    }

    /// A new cover for a game, from the picture's bytes.
    pub fn set_game_cover(&self, id: u64, bytes: &[u8], hidden: &[String], client: Option<&str>) -> Result<Game> {
        self.set_game_picture(id, "cover", bytes, hidden, client)
    }

    /// A picture added to a game's gallery (its screenshots), at the end.
    pub fn add_game_screenshot(&self, id: u64, bytes: &[u8], hidden: &[String], client: Option<&str>) -> Result<Game> {
        let _one = self.games_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut game = self.game(id, hidden)?;
        if game.screenshots.len() >= 60 {
            return Err(LibraryError::Invalid("a gallery holds 60 pictures at most".into()));
        }
        let stamp = now_ms();
        let name = self.keep_game_image(id, &format!("shot{stamp}"), bytes)?;
        game.screenshots.push(name);
        game.updated_ms = stamp;
        self.put_game(&game, client)?;
        Ok(game)
    }

    /// A picture taken out of a game's gallery, and its file with it
    /// unless the game still shows it as its cover or banner.
    pub fn remove_game_screenshot(&self, id: u64, name: &str, hidden: &[String], client: Option<&str>) -> Result<Game> {
        let _one = self.games_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut game = self.game(id, hidden)?;
        let before = game.screenshots.len();
        game.screenshots.retain(|s| s != name);
        if game.screenshots.len() == before {
            return Err(LibraryError::Invalid(format!("no picture {name:?} in its gallery")));
        }
        if game.cover != name
            && game.banner != name
            && let Ok(path) = self.game_image(name)
        {
            let _ = std::fs::remove_file(path);
        }
        game.updated_ms = now_ms();
        self.put_game(&game, client)?;
        Ok(game)
    }

    /// Every picture kept for a game (`<id>-…` in the pictures folder),
    /// newest first: what its cover or banner can be set to.
    pub fn game_pictures(&self, id: u64, hidden: &[String]) -> Result<Vec<String>> {
        self.game(id, hidden)?;
        let prefix = format!("{id}-");
        let mut found: Vec<(std::time::SystemTime, String)> = Vec::new();
        let Ok(dir) = std::fs::read_dir(self.game_images_dir()) else { return Ok(Vec::new()) };
        for e in dir.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(&prefix) && self.game_image(&name).is_ok() {
                let when = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                found.push((when, name));
            }
        }
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        Ok(found.into_iter().map(|(_, n)| n).collect())
    }

    /// A game's cover (`cover`) or banner (`banner`) set to a picture kept
    /// for it ([`Library::game_pictures`]), by name. Nothing is copied or
    /// removed, so choosing again can go back.
    pub fn use_game_picture(&self, id: u64, what: &str, name: &str, hidden: &[String], client: Option<&str>) -> Result<Game> {
        if !matches!(what, "cover" | "banner") {
            return Err(LibraryError::Invalid(format!("no picture kind {what:?}")));
        }
        let _one = self.games_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut game = self.game(id, hidden)?;
        if !name.starts_with(&format!("{id}-")) {
            return Err(LibraryError::Invalid(format!("{name:?} is not one of this game's pictures")));
        }
        self.game_image(name)?;
        if what == "cover" {
            game.cover = name.to_string();
        } else {
            game.banner = name.to_string();
        }
        mark(&mut game, what);
        game.updated_ms = now_ms();
        self.put_game(&game, client)?;
        Ok(game)
    }

    /// A new cover (`cover`) or banner (`banner`) for a game, from the
    /// picture's bytes. The one it replaces goes, unless the game still
    /// shows it elsewhere (a site's picture can be both).
    pub fn set_game_picture(&self, id: u64, what: &str, bytes: &[u8], hidden: &[String], client: Option<&str>) -> Result<Game> {
        if !matches!(what, "cover" | "banner") {
            return Err(LibraryError::Invalid(format!("no picture kind {what:?}")));
        }
        let _one = self.games_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut game = self.game(id, hidden)?;
        let stamp = now_ms();
        let name = self.keep_game_image(id, &format!("{what}{stamp}"), bytes)?;
        let slot = if what == "cover" { &mut game.cover } else { &mut game.banner };
        let old = std::mem::replace(slot, name);
        let still_shown = [&game.cover, &game.banner].into_iter().chain(game.screenshots.iter()).any(|n| *n == old);
        if !old.is_empty()
            && !still_shown
            && let Ok(path) = self.game_image(&old)
        {
            let _ = std::fs::remove_file(path);
        }
        mark(&mut game, what);
        game.updated_ms = stamp;
        self.put_game(&game, client)?;
        Ok(game)
    }
}

/// A stand-in title from a page's address, until the page is read: its
/// last part, without a site's number (`.323542`) or `.html`, words
/// apart (`guardian-battle-princess` -> `Guardian Battle Princess`).
fn title_from_address(u: &url::Url) -> String {
    let host = u.host_str().unwrap_or("").trim_start_matches("www.").to_string();
    let last = u.path_segments().and_then(|mut s| s.rfind(|p| !p.is_empty()).map(str::to_string)).unwrap_or_default();
    let mut part = last.trim_end_matches(".html").trim_end_matches(".htm").to_string();
    if let Some((before, after)) = part.rsplit_once('.')
        && !before.is_empty()
        && after.chars().all(|c| c.is_ascii_digit())
    {
        part = before.to_string();
    }
    let words: Vec<String> = part
        .split(['-', '_', '+', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        })
        .collect();
    let title = words.join(" ");
    if title.is_empty() || title.chars().all(|c| c.is_ascii_digit()) { if host.is_empty() { "New game".into() } else { format!("A game from {host}") } } else { title }
}

pub(crate) fn mark(game: &mut Game, field: &str) {
    if SITE_FIELDS.contains(&field) && !game.hand_edited.iter().any(|f| f == field) {
        game.hand_edited.push(field.to_string());
    }
}

/// Apply a body to a game; `by_hand` marks the site fields it changes.
fn apply(game: &mut Game, b: &GameBody, by_hand: bool) -> Result<()> {
    let set = |game: &mut Game, field: &str| {
        if by_hand {
            mark(game, field);
        }
    };
    if let Some(v) = &b.title {
        let v = text_of(v, 300);
        if v.is_empty() {
            return Err(LibraryError::Invalid("a game needs a title".into()));
        }
        game.title = v;
        set(game, "title");
    }
    if let Some(v) = &b.developers {
        game.developers = list_of(v, 200);
        set(game, "developers");
    }
    if let Some(v) = &b.description {
        game.description = text_of(v, 100_000);
        set(game, "description");
    }
    if let Some(v) = &b.engine {
        game.engine = text_of(v, 40).to_lowercase();
        set(game, "engine");
    }
    if let Some(v) = &b.category {
        game.category = check_choice("category", v, &CATEGORIES)?;
    }
    if let Some(v) = &b.progress {
        game.progress = check_choice("progress", v, &PROGRESS)?;
    }
    if let Some(v) = &b.tags {
        game.tags = tags_from(v);
        set(game, "tags");
    }
    if let Some(v) = b.rating {
        if !(0.0..=5.0).contains(&v) {
            return Err(LibraryError::Invalid("a rating is 0 to 5".into()));
        }
        game.rating = v;
    }
    if let Some(v) = b.favourite {
        game.favourite = v;
    }
    if let Some(v) = b.disliked {
        game.disliked = v;
    }
    if let Some(v) = &b.sources {
        let mut out: Vec<GameSource> = Vec::new();
        for s in v.iter().filter(|s| !s.url.trim().is_empty()) {
            let mut fresh = source_of(&s.url);
            // what was known of a page already listed stays
            if let Some(old) = game.sources.iter().find(|o| o.url == fresh.url) {
                fresh.checked_ms = old.checked_ms;
            }
            if !out.iter().any(|o| o.url == fresh.url) {
                out.push(fresh);
            }
        }
        game.sources = out;
    }
    if let Some(v) = &b.links {
        game.links = list_of(v, 2000);
    }
    if let Some(v) = &b.version {
        game.version = text_of(v, 80);
        set(game, "version");
    }
    if let Some(v) = &b.your_version {
        game.your_version = text_of(v, 80);
    }
    if let Some(v) = &b.launch {
        game.launch = text_of(v, 1000);
    }
    if let Some(v) = &b.notes {
        game.notes = text_of(v, 200_000);
    }
    Ok(())
}

fn tracing_warn(message: &str) {
    eprintln!("nexus: {message}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lib() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path().join("lib")).unwrap();
        (dir, lib)
    }

    fn body(title: &str, tags: &[&str]) -> GameBody {
        GameBody {
            title: Some(title.into()),
            tags: Some(tags.iter().map(|t| t.to_string()).collect()),
            ..Default::default()
        }
    }

    fn titles(list: &GameList) -> Vec<String> {
        list.games.iter().map(|g| g.title.clone()).collect()
    }

    #[test]
    fn games_are_searched_with_the_tag_syntax_and_hidden_by_the_same_rules() {
        let (_d, lib) = lib();
        lib.add_game(&body("Alpha", &["engine:renpy", "collection:favourite rpgs", "fantasy"]), None).unwrap();
        lib.add_game(&body("Beta", &["engine:unity", "sci-fi", "rating:explicit"]), None).unwrap();
        lib.add_game(&body("Gamma", &["engine:renpy"]), None).unwrap();
        let find = |terms: &[&str], hidden: &[&str]| {
            let req = GameSearch { terms: terms.iter().map(|t| t.to_string()).collect(), ..Default::default() };
            let hidden: Vec<String> = hidden.iter().map(|t| t.to_string()).collect();
            titles(&lib.search_games(&req, &hidden).unwrap())
        };
        assert_eq!(find(&["engine:renpy"], &[]), ["Alpha", "Gamma"]);
        assert_eq!(find(&["-engine:renpy"], &[]), ["Beta"]);
        assert_eq!(find(&["collection:favourite_rpgs"], &[]), ["Alpha"], "underscores are spaces");
        assert_eq!(find(&["collection:*"], &[]), ["Alpha"]);
        assert_eq!(find(&["sci*"], &[]), ["Beta"]);
        // hidden as files are: a tag hides, a -tag hides what lacks it
        assert_eq!(find(&[], &["rating:explicit"]), ["Alpha", "Gamma"]);
        assert_eq!(find(&[], &["-engine:renpy"]), ["Alpha", "Gamma"]);
        let beta = lib.search_games(&GameSearch { text: "bet".into(), ..Default::default() }, &[]).unwrap().games[0].id;
        assert!(matches!(lib.game(beta, &["rating:explicit".into()]), Err(LibraryError::NoSuchGame(_))));
        assert!(lib.search_games(&GameSearch { terms: vec!["system:inbox".into()], ..Default::default() }, &[]).is_err());
    }

    #[test]
    fn a_hand_edit_is_marked_and_your_version_is_yours() {
        let (_d, lib) = lib();
        let g = lib.add_game(&GameBody { title: Some("Delta".into()), version: Some("0.5".into()), your_version: Some("v0.4".into()), ..Default::default() }, None).unwrap();
        assert!(g.hand_edited.is_empty(), "a new game is not hand edited");
        assert!(has_update(&g));
        let g = lib.edit_game(g.id, &GameBody { title: Some("Delta!".into()), your_version: Some("0.5".into()), ..Default::default() }, &[], None).unwrap();
        assert_eq!(g.hand_edited, ["title"]);
        assert!(!has_update(&g), "v0.5 and 0.5 are the same");
        let list = lib.search_games(&GameSearch { updates: true, ..Default::default() }, &[]).unwrap();
        assert_eq!(list.total, 0);
        assert!(lib.edit_game(g.id, &GameBody { progress: Some("halfway".into()), ..Default::default() }, &[], None).is_err());
        assert!(lib.delete_game(g.id, false, &[], None).unwrap());
        assert!(lib.game(g.id, &[]).is_err());
    }

    #[test]
    fn sites_and_ids_are_read_from_addresses() {
        let s = |u: &str| site_of(u);
        assert_eq!(s("https://f95zone.to/threads/some-game-v1-01-dev.12345/"), ("f95".into(), "12345".into()));
        assert_eq!(s("https://f95zone.to/threads/12345/"), ("f95".into(), "12345".into()));
        assert_eq!(s("https://www.dlsite.com/maniax/work/=/product_id/rj123456.html"), ("dlsite".into(), "RJ123456".into()));
        assert_eq!(s("https://tfgames.site/game/987/"), ("tfgames".into(), "987".into()));
        assert_eq!(s("https://tfgames.site/index.php?module=viewgame&id=55"), ("tfgames".into(), "55".into()));
        assert_eq!(s("https://somedev.itch.io/cool-game"), ("itch".into(), "somedev/cool-game".into()));
        assert_eq!(s("https://example.com/x"), ("web".into(), String::new()));
    }

    #[test]
    fn tags_are_offered_by_count_and_word() {
        let (_d, lib) = lib();
        lib.add_game(&body("A", &["engine:renpy", "dark fantasy"]), None).unwrap();
        lib.add_game(&body("B", &["engine:renpy", "rating:explicit"]), None).unwrap();
        let tags = lib.game_tags("", &[], 10).unwrap();
        assert_eq!(tags[0], GameTag { tag: "engine:renpy".into(), count: 2 });
        let fan: Vec<String> = lib.game_tags("fan", &[], 10).unwrap().into_iter().map(|t| t.tag).collect();
        assert_eq!(fan, ["dark fantasy"]);
        let hidden: Vec<String> = lib.game_tags("", &["rating:explicit".into()], 10).unwrap().into_iter().map(|t| t.tag).collect();
        assert!(!hidden.contains(&"rating:explicit".to_string()));
    }

    /// A tiny PNG made in place: a 2 by 1 picture.
    fn png() -> Vec<u8> {
        let mut out = Vec::new();
        let img = image::RgbaImage::from_pixel(2, 1, image::Rgba([10, 200, 90, 255]));
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn a_banner_and_gallery_pictures_are_kept_and_let_go() {
        let (_d, lib) = lib();
        let g = lib.add_game(&body("Epsilon", &[]), None).unwrap();
        let g = lib.set_game_picture(g.id, "banner", &png(), &[], None).unwrap();
        assert!(lib.game_image(&g.banner).is_ok(), "the banner is kept");
        assert!(g.hand_edited.contains(&"banner".to_string()), "a banner set by hand stays when the site is read");
        assert!(lib.set_game_picture(g.id, "shot", &png(), &[], None).is_err(), "only a cover or a banner");
        let g = lib.add_game_screenshot(g.id, &png(), &[], None).unwrap();
        let g = lib.add_game_screenshot(g.id, &png(), &[], None).unwrap();
        assert_eq!(g.screenshots.len(), 2);
        let first = g.screenshots[0].clone();
        let g = lib.remove_game_screenshot(g.id, &first, &[], None).unwrap();
        assert_eq!(g.screenshots.len(), 1);
        assert!(lib.game_image(&first).is_err(), "its file went with it");
        assert!(lib.remove_game_screenshot(g.id, &first, &[], None).is_err(), "not twice");
        // a new banner lets the old one's file go
        let old = g.banner.clone();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let g = lib.set_game_picture(g.id, "banner", &png(), &[], None).unwrap();
        assert_ne!(g.banner, old);
        assert!(lib.game_image(&old).is_err());
        // deleting the game takes every picture
        let kept = [g.banner.clone(), g.screenshots[0].clone()];
        lib.delete_game(g.id, false, &[], None).unwrap();
        assert!(kept.iter().all(|n| lib.game_image(n).is_err()));
    }

    #[test]
    fn descending_means_newest_first_for_every_sort() {
        let (_d, lib) = lib();
        let first = lib.add_game(&body("Bravo", &[]), None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3));
        let second = lib.add_game(&body("Alpha", &[]), None).unwrap();
        let ids = |sort: GameSort, descending: bool| -> Vec<u64> {
            let req = GameSearch { sort, descending, ..Default::default() };
            lib.search_games(&req, &[]).unwrap().games.iter().map(|g| g.id).collect()
        };
        assert_eq!(ids(GameSort::Added, true), vec![second.id, first.id]);
        assert_eq!(ids(GameSort::Added, false), vec![first.id, second.id]);
        assert_eq!(ids(GameSort::Title, false), vec![second.id, first.id]);
        assert_eq!(ids(GameSort::Title, true), vec![first.id, second.id]);
    }

    #[test]
    fn a_game_is_added_from_its_page_once() {
        let (_d, lib) = lib();
        let (g, existed) = lib.add_game_from_url("https://f95zone.to/threads/lanterns-of-the-deep-wood-v0-9-mossbark.12345/", false, None).unwrap();
        assert!(!existed);
        assert_eq!(g.title, "Lanterns Of The Deep Wood V0 9 Mossbark");
        assert_eq!((g.sources[0].site.as_str(), g.sources[0].id.as_str()), ("f95", "12345"));
        // the same thread, spelled another way: the game already here
        let (again, existed) = lib.add_game_from_url("https://f95zone.to/threads/12345/", false, None).unwrap();
        assert!(existed);
        assert_eq!(again.id, g.id);
        assert_eq!(lib.games_all().unwrap().len(), 1);
        let (d, _) = lib.add_game_from_url("https://www.dlsite.com/maniax/work/=/product_id/RJ123456.html", false, None).unwrap();
        assert_eq!(d.title, "RJ123456");
        let (w, _) = lib.add_game_from_url("https://example.org/", false, None).unwrap();
        assert_eq!(w.title, "A game from example.org");
        assert!(lib.add_game_from_url("not an address", false, None).is_err());
        assert!(lib.add_game_from_url("ftp://example.org/x", false, None).is_err());
    }

    #[test]
    fn a_cover_or_banner_is_chosen_from_the_games_kept_pictures() {
        let (_d, lib) = lib();
        let g = lib.add_game(&body("Zeta", &[]), None).unwrap();
        let other = lib.add_game(&body("Eta", &[]), None).unwrap();
        let other = lib.add_game_screenshot(other.id, &png(), &[], None).unwrap();
        let g = lib.set_game_cover(g.id, &png(), &[], None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let g = lib.add_game_screenshot(g.id, &png(), &[], None).unwrap();
        let (cover, shot) = (g.cover.clone(), g.screenshots[0].clone());
        let kept = lib.game_pictures(g.id, &[]).unwrap();
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert!(kept.contains(&cover) && kept.contains(&shot));
        // the screenshot as the cover, then as the banner, and back
        let g = lib.use_game_picture(g.id, "cover", &shot, &[], None).unwrap();
        assert_eq!(g.cover, shot);
        assert!(g.hand_edited.contains(&"cover".to_string()));
        let g = lib.use_game_picture(g.id, "banner", &shot, &[], None).unwrap();
        assert_eq!(g.banner, shot);
        assert_eq!(lib.game_pictures(g.id, &[]).unwrap().len(), 2, "the old cover is still there to go back to");
        let g = lib.use_game_picture(g.id, "cover", &cover, &[], None).unwrap();
        assert_eq!(g.cover, cover);
        // never another game's picture, a missing one, or a third kind
        assert!(lib.use_game_picture(g.id, "cover", &other.screenshots[0], &[], None).is_err());
        assert!(lib.use_game_picture(g.id, "cover", &format!("{}-nothing.png", g.id), &[], None).is_err());
        assert!(lib.use_game_picture(g.id, "shot", &shot, &[], None).is_err());
    }

    #[test]
    fn newer_versions_are_told_apart() {
        assert!(newer("0.10", "0.9.1"));
        assert!(!newer("0.4", "1.1"));
        assert!(newer("Ch. 4", "Ch. 3"));
        assert!(newer("2024-06-01", "2024-05-30"));
        assert!(!newer("v1.0", "1.0"));
        assert!(newer("Final", "Beta"));
        assert!(!newer("1.2", "1.2"));
    }
}
