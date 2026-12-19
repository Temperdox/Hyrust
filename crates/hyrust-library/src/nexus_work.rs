//! Nexus's working records: its settings, the queue of site checks and
//! downloads on the server, what reading a game's site found, archives on
//! the NAS, and installs and play on the PC.
//!
//! The work itself (fetching pages, downloading files) is `hyrust-nexus`'s;
//! this is where its results are kept, under the same write lock as edits,
//! so a check finishing while the owner edits a game never loses either.

use std::path::{Path, PathBuf};

use hyrust_core::now_ms;

use crate::nexus::tags_from;
use crate::types::{
    Change, Game, GameArchive, GameFolder, GameInstall, GameLink, GameRelease, NexusSettings, NexusTask, NexusTaskState,
};
use crate::{Library, LibraryError, Result};

const SETTINGS_KEY: &str = "nexus";

/// What reading a game's page found. Every field is optional: a page that
/// does not say leaves the game as it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SiteRead {
    pub title: Option<String>,
    pub developers: Vec<String>,
    pub description: Option<String>,
    pub engine: Option<String>,
    /// Tags in the tag system's form.
    pub tags: Vec<String>,
    /// Web addresses of the cover and the screenshots.
    pub cover: Option<String>,
    pub screenshots: Vec<String>,
    /// The version the site offers now, and its day and notes.
    pub version: Option<String>,
    pub date_ms: Option<u64>,
    pub notes: Option<String>,
    /// Where the current version's files are.
    pub links: Vec<GameLink>,
}

/// What applying a read changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// The site offers a version Nexus had not seen.
    pub new_release: bool,
    /// Picture addresses to fetch: (`cover` or `shot<n>`, address).
    pub pictures: Vec<(String, String)>,
}

/// Versions compare without a leading v and case.
pub fn same_version(a: &str, b: &str) -> bool {
    let n = |v: &str| v.trim().trim_start_matches(['v', 'V']).to_lowercase();
    n(a) == n(b)
}

fn clip(v: &str, longest: usize) -> String {
    v.trim().chars().take(longest).collect()
}

impl Library {
    // ------------------------------------------------------------ settings

    /// The settings as kept, the itch.io key included: for the server's
    /// own use, never to send.
    pub fn nexus_settings_kept(&self) -> Result<NexusSettings> {
        match self.store.read()?.setting(SETTINGS_KEY)? {
            Some(json) => serde_json::from_str(&json).map_err(|e| LibraryError::Invalid(format!("Nexus settings are unreadable: {e}"))),
            None => Ok(NexusSettings::default()),
        }
    }

    /// The settings as shown: the key is never sent, only whether one is kept.
    pub fn nexus_settings(&self) -> Result<NexusSettings> {
        let mut s = self.nexus_settings_kept()?;
        s.itch_key_saved = !s.itch_api_key.is_empty();
        s.itch_api_key.clear();
        s.forget_itch_key = false;
        s.library_in_use = self.game_library_root()?.to_string_lossy().into_owned();
        s.archives_in_use = self.archives_root()?.to_string_lossy().into_owned();
        s.images_in_use = self.game_images_dir().to_string_lossy().into_owned();
        Ok(s)
    }

    /// Where archives are kept: the folder set, or `nexus/archives`.
    fn archives_root(&self) -> Result<PathBuf> {
        let s = self.nexus_settings_kept()?;
        Ok(if s.archives.is_empty() { self.root().join("nexus").join("archives") } else { PathBuf::from(&s.archives) })
    }

    /// Where a game's files are in the game library, and whether they are
    /// there (`GET /nexus/games/<id>/place`).
    pub fn game_folder_state(&self, game: &Game) -> Result<GameFolder> {
        let root = self.game_library_root()?;
        let library = root.to_string_lossy().into_owned();
        match clean_folder_rel(&game.folder) {
            Ok(rel) if !game.folder.trim().is_empty() => {
                let path = root.join(&rel);
                Ok(GameFolder { path: path.to_string_lossy().into_owned(), assigned: true, exists: path.is_dir(), library })
            }
            _ => Ok(GameFolder { path: library.clone(), assigned: false, exists: false, library }),
        }
    }

    pub fn set_nexus_settings(&self, mut new: NexusSettings) -> Result<NexusSettings> {
        let kept = self.nexus_settings_kept()?;
        new.itch_api_key = new.itch_api_key.trim().to_string();
        if new.itch_api_key.is_empty() && !new.forget_itch_key {
            new.itch_api_key = kept.itch_api_key;
        }
        if new.check_every_hours > 24 * 30 {
            return Err(LibraryError::Invalid("checks are at most a month apart".into()));
        }
        for (what, path) in [("the archive folder", &new.archives), ("the game library folder", &new.library), ("the picture folder", &new.images)] {
            let p = path.trim();
            if !p.is_empty() && !Path::new(p).is_absolute() {
                return Err(LibraryError::Invalid(format!("{what} must be a full path on the server")));
            }
        }
        new.archives = new.archives.trim().to_string();
        new.library = new.library.trim().to_string();
        new.images = new.images.trim().to_string();
        (new.library_in_use, new.archives_in_use, new.images_in_use) = (String::new(), String::new(), String::new());
        // the pictures go with their folder, before the setting names it
        let pictures_from = self.game_images_dir();
        let pictures_to = if new.images.is_empty() { self.root().join("nexus").join("images") } else { PathBuf::from(&new.images) };
        if pictures_to != pictures_from {
            move_pictures(&pictures_from, &pictures_to)?;
        }
        new.ollama = new.ollama.trim().to_string();
        new.itch_key_saved = false;
        new.forget_itch_key = false;
        let json = serde_json::to_string(&new).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(SETTINGS_KEY, &json)?;
        w.commit()?;
        self.emit(Change::NexusTasksChanged);
        self.nexus_settings()
    }

    /// Where a game's archives are kept.
    pub fn game_archive_dir(&self, game: u64) -> Result<PathBuf> {
        Ok(self.archives_root()?.join(game.to_string()))
    }

    /// One of a game's archives, by its name (never a path).
    pub fn game_archive(&self, game: &Game, name: &str) -> Result<PathBuf> {
        if !game.archives.iter().any(|a| a.name == name) || !safe_name(name) {
            return Err(LibraryError::Invalid(format!("{} has no archive {name:?}", game.title)));
        }
        let path = self.game_archive_dir(game.id)?.join(name);
        if !path.is_file() {
            return Err(LibraryError::Invalid(format!("the archive {name:?} is missing from the server")));
        }
        Ok(path)
    }

    /// Root folder where unpacked game folders live on the NAS.
    /// Uses the configured Server games directory when set, otherwise `<root>/nexus/games`.
    pub fn game_library_root(&self) -> Result<PathBuf> {
        let s = self.nexus_settings_kept()?;
        Ok(if s.library.is_empty() { self.root().join("nexus").join("games") } else { PathBuf::from(&s.library) })
    }

    /// The game's folder in the game library, when one is set and there.
    pub fn game_library_folder(&self, game: &Game) -> Result<PathBuf> {
        if game.folder.trim().is_empty() {
            return Err(LibraryError::Invalid(format!("{} has no folder in the game library", game.title)));
        }
        let rel = clean_folder_rel(&game.folder)?;
        let path = self.game_library_root()?.join(&rel);
        if !path.is_dir() {
            return Err(LibraryError::Invalid(format!("{} is not on the server", path.display())));
        }
        Ok(path)
    }

    /// Resolve or assign a safe relative folder inside the NAS game library for `id`,
    /// creating the directory on disk if needed.
    pub fn ensure_game_library_folder(&self, id: u64) -> Result<(PathBuf, String)> {
        let root = self.game_library_root()?;
        std::fs::create_dir_all(&root)?;
        let all = self.games_all()?;
        let game = all.iter().find(|g| g.id == id).ok_or(LibraryError::NoSuchGame(id))?;
        let rel = if !game.folder.trim().is_empty() {
            clean_folder_rel(&game.folder)?
        } else {
            let group = game.sources.first().map(|s| s.site.as_str()).filter(|s| !s.is_empty()).unwrap_or("manual");
            let group = safe_folder_segment(group, "manual");
            let base = safe_folder_segment(&game.title, &format!("game-{id}"));
            let taken = |cand: &str| {
                all.iter().any(|other| other.id != id && other.folder.eq_ignore_ascii_case(cand))
                    || root.join(cand).exists()
            };
            let first = format!("{group}/{base}");
            if !taken(&first) {
                first
            } else {
                (2..10_000)
                    .map(|n| format!("{group}/{base} ({n})"))
                    .find(|cand| !taken(cand))
                    .unwrap_or_else(|| format!("{group}/{base}-{id}"))
            }
        };
        let path = root.join(&rel);
        std::fs::create_dir_all(&path)?;
        Ok((path, rel))
    }

    /// Record a completed NAS folder upload on the game (`folder`, `size_bytes`, optional `version`).
    pub fn finish_game_folder_upload(&self, id: u64, folder_rel: String, version: Option<&str>, size_bytes: u64) -> Result<Game> {
        let rel = clean_folder_rel(&folder_rel)?;
        Ok(self
            .update_game(id, |g| {
                g.folder = rel;
                g.size_bytes = size_bytes;
                if let Some(v) = version.map(str::trim).filter(|v| !v.is_empty()) {
                    g.version = clip(v, 80);
                }
                Ok(())
            })?
            .0)
    }

    // ------------------------------------------------------------ changing a game

    /// Change a game under the write lock, whoever asks (the queue, an
    /// install). Hidden lists do not apply: callers check them first.
    pub fn update_game<T>(&self, id: u64, change: impl FnOnce(&mut Game) -> Result<T>) -> Result<(Game, T)> {
        let _one = self.games_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut game = self.games_all()?.iter().find(|g| g.id == id).cloned().ok_or(LibraryError::NoSuchGame(id))?;
        let out = change(&mut game)?;
        game.updated_ms = now_ms();
        self.put_game(&game, None)?;
        Ok((game, out))
    }

    /// Take site-ranking "tags" ([`crate::nexus::ranked`]) off the games that
    /// got them before they were refused. Says how many games had any.
    pub fn drop_ranked_tags(&self) -> Result<usize> {
        let ids: Vec<u64> = self.games_all()?.iter().filter(|g| g.tags.iter().any(|t| crate::nexus::ranked(t))).map(|g| g.id).collect();
        for id in &ids {
            self.update_game(*id, |g| {
                g.tags.retain(|t| !crate::nexus::ranked(t));
                Ok(())
            })?;
        }
        Ok(ids.len())
    }

    /// Take what a game's page says: fields set by hand stay, a version
    /// not seen before becomes a release, newest first. `your_version` is
    /// never touched.
    pub fn apply_site_read(&self, id: u64, source_url: &str, read: SiteRead) -> Result<(Game, Applied)> {
        self.apply_site_read_with(id, source_url, read, false)
    }

    /// Apply a site read. When `force` is true (explicit metadata & image refetch),
    /// site metadata fields are refreshed even if previously set, and cover/banner/screenshot
    /// URLs are queued for download without overwriting existing local images until fetched.
    pub fn apply_site_read_with(&self, id: u64, source_url: &str, read: SiteRead, force: bool) -> Result<(Game, Applied)> {
        self.update_game(id, |g| {
            let hand = |f: &str| !force && g.hand_edited.iter().any(|h| h == f);
            let mut applied = Applied::default();
            let (by_title, by_devs, by_desc, by_engine, by_tags, by_cover, by_version) =
                (hand("title"), hand("developers"), hand("description"), hand("engine"), hand("tags"), hand("cover"), hand("version"));
            if !by_title && let Some(t) = read.title.as_deref().map(|t| clip(t, 300)).filter(|t| !t.is_empty()) {
                g.title = t;
            }
            if !by_devs && !read.developers.is_empty() {
                g.developers = read.developers.iter().map(|d| clip(d, 200)).filter(|d| !d.is_empty()).collect();
            }
            if !by_desc && let Some(d) = read.description.as_deref().map(|d| clip(d, 20_000)).filter(|d| !d.is_empty()) {
                g.description = d;
            }
            if !by_engine && (force || g.engine.is_empty()) && let Some(e) = read.engine.as_deref().map(|e| clip(e, 40).to_lowercase()).filter(|e| !e.is_empty()) {
                g.engine = e;
            }
            if !by_tags && !read.tags.is_empty() {
                // the site's tags join yours; collections and your own stay
                let mut all = g.tags.clone();
                all.extend(tags_from(&read.tags));
                g.tags = tags_from(&all);
            }
            if force {
                if let Some(c) = read.cover.as_deref().filter(|c| c.starts_with("http")) {
                    applied.pictures.push(("cover".into(), c.to_string()));
                    applied.pictures.push(("banner".into(), c.to_string()));
                }
                for (i, s) in read.screenshots.iter().filter(|s| s.starts_with("http")).take(12).enumerate() {
                    applied.pictures.push((format!("shot{i}"), s.clone()));
                }
            } else {
                if !by_cover && let Some(c) = read.cover.as_deref().filter(|c| c.starts_with("http")) {
                    let have_local = !g.cover.is_empty() && !g.cover.contains("://");
                    if !have_local {
                        g.cover = c.to_string();
                        applied.pictures.push(("cover".into(), c.to_string()));
                    }
                }
                // the sites' main pictures are wide, so the cover's is the
                // banner too until one is set (fetched once, kept as both)
                if !hand("banner") && (g.banner.is_empty() || g.banner.contains("://")) && let Some(c) = read.cover.as_deref().filter(|c| c.starts_with("http")) {
                    g.banner = c.to_string();
                    if !applied.pictures.iter().any(|(_, u)| u == c) {
                        applied.pictures.push(("banner".into(), c.to_string()));
                    }
                }
                if g.screenshots.iter().all(|s| s.contains("://")) && !read.screenshots.is_empty() {
                    g.screenshots = read.screenshots.iter().take(12).cloned().collect();
                    for (i, s) in g.screenshots.iter().enumerate() {
                        applied.pictures.push((format!("shot{i}"), s.clone()));
                    }
                }
            }
            if let Some(v) = read.version.as_deref().map(|v| clip(v, 80)).filter(|v| !v.is_empty()) {
                let known = g.releases.iter_mut().find(|r| same_version(&r.version, &v));
                match known {
                    Some(r) => {
                        // the same release: its links and notes as the page has them now
                        if !read.links.is_empty() {
                            r.links = read.links.clone();
                        }
                        if (force || r.notes.is_empty()) && let Some(n) = &read.notes {
                            r.notes = clip(n, 20_000);
                        }
                        if (r.date_ms.is_none() || force) && read.date_ms.is_some() {
                            r.date_ms = read.date_ms;
                        }
                    }
                    None => {
                        applied.new_release = !g.releases.is_empty() || !g.version.is_empty();
                        g.releases.insert(
                            0,
                            GameRelease {
                                version: v.clone(),
                                date_ms: read.date_ms,
                                notes: read.notes.as_deref().map(|n| clip(n, 20_000)).unwrap_or_default(),
                                seen_ms: now_ms(),
                                links: read.links.clone(),
                            },
                        );
                        g.releases.truncate(100);
                    }
                }
                if !by_version {
                    g.version = v;
                }
            } else if !read.links.is_empty() && let Some(r) = g.releases.first_mut() {
                r.links = read.links.clone();
            }
            let now = now_ms();
            for s in g.sources.iter_mut().filter(|s| s.url == source_url) {
                s.checked_ms = Some(now);
            }
            Ok(applied)
        })
    }

    /// Replace a game's cover, banner, and/or gallery screenshots after an explicit
    /// refetch downloaded valid bytes. Slots with no freshly downloaded image are left untouched.
    pub fn replace_fetched_pictures(
        &self,
        id: u64,
        cover: Option<&[u8]>,
        banner: Option<&[u8]>,
        screenshots: &[Vec<u8>],
    ) -> Result<Game> {
        let stamp = now_ms();
        let new_cover = match cover {
            Some(bytes) => self.keep_game_image(id, &format!("cover{stamp}"), bytes).ok(),
            None => None,
        };
        let new_banner = match banner {
            Some(bytes) if cover == Some(bytes) => new_cover.clone(),
            Some(bytes) => self.keep_game_image(id, &format!("banner{stamp}"), bytes).ok(),
            None => None,
        };
        let mut new_shots = Vec::new();
        for (i, bytes) in screenshots.iter().enumerate() {
            if let Ok(name) = self.keep_game_image(id, &format!("shot{stamp}_{i}"), bytes) {
                new_shots.push(name);
            }
        }
        let (game, old_files) = self.update_game(id, |g| {
            let mut old = Vec::new();
            if let Some(c) = new_cover.clone() {
                let prev = std::mem::replace(&mut g.cover, c);
                if !prev.is_empty() && !prev.contains("://") {
                    old.push(prev);
                }
            }
            if let Some(b) = new_banner.clone() {
                let prev = std::mem::replace(&mut g.banner, b);
                if !prev.is_empty() && !prev.contains("://") {
                    old.push(prev);
                }
            }
            if !new_shots.is_empty() {
                let prev = std::mem::replace(&mut g.screenshots, new_shots.clone());
                for s in prev {
                    if !s.is_empty() && !s.contains("://") {
                        old.push(s);
                    }
                }
            }
            // Keep any file still referenced by another slot.
            let live: Vec<&str> = [&g.cover, &g.banner].into_iter().chain(g.screenshots.iter()).map(String::as_str).collect();
            old.retain(|name| !live.contains(&name.as_str()));
            old.sort();
            old.dedup();
            Ok(old)
        })?;
        for name in old_files {
            if let Ok(path) = self.game_image(&name) {
                let _ = std::fs::remove_file(path);
            }
        }
        Ok(game)
    }

    /// Mark a source read (even when it said nothing new), so the
    /// scheduled checks spread out.
    pub fn mark_source_checked(&self, id: u64, source_url: &str) -> Result<()> {
        self.update_game(id, |g| {
            let now = now_ms();
            for s in g.sources.iter_mut().filter(|s| s.url == source_url) {
                s.checked_ms = Some(now);
            }
            Ok(())
        })?;
        Ok(())
    }

    /// A fetched picture in place of its web address.
    pub fn keep_fetched_picture(&self, id: u64, what: &str, url: &str, bytes: &[u8]) -> Result<()> {
        let name = self.keep_game_image(id, &format!("{what}{}", now_ms()), bytes)?;
        let mut unused = Some(name.clone());
        self.update_game(id, |g| {
            // every place still waiting for that address takes the picture
            let kept = unused.clone().unwrap_or_default();
            for slot in [&mut g.cover, &mut g.banner].into_iter().chain(g.screenshots.iter_mut()) {
                if *slot == url {
                    *slot = kept.clone();
                    unused = None;
                }
            }
            Ok(())
        })?;
        // the game moved on meanwhile: the picture is not wanted
        if let Some(name) = unused
            && let Ok(path) = self.game_image(&name)
        {
            let _ = std::fs::remove_file(path);
        }
        Ok(())
    }

    /// A new archive in the game's archive folder: `saves` (the
    /// save files alone) and `your-copy` (a whole game, from uninstalls
    /// before 2026-12-16) each replace the one of their kind before it (only the latest is kept, the owner's choice).
    pub fn add_game_archive(&self, id: u64, archive: GameArchive) -> Result<Game> {
        if !safe_name(&archive.name) {
            return Err(LibraryError::Invalid(format!("{:?} is not a file name", archive.name)));
        }
        let dir = self.game_archive_dir(id)?;
        let (game, old) = self.update_game(id, |g| {
            let mut old = Vec::new();
            if matches!(archive.kind.as_str(), "your-copy" | "saves") {
                g.archives.retain(|a| {
                    let keep = a.kind != archive.kind || a.name == archive.name;
                    if !keep {
                        old.push(a.name.clone());
                    }
                    keep
                });
            }
            g.archives.retain(|a| a.name != archive.name);
            g.archives.insert(0, archive);
            Ok(old)
        })?;
        for name in old {
            let _ = std::fs::remove_file(dir.join(name));
        }
        Ok(game)
    }

    /// Remove one of a game's archives, its file too.
    pub fn remove_game_archive(&self, id: u64, name: &str) -> Result<Game> {
        let dir = self.game_archive_dir(id)?;
        let (game, gone) = self.update_game(id, |g| {
            let before = g.archives.len();
            g.archives.retain(|a| a.name != name);
            Ok(before != g.archives.len())
        })?;
        if gone && safe_name(name) {
            let _ = std::fs::remove_file(dir.join(name));
        }
        Ok(game)
    }

    /// Delete a game's files on the server: its folder in the game library
    /// and its archives (its saves among them). Nothing outside those two
    /// folders, never the library's top, never through a link, and never a
    /// folder another game is in.
    pub(crate) fn delete_game_files(&self, game: &Game) -> Result<()> {
        if !game.folder.trim().is_empty() {
            let rel = clean_folder_rel(&game.folder)?;
            let within = |a: &str, b: &str| {
                let (a, b) = (a.to_lowercase(), b.to_lowercase());
                a == b || a.starts_with(&format!("{b}/"))
            };
            for other in self.games_all()?.iter().filter(|o| o.id != game.id && !o.folder.trim().is_empty()) {
                if let Ok(theirs) = clean_folder_rel(&other.folder)
                    && (within(&theirs, &rel) || within(&rel, &theirs))
                {
                    return Err(LibraryError::Invalid(format!(
                        "{} and {} share the folder {rel} in the game library, so nothing was deleted: give one of them its own folder first",
                        game.title, other.title
                    )));
                }
            }
            let root = self.game_library_root()?;
            let path = root.join(&rel);
            remove_folder(&path)?;
            // the site's folder above it, when that is left empty
            let mut up = path.parent().map(Path::to_path_buf);
            while let Some(dir) = up.filter(|d| *d != root && d.starts_with(&root)) {
                if std::fs::remove_dir(&dir).is_err() {
                    break;
                }
                up = dir.parent().map(Path::to_path_buf);
            }
        }
        remove_folder(&self.game_archive_dir(game.id)?)
    }

    /// A deleted game's waiting and finished tasks go; one running is left
    /// to end by itself.
    pub(crate) fn drop_game_tasks(&self, game: u64) {
        for t in self.nexus_tasks().unwrap_or_default() {
            if t.games == [game] && t.state != NexusTaskState::Running {
                let _ = self.delete_nexus_task(t.id);
            }
        }
    }

    /// Where the desktop app installed a game, or that it was uninstalled.
    pub fn set_game_install(&self, id: u64, install: Option<GameInstall>, set_your_version: bool) -> Result<Game> {
        Ok(self
            .update_game(id, |g| {
                if set_your_version && let Some(i) = &install {
                    g.your_version = clip(&i.version, 80);
                }
                g.install = install;
                Ok(())
            })?
            .0)
    }

    /// One play, timed by the desktop app.
    pub fn add_game_play(&self, id: u64, seconds: u64) -> Result<Game> {
        if seconds > 7 * 24 * 3600 {
            return Err(LibraryError::Invalid("one play is at most a week".into()));
        }
        Ok(self
            .update_game(id, |g| {
                g.play_seconds += seconds;
                g.last_played_ms = Some(now_ms());
                if g.progress.is_empty() || g.progress == "not-started" {
                    g.progress = "in-progress".into();
                }
                Ok(())
            })?
            .0)
    }

    // ------------------------------------------------------------ the queue

    pub fn nexus_tasks(&self) -> Result<Vec<NexusTask>> {
        let mut out = Vec::new();
        for (id, json) in self.store.read()?.nexus_tasks()? {
            if let Ok(mut t) = serde_json::from_slice::<NexusTask>(&json) {
                t.id = id;
                out.push(t);
            }
        }
        out.sort_by_key(|t| (t.order, t.id));
        Ok(out)
    }

    pub fn nexus_task(&self, id: u64) -> Result<NexusTask> {
        self.nexus_tasks()?.into_iter().find(|t| t.id == id).ok_or_else(|| LibraryError::Invalid(format!("no task {id}")))
    }

    /// Add a task at the back of the queue (or the front, `first`).
    pub fn add_nexus_task(&self, mut task: NexusTask, first: bool) -> Result<NexusTask> {
        let all = self.nexus_tasks()?;
        let mut w = self.store.write()?;
        task.id = w.allocate_nexus_task_id()?;
        task.order = if first { all.iter().map(|t| t.order).min().unwrap_or(0) - 1 } else { all.iter().map(|t| t.order).max().unwrap_or(0) + 1 };
        let now = now_ms();
        (task.created_ms, task.updated_ms) = (now, now);
        let json = serde_json::to_vec(&task).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        w.put_nexus_task(task.id, &json)?;
        w.commit()?;
        self.emit(Change::NexusTasksChanged);
        Ok(task)
    }

    /// Write a task as it is now. `loud`: say so to every app (a running
    /// download's progress is said a few times a second at most).
    pub fn put_nexus_task(&self, task: &NexusTask, loud: bool) -> Result<()> {
        let mut task = task.clone();
        task.updated_ms = now_ms();
        let json = serde_json::to_vec(&task).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_nexus_task(task.id, &json)?;
        w.commit()?;
        if loud {
            self.emit(Change::NexusTasksChanged);
        }
        Ok(())
    }

    pub fn delete_nexus_task(&self, id: u64) -> Result<bool> {
        let mut w = self.store.write()?;
        let gone = w.delete_nexus_task(id)?;
        w.commit()?;
        self.emit(Change::NexusTasksChanged);
        Ok(gone)
    }

    /// At start: what was running when the server stopped goes back in
    /// the queue.
    pub fn requeue_nexus_tasks(&self) -> Result<()> {
        for mut t in self.nexus_tasks()? {
            if t.state == NexusTaskState::Running {
                t.state = NexusTaskState::Queued;
                t.speed = 0;
                t.message = "the server restarted: it goes again".into();
                self.put_nexus_task(&t, false)?;
            }
        }
        Ok(())
    }

    /// Finished tasks older than a week are let go.
    pub fn forget_old_nexus_tasks(&self) -> Result<()> {
        let week = 7 * 24 * 3600 * 1000;
        let now = now_ms();
        for t in self.nexus_tasks()? {
            let finished = matches!(t.state, NexusTaskState::Done | NexusTaskState::Failed | NexusTaskState::Cancelled);
            if finished && t.updated_ms + week < now {
                let mut w = self.store.write()?;
                w.delete_nexus_task(t.id)?;
                w.commit()?;
            }
        }
        Ok(())
    }
}

/// A plain file name: no folders, nothing hidden.
pub fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':', '\0'])
        && name != ".."
}

/// Normalize and validate a relative game folder path inside the NAS games directory.
/// Every picture Nexus keeps in `from` into `to`: renamed where they are
/// on the same disk, else copied and then removed. A picture already in
/// `to` under that name is left, and the one in `from` too.
fn move_pictures(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| LibraryError::Invalid(format!("cannot make the picture folder {}: {e}", to.display())))?;
    let Ok(dir) = std::fs::read_dir(from) else { return Ok(()) };
    for entry in dir.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let dest = to.join(entry.file_name());
        if dest.exists() {
            continue;
        }
        if std::fs::rename(entry.path(), &dest).is_err() {
            let tmp = to.join(format!(".{}.moving", entry.file_name().to_string_lossy()));
            std::fs::copy(entry.path(), &tmp).map_err(|e| LibraryError::Invalid(format!("cannot copy {} to {}: {e}", entry.path().display(), to.display())))?;
            std::fs::rename(&tmp, &dest)?;
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Delete a folder and all in it. One that is not there is done already;
/// a link is refused, never followed.
fn remove_folder(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path).map_err(|e| LibraryError::Invalid(format!("{} could not be deleted, so the game was kept: {e}", path.display()))),
        Ok(_) => Err(LibraryError::Invalid(format!("{} is not a folder, so nothing was deleted", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(LibraryError::Invalid(format!("{}: {e}", path.display()))),
    }
}

pub(crate) fn clean_folder_rel(raw: &str) -> Result<String> {
    let trimmed = raw.trim().replace('\\', "/");
    let parts: Vec<&str> = trimmed.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.is_empty() || parts.iter().any(|p| *p == ".." || p.contains([':', '\0'])) {
        return Err(LibraryError::Invalid("a game's folder cannot leave the library".into()));
    }
    Ok(parts.join("/"))
}

/// Sanitize a single directory segment (site name or game title) for NAS folders.
fn safe_folder_segment(raw: &str, fallback: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '(' | ')' | '[' | ']' | '\'') { c } else { '_' })
        .collect();
    let clean: String = clean.trim().trim_matches('.').chars().take(100).collect();
    if clean.is_empty() || clean == ".." { fallback.to_string() } else { clean }
}

/// A file name made safe from what a host calls it.
pub fn file_name_from(raw: &str, fallback: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let base = percent_decode(base.split(['?', '#']).next().unwrap_or(""));
    let mut name: String = base
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '(' | ')' | '[' | ']' | '+') { c } else { '_' })
        .collect();
    name = name.trim().trim_start_matches('.').chars().take(180).collect();
    if name.is_empty() { fallback.to_string() } else { name }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Used by the import too: tags off a site, cleaned.
pub fn site_tags(raw: &[String]) -> Vec<String> {
    tags_from(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::GameBody;

    fn lib() -> (Library, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path().join("lib")).unwrap();
        (lib, dir)
    }

    #[test]
    fn a_read_becomes_a_release_and_hand_edits_stay() {
        let (lib, dir) = lib();
        let g = lib.add_game(&GameBody { title: Some("Lanterns".into()), version: Some("0.9".into()), ..Default::default() }, None).unwrap();
        lib.edit_game(g.id, &GameBody { title: Some("My title".into()), ..Default::default() }, &[], None).unwrap();
        let read = SiteRead {
            title: Some("Lanterns of the Deep Wood".into()),
            developers: vec!["Mossbark".into()],
            version: Some("v0.9.1".into()),
            tags: vec!["fantasy".into(), "Female protagonist".into()],
            cover: Some("https://example.com/c.png".into()),
            links: vec![GameLink { platform: "windows".into(), host: "pixeldrain".into(), url: "https://pixeldrain.com/u/abc".into(), label: String::new(), how: "nas".into() }],
            ..Default::default()
        };
        let (g2, applied) = lib.apply_site_read(g.id, "x", read.clone()).unwrap();
        assert_eq!(g2.title, "My title", "a hand-edited title stays");
        assert_eq!(g2.developers, ["Mossbark"]);
        assert_eq!(g2.version, "v0.9.1");
        assert_eq!(g2.releases.len(), 1);
        assert!(applied.new_release, "0.9 was known, 0.9.1 is new");
        assert_eq!(g2.releases[0].links.len(), 1);
        assert!(g2.tags.contains(&"female protagonist".to_string()));
        assert_eq!(applied.pictures, [("cover".to_string(), "https://example.com/c.png".to_string())]);
        // the same version again is not new
        let (_, again) = lib.apply_site_read(g.id, "x", read).unwrap();
        assert!(!again.new_release);
        drop(dir);
    }

    #[test]
    fn a_sites_top_list_is_never_a_games_tags() {
        let (lib, dir) = lib();
        let g = lib.add_game(&GameBody { title: Some("Lanterns".into()), ..Default::default() }, None).unwrap();
        let tags: Vec<String> = ["1 sailing", "10 knitting", "4 3d works", "2d game", "2dcg", "3d", "100 rooms", "7", "fantasy"].map(String::from).to_vec();
        let kept = ["100 rooms", "2d game", "2dcg", "3d", "7", "fantasy"];
        let (read, _) = lib.apply_site_read(g.id, "x", SiteRead { tags: tags.clone(), ..Default::default() }).unwrap();
        assert_eq!(read.tags, kept);
        // a game that has them from before is cleaned, once
        lib.update_game(g.id, |g| {
            g.tags = tags;
            Ok(())
        })
        .unwrap();
        assert_eq!(lib.drop_ranked_tags().unwrap(), 1);
        let mut now = lib.game(g.id, &[]).unwrap().tags;
        now.sort();
        assert_eq!(now, kept);
        assert_eq!(lib.drop_ranked_tags().unwrap(), 0);
        drop(dir);
    }

    #[test]
    fn only_the_latest_copy_is_kept() {
        let (lib, dir) = lib();
        let g = lib.add_game(&GameBody { title: Some("A".into()), ..Default::default() }, None).unwrap();
        let folder = lib.game_archive_dir(g.id).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        for n in ["copy-1.7z", "copy-2.7z"] {
            std::fs::write(folder.join(n), b"x").unwrap();
            lib.add_game_archive(g.id, GameArchive { name: n.into(), kind: "your-copy".into(), ..Default::default() }).unwrap();
        }
        let g = lib.game(g.id, &[]).unwrap();
        assert_eq!(g.archives.len(), 1);
        assert_eq!(g.archives[0].name, "copy-2.7z");
        assert!(!folder.join("copy-1.7z").exists());
        // saves replace saves, never a copy or a release, and are no copy of the game
        for (n, kind) in [("r.zip", "release"), ("s-1.zip", "saves"), ("s-2.zip", "saves")] {
            std::fs::write(folder.join(n), b"x").unwrap();
            lib.add_game_archive(g.id, GameArchive { name: n.into(), kind: kind.into(), ..Default::default() }).unwrap();
        }
        let g = lib.game(g.id, &[]).unwrap();
        assert_eq!(g.archives.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["s-2.zip", "r.zip", "copy-2.7z"]);
        assert!(!folder.join("s-1.zip").exists());
        assert_eq!(crate::nexus::card(&g).archives, 2);
        drop(dir);
    }

    #[test]
    fn settings_never_send_the_key() {
        let (lib, dir) = lib();
        lib.set_nexus_settings(NexusSettings { itch_api_key: "secret".into(), ..Default::default() }).unwrap();
        let shown = lib.nexus_settings().unwrap();
        assert!(shown.itch_api_key.is_empty() && shown.itch_key_saved);
        // an empty key sent keeps the saved one
        lib.set_nexus_settings(NexusSettings { check_every_hours: 6, ..Default::default() }).unwrap();
        assert_eq!(lib.nexus_settings_kept().unwrap().itch_api_key, "secret");
        lib.set_nexus_settings(NexusSettings { forget_itch_key: true, ..Default::default() }).unwrap();
        assert!(lib.nexus_settings_kept().unwrap().itch_api_key.is_empty());
        drop(dir);
    }

    #[test]
    fn storage_is_on_until_turned_off_and_stays_off() {
        let (lib, dir) = lib();
        assert!(!lib.nexus_settings().unwrap().storage_off);
        lib.set_nexus_settings(NexusSettings { storage_off: true, ..Default::default() }).unwrap();
        assert!(lib.nexus_settings().unwrap().storage_off);
        // settings kept before the setting existed read as storage on
        let old: NexusSettings = serde_json::from_str(r#"{"check_every_hours":0}"#).unwrap();
        assert!(!old.storage_off);
        drop(dir);
    }

    #[test]
    fn pictures_move_with_their_folder_and_folders_say_where_they_are() {
        let (lib, dir) = lib();
        let game = lib.add_game(&crate::types::GameBody { title: Some("Moss".into()), ..Default::default() }, None).unwrap();
        let mut png = Vec::new();
        image::RgbImage::new(4, 6).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let name = lib.keep_game_image(game.id, "cover", &png).unwrap();
        let shown = lib.nexus_settings().unwrap();
        assert_eq!(shown.images_in_use, lib.root().join("nexus").join("images").to_string_lossy());
        // a new picture folder: the pictures go there
        let elsewhere = dir.path().join("pictures elsewhere");
        lib.set_nexus_settings(NexusSettings { images: elsewhere.to_string_lossy().into_owned(), ..Default::default() }).unwrap();
        assert!(elsewhere.join(&name).is_file());
        assert!(!lib.root().join("nexus").join("images").join(&name).exists());
        assert_eq!(lib.game_image(&name).unwrap(), elsewhere.join(&name));
        assert_eq!(lib.nexus_settings().unwrap().images_in_use, elsewhere.to_string_lossy());
        // a game with no folder yet, then one whose folder is gone, then there
        let games = dir.path().join("games");
        lib.set_nexus_settings(NexusSettings { library: games.to_string_lossy().into_owned(), images: elsewhere.to_string_lossy().into_owned(), ..Default::default() }).unwrap();
        let place = lib.game_folder_state(&game).unwrap();
        assert!(!place.assigned && !place.exists);
        assert_eq!(place.path, games.to_string_lossy());
        let mut with = game.clone();
        with.folder = "f95/Moss".into();
        let place = lib.game_folder_state(&with).unwrap();
        assert!(place.assigned && !place.exists);
        assert_eq!(place.path, games.join("f95/Moss").to_string_lossy());
        std::fs::create_dir_all(games.join("f95").join("Moss")).unwrap();
        assert!(lib.game_folder_state(&with).unwrap().exists);
        drop(dir);
    }

    #[test]
    fn file_names_are_made_safe() {
        assert_eq!(file_name_from("https://x/y/My%20Game-1.0-pc.zip?dl=1", "f"), "My Game-1.0-pc.zip");
        assert_eq!(file_name_from("../../etc", "f"), "etc");
        assert_eq!(file_name_from("", "fallback.bin"), "fallback.bin");
        assert!(!safe_name("../x") && !safe_name(".hidden") && safe_name("a.7z"));
    }

    #[test]
    fn force_refetch_refreshes_hand_edited_fields_and_keeps_user_marks() {
        let (lib, dir) = lib();
        let g = lib.add_game(&GameBody { title: Some("Old".into()), your_version: Some("0.5".into()), version: Some("0.9".into()), favourite: Some(true), ..Default::default() }, None).unwrap();
        lib.edit_game(g.id, &GameBody { title: Some("Manual Title".into()), engine: Some("unity".into()), ..Default::default() }, &[], None).unwrap();
        let read = SiteRead {
            title: Some("Refreshed Title".into()),
            developers: vec!["Dev".into()],
            description: Some("Fresh overview".into()),
            engine: Some("renpy".into()),
            version: Some("1.0".into()),
            cover: Some("https://example.com/cover.png".into()),
            screenshots: vec!["https://example.com/s1.png".into()],
            ..Default::default()
        };
        let (g2, applied) = lib.apply_site_read_with(g.id, "https://example.com/g", read, true).unwrap();
        assert_eq!(g2.title, "Refreshed Title");
        assert_eq!(g2.engine, "renpy");
        assert_eq!(g2.description, "Fresh overview");
        assert_eq!(g2.your_version, "0.5", "installed version must stay untouched");
        assert!(g2.favourite, "user favourite must stay untouched");
        assert!(g2.cover.is_empty(), "force refetch must not write raw URL before downloading bytes");
        assert_eq!(applied.pictures.len(), 3);
        drop(dir);
    }

    #[test]
    fn ensure_game_library_folder_creates_unique_safe_folders() {
        let (lib, dir) = lib();
        let a = lib.add_game(&GameBody { title: Some("Lanterns: Redux".into()), ..Default::default() }, None).unwrap();
        let b = lib.add_game(&GameBody { title: Some("Lanterns: Redux".into()), ..Default::default() }, None).unwrap();
        let (pa, ra) = lib.ensure_game_library_folder(a.id).unwrap();
        assert!(pa.is_dir());
        lib.finish_game_folder_upload(a.id, ra.clone(), Some("v1.0"), 1234).unwrap();
        let (pb, rb) = lib.ensure_game_library_folder(b.id).unwrap();
        assert!(pb.is_dir());
        assert_ne!(ra, rb);
        drop(dir);
    }

    #[test]
    fn deleting_a_game_deletes_its_files_and_remembers_it() {
        let (lib, dir) = lib();
        let page = "https://example.com/games/lanterns";
        let (a, _) = lib.add_game_from_url(page, false, None).unwrap();
        let other = lib.add_game(&GameBody { title: Some("Harbour".into()), ..Default::default() }, None).unwrap();
        let (pa, ra) = lib.ensure_game_library_folder(a.id).unwrap();
        std::fs::create_dir_all(pa.join("www")).unwrap();
        std::fs::write(pa.join("www").join("game.exe"), b"x").unwrap();
        lib.finish_game_folder_upload(a.id, ra, None, 1).unwrap();
        let (po, ro) = lib.ensure_game_library_folder(other.id).unwrap();
        std::fs::write(po.join("keep.txt"), b"x").unwrap();
        lib.finish_game_folder_upload(other.id, ro, None, 1).unwrap();
        let archives = lib.game_archive_dir(a.id).unwrap();
        std::fs::create_dir_all(&archives).unwrap();
        std::fs::write(archives.join("saves.zip"), b"x").unwrap();
        let root = lib.game_library_root().unwrap();

        assert!(lib.delete_game(a.id, true, &[], None).unwrap());
        assert!(!pa.exists(), "its folder in the game library is gone");
        assert!(!archives.exists(), "its archives are gone");
        assert!(root.is_dir() && po.join("keep.txt").is_file(), "the library and the other game stay");
        assert!(lib.game(a.id, &[]).is_err());
        let kept = lib.deleted_games().unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].id, kept[0].sources[0].url.as_str()), (a.id, page));

        // its page is refused, with or without a slash at its end, until asked again
        let refused = lib.add_game_from_url(&format!("{page}/"), false, None).unwrap_err().to_string();
        assert!(refused.starts_with(hyrust_api_types::DELETED_GAME), "{refused}");
        assert_eq!(lib.games_all().unwrap().len(), 1);
        let (back, existed) = lib.add_game_from_url(page, true, None).unwrap();
        assert!(!existed && back.id != a.id && back.folder.is_empty());
        assert!(lib.deleted_games().unwrap().is_empty(), "added again: no longer a deleted game");

        // deleted and not marked bad: remembered, and added again as any other
        assert!(lib.delete_game(back.id, false, &[], None).unwrap());
        assert_eq!(lib.deleted_games().unwrap().len(), 1);
        assert!(lib.deleted_among(&[page.to_string()]).unwrap().is_empty());
        let (plain, _) = lib.add_game_from_url(page, false, None).unwrap();
        assert!(lib.deleted_games().unwrap().is_empty());
        // marked bad afterwards: refused; unmarked: added
        assert!(lib.delete_game(plain.id, false, &[], None).unwrap());
        assert!(lib.mark_deleted_game(plain.id, true).unwrap());
        assert!(lib.add_game_from_url(page, false, None).is_err());
        assert!(lib.mark_deleted_game(plain.id, false).unwrap());
        let (liked, _) = lib.add_game_from_url(page, false, None).unwrap();
        // marked Disliked, then deleted: bad without being asked
        lib.edit_game(liked.id, &GameBody { disliked: Some(true), ..Default::default() }, &[], None).unwrap();
        assert!(lib.delete_game(liked.id, false, &[], None).unwrap());
        assert!(lib.deleted_games().unwrap()[0].bad);
        assert!(lib.add_game_from_url(page, false, None).is_err());
        drop(dir);
    }

    #[test]
    fn a_folder_two_games_are_in_is_never_deleted() {
        let (lib, dir) = lib();
        let a = lib.add_game(&GameBody { title: Some("Lanterns".into()), ..Default::default() }, None).unwrap();
        let b = lib.add_game(&GameBody { title: Some("Harbour".into()), ..Default::default() }, None).unwrap();
        let (pa, ra) = lib.ensure_game_library_folder(a.id).unwrap();
        std::fs::write(pa.join("game.exe"), b"x").unwrap();
        lib.finish_game_folder_upload(a.id, ra.clone(), None, 1).unwrap();
        // the other is in the folder above it, and in the same one
        for theirs in [ra.split('/').next().unwrap().to_string(), ra.to_uppercase()] {
            lib.update_game(b.id, |g| {
                g.folder = theirs.clone();
                Ok(())
            })
            .unwrap();
            assert!(lib.delete_game(a.id, false, &[], None).is_err());
            assert!(lib.delete_game(b.id, false, &[], None).is_err());
            assert!(pa.join("game.exe").is_file());
            assert_eq!(lib.games_all().unwrap().len(), 2);
        }
        assert!(lib.deleted_games().unwrap().is_empty());
        drop(dir);
    }
}
