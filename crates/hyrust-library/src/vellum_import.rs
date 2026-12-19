//! Moving from the owner's Vellum: a one-time import of its stories.
//!
//! Old Vellum keeps a SQLite database (`vellum.db`) and an `authors`
//! folder of pictures beside it. This reads the database with
//! `hyrust-sqlite` (it never writes to it) and copies the pictures in.
//!
//! What becomes what:
//! - a story's columns become the story's fields, `created_at` and
//!   `updated_at` kept so "Newest saved" goes in Vellum's order;
//! - its chapters, in their order, with their keys (so the extension's
//!   saves still find them); their text cut down to a reader's tags;
//! - its tags, site's and yours apart as Vellum kept them (`origin`);
//! - each category a `category:<name>` tag, a series a `series:<name>`
//!   tag with the story's place in it;
//! - favourite, read and where the reader stopped;
//! - the reader looks: everywhere's, each author's, each story's;
//! - authors and their kept pictures (or the picture's web address).
//!
//! Importing again brings the same stories up to date (matched by
//! Vellum's id, or by the page's address for one saved here since) rather
//! than adding them twice.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use hyrust_core::now_ms;
use hyrust_sqlite::{Database, Row, TableInfo};

use crate::nexus_import::iso_ms;
use crate::types::{Change, ReaderLook, Story, StoryChapter, StoryProgress, VellumImport, VellumImportBody};
use crate::vellum::clean_tag;
use crate::{Library, LibraryError, Result};

const PREFIX: &str = "vellum:";

/// A chapter as read: its place, Vellum's id, key, title and text.
type OldChapter = (i64, i64, String, String, String);

fn sqlite(e: hyrust_sqlite::SqliteError) -> LibraryError {
    match e {
        hyrust_sqlite::SqliteError::WalPresent => LibraryError::Invalid(
            "Vellum is still writing to that database (it has a -wal file beside it): \
             copy it while Vellum is stopped, or stop Vellum first"
                .into(),
        ),
        e => LibraryError::Invalid(format!("Vellum's database: {e}")),
    }
}

fn text(row: &Row, t: &TableInfo, col: &str) -> String {
    t.column(col).ok().and_then(|i| row.text(i).ok().flatten()).unwrap_or_default()
}

fn int(row: &Row, t: &TableInfo, col: &str) -> i64 {
    t.column(col).ok().and_then(|i| row.i64(i).ok().flatten()).unwrap_or(0)
}

/// Old Vellum's reader settings (`{"fontSize": 18, "fontFamily": ...}`).
fn look(json: &str) -> ReaderLook {
    let Ok(serde_json::Value::Object(o)) = serde_json::from_str::<serde_json::Value>(json) else {
        return ReaderLook::default();
    };
    let num = |k: &str| o.get(k).and_then(serde_json::Value::as_f64);
    ReaderLook {
        font_size: num("fontSize").map(|v| v as f32),
        font: o.get("fontFamily").and_then(|v| v.as_str()).map(str::to_string),
        line_height: num("lineHeight").map(|v| v as f32),
        width: num("maxWidth").map(|v| v.max(0.0) as u32),
        theme: o.get("theme").and_then(|v| v.as_str()).map(str::to_string),
        justify: o.get("justify").and_then(serde_json::Value::as_bool),
    }
    .checked()
}

fn not_a_database(path: &Path) -> Option<String> {
    let shown = path.display();
    match std::fs::metadata(path) {
        Ok(m) if m.is_dir() => Some(format!("{shown} is a folder: give Vellum's database file (vellum.db, or a copy of it)")),
        Ok(m) if m.is_file() => match std::fs::File::open(path) {
            Ok(_) => None,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Some(format!("the server may not read {shown}: let the account it runs as read the file")),
            Err(e) => Some(format!("{shown} cannot be opened: {e}")),
        },
        Ok(_) => Some(format!("{shown} is not a file")),
        Err(_) => Some(format!("no file at {shown}")),
    }
}

impl Library {
    /// Old Vellum's stories brought in. Its database is only read.
    pub fn import_vellum(&self, body: &VellumImportBody, client: Option<&str>) -> Result<VellumImport> {
        let db_path = PathBuf::from(body.db.trim());
        if let Some(why) = not_a_database(&db_path) {
            return Err(LibraryError::Invalid(why));
        }
        let avatars = match body.avatars.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
            Some(a) => PathBuf::from(a),
            None => db_path.parent().map(|p| p.join("authors")).unwrap_or_default(),
        };
        let db = Database::open(&db_path).map_err(sqlite)?;
        let stories_t = db.table("stories").map_err(sqlite)?;
        let mut report = VellumImport::default();

        // tags by story: (name, from the site)
        let mut tag_names: HashMap<i64, String> = HashMap::new();
        if let Ok(t) = db.table("tags") {
            for row in db.scan(t).flatten() {
                tag_names.insert(int(&row, t, "id"), text(&row, t, "name"));
            }
        }
        let mut tags: HashMap<i64, Vec<(String, bool)>> = HashMap::new();
        if let Ok(t) = db.table("story_tags") {
            for row in db.scan(t).flatten() {
                if let Some(name) = tag_names.get(&int(&row, t, "tag_id")) {
                    let site = text(&row, t, "origin") != "user";
                    tags.entry(int(&row, t, "story_id")).or_default().push((name.clone(), site));
                }
            }
        }
        let mut categories: HashMap<i64, String> = HashMap::new();
        if let Ok(t) = db.table("categories") {
            for row in db.scan(t).flatten() {
                categories.insert(int(&row, t, "id"), text(&row, t, "name"));
            }
        }
        report.categories = categories.len() as u64;
        if let Ok(t) = db.table("story_categories") {
            for row in db.scan(t).flatten() {
                if let Some(name) = categories.get(&int(&row, t, "category_id")) {
                    tags.entry(int(&row, t, "story_id")).or_default().push((format!("category:{name}"), false));
                }
            }
        }
        let mut series: HashMap<i64, String> = HashMap::new();
        if let Ok(t) = db.table("series") {
            for row in db.scan(t).flatten() {
                series.insert(int(&row, t, "id"), text(&row, t, "name"));
            }
        }
        report.series = series.len() as u64;
        // chapters by story, in their order: (idx, id, key, title, html)
        let mut chapters: HashMap<i64, Vec<OldChapter>> = HashMap::new();
        if let Ok(t) = db.table("chapters") {
            for row in db.scan(t) {
                match row {
                    Ok(row) => chapters.entry(int(&row, t, "story_id")).or_default().push((
                        int(&row, t, "idx"),
                        int(&row, t, "id"),
                        text(&row, t, "ckey"),
                        text(&row, t, "title"),
                        text(&row, t, "content"),
                    )),
                    Err(e) => report.problems.push(format!("a chapter: {e}")),
                }
            }
        }
        for list in chapters.values_mut() {
            list.sort_by_key(|c| (c.0, c.1));
        }

        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        let all = self.stories_all()?;
        let now = now_ms();
        let mut changed = Vec::new();
        for row in db.scan(stories_t) {
            let row = match row {
                Ok(r) => r,
                Err(e) => {
                    report.problems.push(format!("a story: {e}"));
                    continue;
                }
            };
            let t = stories_t;
            let old_id = int(&row, t, "id");
            report.stories += 1;
            let url = text(&row, t, "source_url").trim().to_string();
            let from = format!("{PREFIX}{old_id}");
            let found = all.iter().find(|s| s.imported_from == from || (!url.is_empty() && s.source_url == url)).cloned();
            let mut story = match found {
                Some(s) => {
                    report.updated += 1;
                    s
                }
                None => {
                    report.added += 1;
                    Story { id: self.allocate_story_ids(1)?, ..Default::default() }
                }
            };
            story.imported_from = from;
            story.site = text(&row, t, "site").to_lowercase();
            story.source_url = url;
            story.source_id = text(&row, t, "source_id");
            story.title = text(&row, t, "title");
            if story.title.trim().is_empty() {
                story.title = "Untitled".into();
            }
            story.author = text(&row, t, "author");
            story.author_url = text(&row, t, "author_url");
            story.description = text(&row, t, "description");
            story.score = int(&row, t, "score");
            story.rating = text(&row, t, "rating");
            story.published = text(&row, t, "published_at");
            story.added_ms = iso_ms(&text(&row, t, "created_at")).unwrap_or(now);
            story.updated_ms = iso_ms(&text(&row, t, "updated_at")).unwrap_or(story.added_ms);
            story.favourite = int(&row, t, "favorite") != 0;
            story.read = int(&row, t, "read_flag") != 0;
            story.look = look(&text(&row, t, "settings"));
            if !story.look.is_empty() {
                report.looks += 1;
            }

            let mut site_tags = Vec::new();
            let mut all_tags: Vec<String> = story.tags.clone();
            for (name, site) in tags.get(&old_id).into_iter().flatten() {
                let Some(tag) = clean_tag(name) else { continue };
                if *site {
                    site_tags.push(tag.clone());
                }
                all_tags.push(tag);
            }
            let series_id = int(&row, t, "series_id");
            if let Some(name) = series.get(&series_id).filter(|_| series_id != 0)
                && let Some(tag) = clean_tag(&format!("series:{name}"))
            {
                let key = tag.trim_start_matches("series:").replace('_', " ");
                story.positions.insert(key, u32::try_from(int(&row, t, "series_index")).unwrap_or(0));
                all_tags.push(tag);
            }
            all_tags.sort();
            all_tags.dedup();
            site_tags.sort();
            site_tags.dedup();
            story.tags = all_tags;
            story.site_tags = site_tags;

            // the chapters, all replaced by Vellum's
            let gone: Vec<u64> = story.chapters.iter().map(|c| c.id).collect();
            let list = chapters.get(&old_id).cloned().unwrap_or_default();
            let first = self.allocate_chapter_ids(list.len() as u64)?;
            let mut texts = Vec::with_capacity(list.len());
            story.chapters = Vec::with_capacity(list.len());
            for (n, (_, _, key, title, html)) in list.into_iter().enumerate() {
                let html = hyrust_vellum::kept_html(&html);
                let id = first + n as u64;
                let words = hyrust_vellum::word_count(&html);
                story.chapters.push(StoryChapter { id, key, title, words, site_idx: None });
                texts.push((id, html));
                report.chapters += 1;
            }
            story.words = story.chapters.iter().map(|c| c.words).sum();
            // where the reader stopped: Vellum counts the chapter by its place
            story.progress = serde_json::from_str::<serde_json::Value>(&text(&row, t, "progress")).ok().and_then(|p| {
                let at = usize::try_from(p.get("chapter")?.as_u64()?).ok()?;
                let para = p.get("para").and_then(serde_json::Value::as_u64).unwrap_or(0);
                Some(StoryProgress { chapter: story.chapters.get(at)?.id, para: u32::try_from(para).unwrap_or(0) })
            });

            let json = serde_json::to_vec(&story).map_err(|e| LibraryError::Invalid(e.to_string()))?;
            let mut w = self.store.write()?;
            for c in &gone {
                w.delete_story_chapter(story.id, *c)?;
            }
            w.put_story(story.id, &json)?;
            for (c, html) in &texts {
                w.put_story_chapter(story.id, *c, html.as_bytes())?;
            }
            w.commit()?;
            changed.push(story.id);
        }
        drop(_one);

        // the reader looks and the authors, with their pictures
        let mut settings = self.vellum_settings()?;
        if let Ok(t) = db.table("app_settings") {
            for row in db.scan(t).flatten() {
                if text(&row, t, "key") == "reader" {
                    settings.look = look(&text(&row, t, "value"));
                    report.looks += 1;
                }
            }
        }
        let mut author_looks: BTreeMap<String, ReaderLook> = BTreeMap::new();
        if let Ok(t) = db.table("author_settings") {
            for row in db.scan(t).flatten() {
                author_looks.insert(text(&row, t, "author"), look(&text(&row, t, "settings")));
            }
        }
        let mut pictures: Vec<(String, String, Option<Vec<u8>>, String)> = Vec::new();
        if let Ok(t) = db.table("authors") {
            for row in db.scan(t).flatten() {
                let name = text(&row, t, "name");
                if name.trim().is_empty() {
                    continue;
                }
                report.authors += 1;
                let file = text(&row, t, "avatar");
                // only a plain file name inside the authors folder
                let plain = !file.is_empty() && file.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) && !file.starts_with('.');
                let bytes = if plain { std::fs::read(avatars.join(&file)).ok() } else { None };
                if plain && bytes.is_none() {
                    report.problems.push(format!("an author's picture ({file}) is not in {}", avatars.display()));
                }
                pictures.push((name, text(&row, t, "site"), bytes, text(&row, t, "avatar_url")));
            }
        }
        for (name, look) in author_looks {
            if !look.is_empty() {
                report.looks += 1;
                settings.authors.entry(name).or_default().look = look;
            }
        }
        {
            let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
            let json = serde_json::to_string(&settings).map_err(|e| LibraryError::Invalid(e.to_string()))?;
            let mut w = self.store.write()?;
            w.put_setting("vellum", &json)?;
            w.commit()?;
        }
        for (name, site, bytes, url) in pictures {
            let had = self.author_avatar(&name)?.is_some();
            self.keep_author(&name, &site, bytes.as_deref(), Some(url.as_str()).filter(|u| !u.is_empty()))?;
            if !had && self.author_avatar(&name)?.is_some() {
                report.avatars += 1;
            }
        }
        self.emit_by(Change::StoriesChanged { ids: changed }, client);
        Ok(report)
    }

    fn allocate_story_ids(&self, n: u64) -> Result<u64> {
        let mut w = self.store.write()?;
        let first = w.allocate_story_id()?;
        for _ in 1..n {
            w.allocate_story_id()?;
        }
        w.commit()?;
        Ok(first)
    }

    /// `n` chapter ids in a row; the first of them.
    fn allocate_chapter_ids(&self, n: u64) -> Result<u64> {
        let mut w = self.store.write()?;
        let first = w.allocate_chapter_id()?;
        for _ in 1..n {
            w.allocate_chapter_id()?;
        }
        w.commit()?;
        Ok(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{StorySearch, StorySort};

    /// An invented Vellum database (`tests/data/vellum-sample.db`, made by
    /// `make_vellum_sample.py` with old Vellum's own schema); never the
    /// owner's.
    fn sample() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("data").join("vellum-sample.db")
    }

    #[test]
    fn old_vellum_comes_in_whole_and_again_only_updates() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path().join("lib")).unwrap();
        let body = VellumImportBody { db: sample().to_string_lossy().into_owned(), avatars: None };
        let r = lib.import_vellum(&body, None).unwrap();
        assert_eq!((r.stories, r.added, r.updated, r.chapters, r.authors, r.avatars, r.categories, r.series), (3, 3, 0, 4, 2, 1, 1, 1), "{r:?}");
        assert!(r.problems.is_empty(), "{:?}", r.problems);
        // everywhere's, one author's, one story's
        assert_eq!(r.looks, 3);

        let all = lib.search_stories(&StorySearch { sort: StorySort::Added, ..Default::default() }, &[]).unwrap();
        assert_eq!(all.total, 3);
        let two = all.stories.iter().find(|c| c.title == "Invented Two").unwrap();
        let s = lib.story(two.id, &[]).unwrap();
        // chapters in Vellum's order, keys kept, text made safe
        assert_eq!(s.chapters.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(), ["k1", "k2"]);
        assert_eq!(lib.chapter_text(s.id, s.chapters[0].id, &[]).unwrap().html, "<p>Part one text.</p>");
        assert_eq!(s.words, 6);
        assert_eq!(s.tags, ["category:keepers", "made up", "series:invented saga", "your own tag"]);
        assert_eq!(s.site_tags, ["made up"]);
        assert_eq!(s.positions.get("invented saga"), Some(&1));
        assert!(s.favourite && !s.read);
        assert_eq!(s.progress, Some(StoryProgress { chapter: s.chapters[1].id, para: 3 }));
        assert_eq!(s.look.font_size, Some(24.0));
        let read = lib.story_to_read(s.id, &[]).unwrap();
        // the author's own, over everywhere's
        assert_eq!(read.look.theme.as_deref(), Some("slate"));
        assert_eq!(read.look.line_height, Some(1.8));
        assert!(lib.author_avatar("inventor").unwrap().is_some());
        assert_eq!(lib.vellum_settings().unwrap().authors["second inventor"].avatar_url, "https://example.com/av.png");
        // the extension's next save of a chapter finds it
        let exists = lib.story_exists(&s.source_url, "k2", &[]).unwrap();
        assert!(exists.exists && exists.has_chapter);

        let again = lib.import_vellum(&body, None).unwrap();
        assert_eq!((again.added, again.updated, again.avatars), (0, 3, 0));
        assert_eq!(lib.search_stories(&StorySearch::default(), &[]).unwrap().total, 3);
        // the old chapters' text went with them
        let s = lib.story(two.id, &[]).unwrap();
        assert_eq!(lib.store.read().unwrap().story_chapters(s.id).unwrap().len(), 2);
    }

    #[test]
    fn a_folder_or_a_missing_file_says_what_to_give() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path().join("lib")).unwrap();
        let folder = VellumImportBody { db: dir.path().to_string_lossy().into_owned(), avatars: None };
        assert!(lib.import_vellum(&folder, None).unwrap_err().to_string().contains("is a folder"));
        let missing = VellumImportBody { db: dir.path().join("nope.db").to_string_lossy().into_owned(), avatars: None };
        assert!(lib.import_vellum(&missing, None).unwrap_err().to_string().contains("no file"));
    }
}
