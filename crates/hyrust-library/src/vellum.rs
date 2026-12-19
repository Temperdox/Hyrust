//! Vellum, the stories app: stories kept beside the files and games, in
//! the same database (so backups hold them), with tags in the tag
//! system's form.
//!
//! A story is one JSON record in the store's `stories` table, listing its
//! chapters; each chapter's text is kept apart in `story_chapters`, so a
//! list never reads text. There are hundreds of stories, a few thousand at
//! most: a search reads them all (kept in memory until the store next
//! changes) and tests each, as Nexus does.
//!
//! What it keeps from the owner's Vellum: a save finds its story by the
//! page's address and merges chapters by their key, never dropping one;
//! saving again replaces only the site's tags, never yours; the reader
//! look in three levels (everywhere, an author's, a story's); "more like
//! this" by shared tags; categories as `category:<name>` tags and a series
//! as a `series:<name>` tag with an order (Nexus's collections).
//!
//! Authors' pictures are kept in `vellum/avatars/` under the library root.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use hyrust_core::{Tag, now_ms};
use hyrust_index::{Predicate, parse_term, tag_glob};

use crate::types::{
    AuthorRecord, Change, ChapterText, GameTag, ReaderLook, Story, StoryAuthor, StoryBody, StoryCard, StoryChapter, StoryExists, StoryList, StorySave, StorySaved, StorySearch,
    StorySort, StoryToRead, VellumSettings,
};
use crate::{Library, LibraryError, Result};

/// The sites a save may name.
pub const SITES: [&str; 4] = ["ao3", "sofurry", "furaffinity", "inkbunny"];
/// Most stories one search answers with.
const MOST_AT_ONCE: usize = 2_000;
/// The largest author's picture kept (old Vellum's).
const LARGEST_AVATAR: usize = 4 * 1024 * 1024;
/// The settings key Vellum's settings are kept under.
const SETTINGS_KEY: &str = "vellum";
/// A FurAffinity description longer than this many words is the story
/// itself, posted there (old Vellum's rule).
const FA_LONG_DESCRIPTION: usize = 200;

/// A tag as stories keep it: the quotes sites put round a tag dropped
/// (`"slow burn"` and `slow burn` are one), spaces squeezed, then the tag
/// system's form; None when it is not a tag at all. Apostrophes are the
/// words' own and stay.
pub fn clean_tag(raw: &str) -> Option<String> {
    let unquoted: String = raw.chars().filter(|c| !matches!(c, '"' | '\u{201c}' | '\u{201d}' | '\u{ab}' | '\u{bb}' | '\u{300c}' | '\u{300d}')).collect();
    let squeezed = unquoted.split_whitespace().collect::<Vec<_>>().join(" ");
    Tag::parse(&squeezed).ok().map(|t| t.to_string())
}

fn tags_from(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = raw.iter().filter_map(|t| clean_tag(t)).collect();
    out.sort();
    out.dedup();
    out
}

/// `_` and a space are the same inside a tag, as in file searches.
fn same(text: &str) -> String {
    text.replace('_', " ")
}

fn answers(p: &Predicate, tags: &[String]) -> bool {
    match p {
        Predicate::Tag(t) => tags.contains(&same(&t.to_string())),
        Predicate::Namespace(ns) => {
            let ns = same(ns);
            tags.iter().any(|g| g.split_once(':').is_some_and(|(n, _)| n == ns))
        }
        Predicate::Wildcard(w) => tags.iter().any(|g| tag_glob(w, g)),
        Predicate::Not(inner) => !answers(inner, tags),
        Predicate::And(all) => all.iter().all(|p| answers(p, tags)),
        Predicate::Or(any) => any.iter().any(|p| answers(p, tags)),
        Predicate::System(_) => false,
    }
}

fn tags_of(s: &Story) -> Vec<String> {
    s.tags.iter().map(|t| same(t)).collect()
}

fn hiding(hidden: &[String]) -> Vec<Predicate> {
    hidden.iter().filter_map(|t| parse_term(t).ok()).collect()
}

fn is_hidden(s: &Story, hiding: &[Predicate]) -> bool {
    !hiding.is_empty() && {
        let tags = tags_of(s);
        hiding.iter().any(|p| answers(p, &tags))
    }
}

fn text_of(v: &str, longest: usize) -> String {
    v.trim().chars().take(longest).collect()
}

/// The first `most` words of a summary, with an ellipsis when cut.
fn summary_of(description: &str, most: usize) -> String {
    let words: Vec<&str> = description.split_whitespace().collect();
    if words.len() > most {
        format!("{}\u{2026}", words[..most].join(" ").trim_end_matches([',', '.', ';', ':']))
    } else {
        words.join(" ")
    }
}

/// A series a story is in: its `series:` tags' names.
fn series_of(s: &Story) -> Vec<String> {
    s.tags.iter().filter_map(|t| t.strip_prefix("series:")).map(same).collect()
}

fn card(s: &Story) -> StoryCard {
    let series = series_of(s).into_iter().next().map(|name| {
        let at = s.positions.get(&name).copied().unwrap_or(0);
        (name, at)
    });
    StoryCard {
        id: s.id,
        title: s.title.clone(),
        author: s.author.clone(),
        site: s.site.clone(),
        summary: summary_of(&s.description, 60),
        score: s.score,
        rating: s.rating.clone(),
        words: s.words,
        chapters: s.chapters.len() as u32,
        favourite: s.favourite,
        read: s.read,
        started: s.progress.is_some(),
        published: s.published.clone(),
        added_ms: s.added_ms,
        tags: s.tags.iter().filter(|t| !t.starts_with("category:") && !t.starts_with("series:")).take(8).cloned().collect(),
        series,
    }
}

/// The one series a search is for, when it names exactly one.
fn one_series(terms: &[String]) -> Option<String> {
    let mut found = terms.iter().filter_map(|t| {
        let t = Tag::parse(t).ok()?;
        (t.namespace() == "series" && !t.subtag().contains('*')).then(|| same(t.subtag()))
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

fn invalid(why: impl Into<String>) -> LibraryError {
    LibraryError::Invalid(why.into())
}

/// A file sent as base64 (a `data:` address's or bare), decoded.
pub fn decode_file(raw: &str) -> Result<Vec<u8>> {
    base64(raw)
}

fn base64(raw: &str) -> Result<Vec<u8>> {
    // `data:...;base64,` in front is the browser's way of giving one
    let raw = raw.split_once(";base64,").map_or(raw, |(_, b)| b);
    decode_base64(raw.trim()).ok_or_else(|| invalid("that file is not base64"))
}

/// Standard base64 (padding optional, white space ignored).
fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Where a new chapter goes: before the first whose place on the site is
/// later than its own; with no place of its own, at the end.
fn place_for(chapters: &[StoryChapter], site_idx: Option<u32>) -> usize {
    site_idx.and_then(|i| chapters.iter().position(|c| c.site_idx.is_some_and(|o| o > i))).unwrap_or(chapters.len())
}

impl Library {
    // ------------------------------------------------------------ reading

    /// Every story, as stored, read again only after the store changed.
    pub fn stories_all(&self) -> Result<Arc<Vec<Story>>> {
        let generation = self.store.generation();
        if let Some((g, stories)) = self.stories.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
            && *g == generation
        {
            return Ok(Arc::clone(stories));
        }
        let rows = self.store.read()?.stories()?;
        let mut stories = Vec::with_capacity(rows.len());
        for (id, json) in rows {
            match serde_json::from_slice::<Story>(&json) {
                Ok(mut s) => {
                    s.id = id;
                    stories.push(s);
                }
                Err(e) => tracing_warn(&format!("story {id} unreadable: {e}")),
            }
        }
        let stories = Arc::new(stories);
        *self.stories.lock().unwrap_or_else(|e| e.into_inner()) = Some((generation, Arc::clone(&stories)));
        Ok(stories)
    }

    /// One story, if the hidden list lets the caller see it.
    pub fn story(&self, id: u64, hidden: &[String]) -> Result<Story> {
        let hiding = hiding(hidden);
        self.stories_all()?.iter().find(|s| s.id == id && !is_hidden(s, &hiding)).cloned().ok_or(LibraryError::NoSuchStory(id))
    }

    /// The stories a caller may see, counted for the statistics page, and
    /// when each was added.
    pub fn story_stats(&self, hidden: &[String]) -> Result<(hyrust_api_types::StoryStats, Vec<u64>)> {
        let hiding = hiding(hidden);
        let mut s = hyrust_api_types::StoryStats::default();
        let (mut sites, mut ratings): (BTreeMap<String, u64>, BTreeMap<String, u64>) = (BTreeMap::new(), BTreeMap::new());
        let mut authors: HashSet<&str> = HashSet::new();
        let mut added = Vec::new();
        let all = self.stories_all()?;
        for story in all.iter().filter(|s| !is_hidden(s, &hiding)) {
            s.stories += 1;
            s.chapters += story.chapters.len() as u64;
            s.words += story.words;
            s.read += u64::from(story.read);
            s.started += u64::from(story.progress.is_some() && !story.read);
            s.favourites += u64::from(story.favourite);
            if !story.author.trim().is_empty() {
                authors.insert(story.author.as_str());
            }
            let named = |v: &str| if v.trim().is_empty() { "not known".to_string() } else { v.trim().to_string() };
            *sites.entry(named(&story.site)).or_default() += 1;
            *ratings.entry(named(&story.rating)).or_default() += 1;
            added.push(story.added_ms);
        }
        s.authors = authors.len() as u64;
        (s.sites, s.ratings) = (crate::activity::most_first(sites), crate::activity::most_first(ratings));
        (s.oldest_ms, s.newest_ms) = (added.iter().min().copied(), added.iter().max().copied());
        Ok((s, added))
    }

    pub fn search_stories(&self, req: &StorySearch, hidden: &[String]) -> Result<StoryList> {
        let hiding = hiding(hidden);
        let terms: Vec<Predicate> = req.terms.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).map(parse_term).collect::<std::result::Result<_, _>>()?;
        if terms.iter().any(|p| matches!(p, Predicate::System(_)) || matches!(p, Predicate::Not(i) if matches!(**i, Predicate::System(_)))) {
            return Err(invalid("system: searches are for files, not stories"));
        }
        let words: Vec<String> = req.text.split_whitespace().map(str::to_lowercase).collect();
        let site = req.site.trim().to_lowercase();
        let author = req.author.trim();
        let all = self.stories_all()?;
        let mut found: Vec<&Story> = all
            .iter()
            .filter(|s| {
                if (req.favourites && !s.favourite) || (req.unread && s.read) || s.score < req.min_score {
                    return false;
                }
                if (!site.is_empty() && s.site != site) || (!author.is_empty() && s.author != author) {
                    return false;
                }
                if !words.is_empty() {
                    let hay = format!("{} {} {}", s.title, s.author, s.description).to_lowercase();
                    if !words.iter().all(|w| hay.contains(w.as_str())) {
                        return false;
                    }
                }
                let tags = tags_of(s);
                terms.iter().all(|p| answers(p, &tags)) && !hiding.iter().any(|p| answers(p, &tags))
            })
            .collect();
        let lower = |v: &str| v.to_lowercase();
        // ties in the order they were saved
        match req.sort {
            StorySort::Added => found.sort_by_key(|s| (s.added_ms, s.id)),
            StorySort::Published => found.sort_by_cached_key(|s| (s.published.clone(), s.id)),
            StorySort::Score => found.sort_by_key(|s| (s.score, s.id)),
            StorySort::Title => found.sort_by_cached_key(|s| lower(&s.title)),
            StorySort::Author => found.sort_by_cached_key(|s| (lower(&s.author), lower(&s.title))),
            StorySort::Words => found.sort_by_key(|s| (s.words, s.id)),
            StorySort::Series => match one_series(&req.terms) {
                Some(name) => found.sort_by_key(|s| (s.positions.get(&name).copied().unwrap_or(u32::MAX), s.id)),
                None => found.sort_by_cached_key(|s| lower(&s.title)),
            },
        }
        if req.descending {
            found.reverse();
        }
        let total = found.len();
        let limit = req.limit.unwrap_or(500).clamp(1, MOST_AT_ONCE);
        let stories = found.into_iter().skip(req.offset).take(limit).map(card).collect();
        Ok(StoryList { total, offset: req.offset, stories })
    }

    /// Tags on the stories the caller can see, most used first; `like`
    /// narrows them as Nexus's game tags.
    pub fn story_tags(&self, like: &str, hidden: &[String], limit: usize) -> Result<Vec<GameTag>> {
        let hiding = hiding(hidden);
        let like = same(like.trim().trim_start_matches('-')).to_lowercase();
        let mut counts: HashMap<&str, u64> = HashMap::new();
        let all = self.stories_all()?;
        for s in all.iter().filter(|s| !is_hidden(s, &hiding)) {
            for t in &s.tags {
                *counts.entry(t.as_str()).or_default() += 1;
            }
        }
        let matches = |t: &str| {
            let t = same(t);
            like.is_empty() || t.starts_with(&like) || t.split([' ', ':']).any(|w| w.starts_with(&like))
        };
        let mut out: Vec<GameTag> = counts.into_iter().filter(|(t, _)| matches(t)).map(|(t, count)| GameTag { tag: t.to_string(), count }).collect();
        out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tag.cmp(&b.tag)));
        out.truncate(limit.clamp(1, 5000));
        Ok(out)
    }

    /// The authors of the stories the caller can see, by name.
    pub fn story_authors(&self, hidden: &[String]) -> Result<Vec<StoryAuthor>> {
        let hiding = hiding(hidden);
        let settings = self.vellum_settings()?;
        let mut by: BTreeMap<String, StoryAuthor> = BTreeMap::new();
        for s in self.stories_all()?.iter().filter(|s| !is_hidden(s, &hiding) && !s.author.trim().is_empty()) {
            let a = by.entry(s.author.clone()).or_insert_with(|| {
                let kept = settings.authors.get(&s.author);
                StoryAuthor {
                    name: s.author.clone(),
                    site: s.site.clone(),
                    stories: 0,
                    avatar: kept.is_some_and(|k| !k.avatar.is_empty()),
                    look: kept.map(|k| k.look.clone()).unwrap_or_default(),
                }
            });
            a.stories += 1;
        }
        Ok(by.into_values().collect())
    }

    /// Whether a page's story, and that chapter of it, is here.
    pub fn story_exists(&self, url: &str, ckey: &str, hidden: &[String]) -> Result<StoryExists> {
        let hiding = hiding(hidden);
        let all = self.stories_all()?;
        let Some(s) = all.iter().find(|s| s.source_url == url.trim() && !is_hidden(s, &hiding)) else {
            return Ok(StoryExists::default());
        };
        Ok(StoryExists {
            exists: true,
            id: Some(s.id),
            has_chapter: !ckey.is_empty() && s.chapters.iter().any(|c| c.key == ckey),
            chapters: s.chapters.len() as u32,
        })
    }

    /// A story to read, with its look laid together from the three levels.
    pub fn story_to_read(&self, id: u64, hidden: &[String]) -> Result<StoryToRead> {
        let story = self.story(id, hidden)?;
        let settings = self.vellum_settings()?;
        let author_look = settings.authors.get(&story.author).map(|a| a.look.clone()).unwrap_or_default();
        let look = ReaderLook::standard().under(&settings.look).under(&author_look).under(&story.look);
        Ok(StoryToRead { story, look, author_look })
    }

    /// One chapter's text.
    pub fn chapter_text(&self, id: u64, chapter: u64, hidden: &[String]) -> Result<ChapterText> {
        let story = self.story(id, hidden)?;
        let Some(c) = story.chapters.iter().find(|c| c.id == chapter) else {
            return Err(invalid(format!("story {id} has no chapter {chapter}")));
        };
        let html = self.store.read()?.story_chapter(id, chapter)?.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        Ok(ChapterText { id: chapter, title: c.title.clone(), html })
    }

    /// Other stories with the most tags in common (then the best scored):
    /// "more like this".
    pub fn similar_stories(&self, id: u64, hidden: &[String], limit: usize) -> Result<Vec<StoryCard>> {
        let hiding = hiding(hidden);
        let story = self.story(id, hidden)?;
        let mine: HashSet<&str> = story.tags.iter().map(String::as_str).collect();
        let all = self.stories_all()?;
        let mut found: Vec<(usize, &Story)> = all
            .iter()
            .filter(|s| s.id != id && !is_hidden(s, &hiding))
            .map(|s| (s.tags.iter().filter(|t| mine.contains(t.as_str())).count(), s))
            .filter(|(n, _)| *n > 0)
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.score.cmp(&a.1.score)).then(a.1.id.cmp(&b.1.id)));
        Ok(found.into_iter().take(limit.clamp(1, 100)).map(|(_, s)| card(s)).collect())
    }

    // ------------------------------------------------------------ writing

    /// Write a story (it keeps its id), and chapter texts with it, and say so.
    fn put_story(&self, story: &Story, texts: &[(u64, String)], gone: &[u64], client: Option<&str>) -> Result<()> {
        let json = serde_json::to_vec(story).map_err(|e| invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_story(story.id, &json)?;
        for (chapter, html) in texts {
            w.put_story_chapter(story.id, *chapter, html.as_bytes())?;
        }
        for chapter in gone {
            w.delete_story_chapter(story.id, *chapter)?;
        }
        w.commit()?;
        self.emit_by(Change::StoriesChanged { ids: vec![story.id] }, client);
        Ok(())
    }

    /// The words of a story's chapters, counted again from their text.
    fn recount(&self, story: &mut Story, texts: &[(u64, String)]) -> Result<()> {
        let r = self.store.read()?;
        for c in &mut story.chapters {
            if let Some((_, html)) = texts.iter().find(|(id, _)| *id == c.id) {
                c.words = hyrust_vellum::word_count(html);
            } else if let Some(b) = r.story_chapter(story.id, c.id)? {
                c.words = hyrust_vellum::word_count(&String::from_utf8_lossy(&b));
            }
        }
        story.words = story.chapters.iter().map(|c| c.words).sum();
        Ok(())
    }

    /// A story page read by the extension: the story it is (found by its
    /// address), made or brought up to date; its chapters merged in by
    /// their keys (one already here replaced, a new one put in its place);
    /// the site's tags replaced and yours kept. Nothing is ever dropped.
    pub fn save_story(&self, save: &StorySave, client: Option<&str>) -> Result<StorySaved> {
        let site = save.site.trim().to_lowercase();
        if !SITES.contains(&site.as_str()) {
            return Err(invalid(format!("site must be one of {}", SITES.join(", "))));
        }
        let url = text_of(&save.source_url, 2000);
        if url.is_empty() {
            return Err(invalid("a save needs the page's address (source_url)"));
        }
        // FurAffinity authors sometimes post the whole story in the
        // description: a long one becomes the body when the page has none,
        // and the summary keeps only its start
        let desc_text = save.description.clone().unwrap_or_default();
        let desc_html = save.description_html.clone().filter(|d| !d.trim().is_empty()).unwrap_or_else(|| desc_text.clone());
        let fa_long = site == "furaffinity" && desc_text.split_whitespace().count() > FA_LONG_DESCRIPTION;
        let summary = if fa_long { summary_of(&hyrust_vellum::clean::text_of(&desc_html), 60) } else { text_of(&desc_text, 20_000) };

        // each chapter's text before anything is written: a file that
        // cannot be read fails the save, leaving the story as it was
        let mut incoming: Vec<(Option<String>, Option<u32>, String, String)> = Vec::new();
        let chapters: Vec<crate::types::StorySaveChapter> = if save.chapters.is_empty() {
            vec![crate::types::StorySaveChapter { title: save.title.clone(), content: save.content.clone(), ..Default::default() }]
        } else {
            save.chapters.clone()
        };
        for ch in &chapters {
            let raw = match &ch.file_b64 {
                Some(b) => hyrust_vellum::file_to_html(&base64(b)?, ch.file_mime.as_deref().unwrap_or(""), ch.file_name.as_deref().unwrap_or("")).map_err(|e| invalid(e.to_string()))?,
                None => ch.content.clone().unwrap_or_default(),
            };
            let mut html = hyrust_vellum::reader_html(&raw);
            if fa_long && thin(&html) {
                html = hyrust_vellum::reader_html(&fa_description_html(&desc_html));
            }
            incoming.push((ch.ckey.clone().filter(|k| !k.trim().is_empty()), ch.idx, text_of(ch.title.as_deref().unwrap_or(""), 500), html));
        }

        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        let now = now_ms();
        let found = self.stories_all()?.iter().find(|s| s.source_url == url).cloned();
        let updated = found.is_some();
        let mut story = match found {
            Some(s) => s,
            None => Story { id: self.allocate_story_id()?, source_url: url.clone(), added_ms: now, ..Default::default() },
        };
        let set = |mine: &mut String, theirs: &Option<String>, longest: usize| {
            if let Some(v) = theirs.as_deref().map(|v| text_of(v, longest)).filter(|v| !v.is_empty()) {
                *mine = v;
            }
        };
        story.site = site.clone();
        set(&mut story.source_id, &save.source_id, 200);
        set(&mut story.title, &save.title, 500);
        set(&mut story.author, &save.author, 200);
        set(&mut story.author_url, &save.author_url, 2000);
        set(&mut story.rating, &save.rating, 80);
        set(&mut story.published, &save.published_at, 80);
        // a parser that missed the summary leaves the one kept alone
        if !summary.trim().is_empty() {
            story.description = summary;
        }
        if let Some(score) = save.score {
            story.score = score;
        }
        if story.title.is_empty() {
            story.title = "Untitled".into();
        }
        let site_tags = tags_from(&save.tags);
        let yours: Vec<String> = story.tags.iter().filter(|t| !story.site_tags.contains(t)).cloned().collect();
        story.tags = tags_from(&yours.into_iter().chain(site_tags.iter().cloned()).collect::<Vec<_>>());
        story.site_tags = site_tags;

        let mut texts = Vec::new();
        for (key, idx, title, html) in incoming {
            let at = key.as_ref().and_then(|k| story.chapters.iter().position(|c| &c.key == k));
            let chapter = match at {
                Some(i) => {
                    let mut c = story.chapters.remove(i);
                    if !title.is_empty() {
                        c.title = title;
                    }
                    c.site_idx = idx.or(c.site_idx);
                    c
                }
                None => StoryChapter { id: self.allocate_chapter_id()?, key: key.unwrap_or_default(), title, words: 0, site_idx: idx },
            };
            let place = if at.is_some() && idx.is_none() { at.unwrap_or(story.chapters.len()) } else { place_for(&story.chapters, chapter.site_idx) };
            texts.push((chapter.id, html));
            story.chapters.insert(place.min(story.chapters.len()), chapter);
        }
        self.recount(&mut story, &texts)?;
        story.updated_ms = now;
        self.put_story(&story, &texts, &[], client)?;
        drop(_one);
        if let Some(author) = save.author.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
            let bytes = save.author_avatar_b64.as_deref().and_then(|b| base64(b).ok());
            // a picture that will not keep is cosmetic: never fails a save
            let _ = self.keep_author(author, &site, bytes.as_deref(), save.author_avatar_url.as_deref());
        }
        Ok(StorySaved { id: story.id, updated, chapters: story.chapters.len() as u32 })
    }

    fn allocate_story_id(&self) -> Result<u64> {
        let mut w = self.store.write()?;
        let id = w.allocate_story_id()?;
        w.commit()?;
        Ok(id)
    }

    fn allocate_chapter_id(&self) -> Result<u64> {
        let mut w = self.store.write()?;
        let id = w.allocate_chapter_id()?;
        w.commit()?;
        Ok(id)
    }

    /// Change what the body gives.
    pub fn edit_story(&self, id: u64, body: &StoryBody, hidden: &[String], client: Option<&str>) -> Result<Story> {
        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.story(id, hidden)?;
        let set = |mine: &mut String, theirs: &Option<String>, longest: usize| {
            if let Some(v) = theirs {
                *mine = text_of(v, longest);
            }
        };
        set(&mut s.title, &body.title, 500);
        set(&mut s.author, &body.author, 200);
        set(&mut s.description, &body.description, 20_000);
        set(&mut s.rating, &body.rating, 80);
        if s.title.is_empty() {
            return Err(invalid("a story needs a title"));
        }
        if let Some(f) = body.favourite {
            s.favourite = f;
        }
        if let Some(r) = body.read {
            s.read = r;
        }
        for raw in &body.add_tags {
            let t = clean_tag(raw).ok_or_else(|| invalid(format!("{raw:?} is not a tag")))?;
            if !s.tags.contains(&t) {
                // a story joining a series goes to its end
                if let Some(name) = t.strip_prefix("series:").map(same) {
                    let last = self.stories_all()?.iter().filter_map(|o| o.positions.get(&name).copied()).max();
                    s.positions.insert(name, last.map_or(0, |l| l + 1));
                }
                s.tags.push(t);
            }
        }
        for raw in &body.remove_tags {
            let t = clean_tag(raw).unwrap_or_else(|| raw.trim().to_string());
            s.tags.retain(|x| *x != t);
            s.site_tags.retain(|x| *x != t);
            if let Some(name) = t.strip_prefix("series:") {
                s.positions.remove(&same(name));
            }
        }
        s.tags.sort();
        if let Some(look) = &body.look {
            s.look = look.checked();
        }
        if let Some(p) = &body.progress {
            s.progress = p.clone();
        }
        if let Some(order) = &body.chapter_order {
            let mut rest = std::mem::take(&mut s.chapters);
            let mut ordered = Vec::with_capacity(rest.len());
            for cid in order {
                if let Some(i) = rest.iter().position(|c| c.id == *cid) {
                    ordered.push(rest.remove(i));
                }
            }
            ordered.extend(rest);
            s.chapters = ordered;
        }
        s.updated_ms = now_ms();
        self.put_story(&s, &[], &[], client)?;
        Ok(s)
    }

    /// A story's place in a series, the others in it moved to make room.
    pub fn move_in_series(&self, series: &str, order: &[u64], hidden: &[String], client: Option<&str>) -> Result<()> {
        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        let name = same(series.trim());
        let tag = clean_tag(&format!("series:{name}")).ok_or_else(|| invalid("no such series"))?;
        let hiding = hiding(hidden);
        let all = self.stories_all()?;
        let mut members: Vec<Story> = all.iter().filter(|s| s.tags.contains(&tag) && !is_hidden(s, &hiding)).cloned().collect();
        members.sort_by_key(|s| (order.iter().position(|o| *o == s.id).unwrap_or(usize::MAX), s.positions.get(&name).copied().unwrap_or(u32::MAX), s.id));
        let mut w = self.store.write()?;
        let mut ids = Vec::new();
        for (i, mut s) in members.into_iter().enumerate() {
            s.positions.insert(name.clone(), i as u32);
            w.put_story(s.id, &serde_json::to_vec(&s).map_err(|e| invalid(e.to_string()))?)?;
            ids.push(s.id);
        }
        w.commit()?;
        self.emit_by(Change::StoriesChanged { ids }, client);
        Ok(())
    }

    pub fn delete_story(&self, id: u64, hidden: &[String], client: Option<&str>) -> Result<bool> {
        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        self.story(id, hidden)?;
        let existed = {
            let mut w = self.store.write()?;
            let existed = w.delete_story(id)?;
            w.commit()?;
            existed
        };
        self.emit_by(Change::StoriesChanged { ids: vec![id] }, client);
        Ok(existed)
    }

    /// One chapter taken out (a botched capture, or one saved twice under
    /// two keys). The last one going leaves the story, to save into again.
    pub fn delete_story_chapter(&self, id: u64, chapter: u64, hidden: &[String], client: Option<&str>) -> Result<Story> {
        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.story(id, hidden)?;
        let before = s.chapters.len();
        s.chapters.retain(|c| c.id != chapter);
        if s.chapters.len() == before {
            return Err(invalid(format!("story {id} has no chapter {chapter}")));
        }
        if s.progress.as_ref().is_some_and(|p| p.chapter == chapter) {
            s.progress = None;
        }
        s.words = s.chapters.iter().map(|c| c.words).sum();
        s.updated_ms = now_ms();
        self.put_story(&s, &[], &[chapter], client)?;
        Ok(s)
    }

    /// A story's chapters all replaced by one read from a file (EPUB,
    /// DOCX, ODT, RTF, text or HTML): for a page that only links its story.
    pub fn import_story_file(&self, id: u64, data: &[u8], mime: &str, name: &str, hidden: &[String], client: Option<&str>) -> Result<Story> {
        let raw = hyrust_vellum::file_to_html(data, mime, name).map_err(|e| invalid(e.to_string()))?;
        let html = hyrust_vellum::reader_html(&raw);
        if hyrust_vellum::clean::text_of(&html).trim().chars().count() < 40 {
            return Err(invalid("no readable text came out of that file"));
        }
        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.story(id, hidden)?;
        let gone: Vec<u64> = s.chapters.iter().map(|c| c.id).collect();
        let chapter = StoryChapter { id: self.allocate_chapter_id()?, key: "file".into(), title: String::new(), words: 0, site_idx: None };
        let texts = vec![(chapter.id, html)];
        s.chapters = vec![chapter];
        s.progress = None;
        self.recount(&mut s, &texts)?;
        s.updated_ms = now_ms();
        self.put_story(&s, &texts, &gone, client)?;
        Ok(s)
    }

    /// `from`'s chapters moved to the end of `into`'s (its tags joining
    /// them), then `from` removed: one story dragged onto another.
    pub fn merge_stories(&self, into: u64, from: u64, hidden: &[String], client: Option<&str>) -> Result<Story> {
        if into == from {
            return Err(invalid("a story cannot be merged into itself"));
        }
        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut target = self.story(into, hidden)?;
        let source = self.story(from, hidden)?;
        // a lone untitled chapter is named for its story first, so the
        // two stories' chapters can be told apart
        if target.chapters.len() == 1 && target.chapters[0].title.is_empty() {
            target.chapters[0].title = target.title.clone();
        }
        let r = self.store.read()?;
        let mut texts = Vec::new();
        for c in &source.chapters {
            let html = r.story_chapter(from, c.id)?.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let key = format!("{}#{}", if source.source_url.is_empty() { format!("story{from}") } else { source.source_url.clone() }, c.id);
            let title = if c.title.is_empty() { source.title.clone() } else { c.title.clone() };
            let moved = StoryChapter { id: self.allocate_chapter_id()?, key, title, words: c.words, site_idx: None };
            texts.push((moved.id, html));
            target.chapters.push(moved);
        }
        drop(r);
        for t in &source.tags {
            if !target.tags.contains(t) {
                target.tags.push(t.clone());
            }
        }
        target.tags.sort();
        target.favourite |= source.favourite;
        self.recount(&mut target, &texts)?;
        target.updated_ms = now_ms();
        let json = serde_json::to_vec(&target).map_err(|e| invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_story(into, &json)?;
        for (chapter, html) in &texts {
            w.put_story_chapter(into, *chapter, html.as_bytes())?;
        }
        w.delete_story(from)?;
        w.commit()?;
        self.emit_by(Change::StoriesChanged { ids: vec![into, from] }, client);
        Ok(target)
    }

    /// A tag renamed on every story the caller can see; onto a tag a
    /// story has already, the two become one. Gives how many changed.
    pub fn rename_story_tag(&self, from: &str, to: &str, hidden: &[String], client: Option<&str>) -> Result<u64> {
        let from = clean_tag(from).ok_or_else(|| invalid(format!("{from:?} is not a tag")))?;
        let to = clean_tag(to).ok_or_else(|| invalid(format!("{to:?} is not a tag")))?;
        self.change_story_tag(&from, Some(&to), hidden, client)
    }

    /// A tag taken off every story the caller can see.
    pub fn remove_story_tag(&self, tag: &str, hidden: &[String], client: Option<&str>) -> Result<u64> {
        let tag = clean_tag(tag).unwrap_or_else(|| tag.trim().to_string());
        self.change_story_tag(&tag, None, hidden, client)
    }

    fn change_story_tag(&self, from: &str, to: Option<&str>, hidden: &[String], client: Option<&str>) -> Result<u64> {
        if to == Some(from) {
            return Ok(0);
        }
        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        let hiding = hiding(hidden);
        let all = self.stories_all()?;
        let mut w = self.store.write()?;
        let mut ids = Vec::new();
        for s in all.iter().filter(|s| s.tags.iter().any(|t| t == from) && !is_hidden(s, &hiding)) {
            let mut s = s.clone();
            let swap = |list: &mut Vec<String>| {
                let had = list.iter().any(|t| t == from);
                list.retain(|t| t != from);
                if let Some(to) = to
                    && had
                    && !list.iter().any(|t| t == to)
                {
                    list.push(to.to_string());
                }
                list.sort();
            };
            swap(&mut s.tags);
            swap(&mut s.site_tags);
            // a series renamed keeps its order
            if let Some(old) = from.strip_prefix("series:").map(same)
                && let Some(at) = s.positions.remove(&old)
                && let Some(new) = to.and_then(|t| t.strip_prefix("series:")).map(same)
            {
                s.positions.entry(new).or_insert(at);
            }
            s.updated_ms = now_ms();
            w.put_story(s.id, &serde_json::to_vec(&s).map_err(|e| invalid(e.to_string()))?)?;
            ids.push(s.id);
        }
        w.commit()?;
        let n = ids.len() as u64;
        if n > 0 {
            self.emit_by(Change::StoriesChanged { ids }, client);
        }
        Ok(n)
    }

    // ---------------------------------------------------- authors, looks

    /// Vellum's settings: the everywhere look, and the authors kept.
    pub fn vellum_settings(&self) -> Result<VellumSettings> {
        match self.store.read()?.setting(SETTINGS_KEY)? {
            Some(json) => serde_json::from_str(&json).map_err(|e| invalid(format!("Vellum's settings are unreadable: {e}"))),
            None => Ok(VellumSettings::default()),
        }
    }

    fn put_vellum_settings(&self, s: &VellumSettings, client: Option<&str>) -> Result<()> {
        let json = serde_json::to_string(s).map_err(|e| invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(SETTINGS_KEY, &json)?;
        w.commit()?;
        self.emit_by(Change::StoriesChanged { ids: Vec::new() }, client);
        Ok(())
    }

    /// The everywhere reader look, in place of what it was.
    pub fn set_reader_look(&self, look: &ReaderLook, client: Option<&str>) -> Result<ReaderLook> {
        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.vellum_settings()?;
        s.look = look.checked();
        self.put_vellum_settings(&s, client)?;
        Ok(s.look)
    }

    /// An author's own reader look, in place of what it was (empty: none).
    pub fn set_author_look(&self, author: &str, look: &ReaderLook, client: Option<&str>) -> Result<ReaderLook> {
        let author = author.trim();
        if author.is_empty() {
            return Err(invalid("which author?"));
        }
        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.vellum_settings()?;
        let look = look.checked();
        s.authors.entry(author.to_string()).or_default().look = look.clone();
        self.put_vellum_settings(&s, client)?;
        Ok(look)
    }

    /// Every author's and story's own look cleared: everywhere's alone counts.
    pub fn clear_reader_looks(&self, client: Option<&str>) -> Result<u64> {
        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.vellum_settings()?;
        let mut n = 0;
        for a in s.authors.values_mut() {
            if !a.look.is_empty() {
                a.look = ReaderLook::default();
                n += 1;
            }
        }
        self.put_vellum_settings(&s, client)?;
        let all = self.stories_all()?;
        let mut w = self.store.write()?;
        let mut ids = Vec::new();
        for st in all.iter().filter(|st| !st.look.is_empty()) {
            let mut st = st.clone();
            st.look = ReaderLook::default();
            w.put_story(st.id, &serde_json::to_vec(&st).map_err(|e| invalid(e.to_string()))?)?;
            ids.push(st.id);
        }
        w.commit()?;
        n += ids.len() as u64;
        self.emit_by(Change::StoriesChanged { ids }, client);
        Ok(n)
    }

    /// Where authors' pictures are kept.
    pub fn avatars_dir(&self) -> PathBuf {
        self.root().join("vellum").join("avatars")
    }

    /// An author known: made if new, with a picture when one comes and
    /// they have none yet (bytes win over a web address).
    pub(crate) fn keep_author(&self, name: &str, site: &str, bytes: Option<&[u8]>, url: Option<&str>) -> Result<()> {
        let _one = self.stories_write.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.vellum_settings()?;
        let had = s.authors.get(name).cloned();
        let a = s.authors.entry(name.to_string()).or_insert_with(|| AuthorRecord { site: site.to_string(), ..Default::default() });
        if a.avatar.is_empty()
            && let Some(bytes) = bytes
            && let Ok(kept) = self.keep_avatar(name, bytes)
        {
            a.avatar = kept;
            a.avatar_url.clear();
        }
        if a.avatar.is_empty()
            && a.avatar_url.is_empty()
            && let Some(url) = url.map(str::trim).filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        {
            a.avatar_url = text_of(url, 2000);
        }
        if had.as_ref() == Some(a) {
            return Ok(());
        }
        self.put_vellum_settings(&s, None)
    }

    /// An author's picture kept: `<sha256 of the name>.<ext>`, the kind
    /// read from its bytes.
    fn keep_avatar(&self, name: &str, bytes: &[u8]) -> Result<String> {
        if bytes.len() > LARGEST_AVATAR {
            return Err(invalid("that picture is over 4 MB"));
        }
        let mime = hyrust_media::sniff::detect_mime(bytes);
        if !mime.is_image() {
            return Err(invalid("that is not a picture"));
        }
        let dir = self.avatars_dir();
        std::fs::create_dir_all(&dir)?;
        let hash = {
            use sha2::Digest;
            let d = sha2::Sha256::digest(name.as_bytes());
            d.iter().take(16).map(|b| format!("{b:02x}")).collect::<String>()
        };
        let file = format!("{hash}.{}", mime.extension());
        let tmp = dir.join(format!(".{file}.tmp"));
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, dir.join(&file))?;
        Ok(file)
    }

    /// An author's kept picture: its bytes and type; None when there is
    /// none (`avatar_url` then says where it is on the web).
    pub fn author_avatar(&self, name: &str) -> Result<Option<(Vec<u8>, String)>> {
        let s = self.vellum_settings()?;
        let Some(a) = s.authors.get(name).filter(|a| !a.avatar.is_empty()) else {
            return Ok(None);
        };
        let ok = a.avatar.len() <= 100 && !a.avatar.starts_with('.') && a.avatar.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
        if !ok {
            return Ok(None);
        }
        match std::fs::read(self.avatars_dir().join(&a.avatar)) {
            Ok(bytes) => {
                let mime = hyrust_media::sniff::detect_mime(&bytes).mime_type().to_string();
                Ok(Some((bytes, mime)))
            }
            Err(_) => Ok(None),
        }
    }
}

/// A chapter body that is empty in effect, or only a blocked download's
/// placeholder.
fn thin(html: &str) -> bool {
    let plain = hyrust_vellum::clean::text_of(html);
    let low = plain.trim().to_lowercase();
    low.chars().count() < 200 || low.contains("furaffinity blocked") || low.contains("import pdf")
}

/// A FurAffinity description's paragraphs: it parts them with `<br><br>`.
fn fa_description_html(html: &str) -> String {
    let mut out = String::from("<p>");
    let mut rest = html;
    let breaks = |s: &str| -> Option<(usize, usize)> {
        let lower = s.to_ascii_lowercase();
        let start = lower.find("<br")?;
        let mut end = start;
        let mut n = 0;
        loop {
            let tail = &lower[end..];
            let skip = tail.len() - tail.trim_start().len();
            if !tail[skip..].starts_with("<br") {
                break;
            }
            let close = tail[skip..].find('>')? + skip + 1;
            end += close;
            n += 1;
        }
        Some((start, if n >= 2 { end } else { usize::MAX }))
    };
    while let Some((start, end)) = breaks(rest) {
        if end == usize::MAX {
            let close = rest[start..].find('>').map_or(rest.len(), |c| start + c + 1);
            out.push_str(&rest[..close]);
            rest = &rest[close..];
            continue;
        }
        out.push_str(&rest[..start]);
        out.push_str("</p><p>");
        rest = &rest[end..];
    }
    out.push_str(rest);
    out.push_str("</p>");
    out
}

fn tracing_warn(message: &str) {
    eprintln!("vellum: {message}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{StorySaveChapter, StoryProgress};

    fn lib() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path().join("lib")).unwrap();
        (dir, lib)
    }

    fn page(url: &str, key: &str, idx: Option<u32>, text: &str, tags: &[&str]) -> StorySave {
        StorySave {
            site: "ao3".into(),
            source_url: url.into(),
            title: Some("An Invented Story".into()),
            author: Some("someone".into()),
            description: Some("A summary.".into()),
            score: Some(7),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            chapters: vec![StorySaveChapter { ckey: Some(key.into()), idx, title: Some(format!("Chapter {key}")), content: Some(text.into()), ..Default::default() }],
            ..Default::default()
        }
    }

    #[test]
    fn saving_merges_chapters_by_key_in_the_sites_order_and_never_drops_one() {
        let (_d, lib) = lib();
        let url = "https://archiveofourown.org/works/1";
        let first = lib.save_story(&page(url, "c3", Some(2), "<p>three words here</p>", &[]), None).unwrap();
        assert!(!first.updated);
        lib.save_story(&page(url, "c1", Some(0), "<p>one</p>", &[]), None).unwrap();
        let again = lib.save_story(&page(url, "c2", Some(1), "<p>two two</p>", &[]), None).unwrap();
        assert!(again.updated);
        assert_eq!(again.id, first.id);
        assert_eq!(again.chapters, 3);
        // the same chapter saved again replaces it, in its place
        lib.save_story(&page(url, "c1", Some(0), "<p>one, better</p>", &[]), None).unwrap();
        let s = lib.story(first.id, &[]).unwrap();
        let keys: Vec<&str> = s.chapters.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, ["c1", "c2", "c3"]);
        assert_eq!(s.words, 2 + 2 + 3);
        let text = lib.chapter_text(s.id, s.chapters[0].id, &[]).unwrap();
        assert_eq!(text.html, "<p>one, better</p>");
        let exists = lib.story_exists(url, "c2", &[]).unwrap();
        assert!(exists.exists && exists.has_chapter && exists.chapters == 3);
        assert!(!lib.story_exists(url, "c9", &[]).unwrap().has_chapter);
        assert!(!lib.story_exists("https://archiveofourown.org/works/2", "", &[]).unwrap().exists);
    }

    #[test]
    fn saving_again_replaces_the_sites_tags_and_keeps_yours() {
        let (_d, lib) = lib();
        let url = "https://archiveofourown.org/works/5";
        let saved = lib.save_story(&page(url, "a", None, "<p>x</p>", &["\"Slow Burn\"", "fluff"]), None).unwrap();
        let s = lib.story(saved.id, &[]).unwrap();
        assert_eq!(s.tags, ["fluff", "slow burn"]);
        lib.edit_story(saved.id, &StoryBody { add_tags: vec!["category:favourites".into(), "mine".into()], ..Default::default() }, &[], None).unwrap();
        lib.save_story(&page(url, "a", None, "<p>x</p>", &["angst"]), None).unwrap();
        let s = lib.story(saved.id, &[]).unwrap();
        assert_eq!(s.tags, ["angst", "category:favourites", "mine"]);
        assert_eq!(s.site_tags, ["angst"]);
    }

    #[test]
    fn a_save_is_made_safe_and_its_site_checked() {
        let (_d, lib) = lib();
        let saved = lib.save_story(&page("https://archiveofourown.org/works/9", "a", None, "<p onclick=\"x()\">hi<script>bad()</script></p>", &[]), None).unwrap();
        let s = lib.story(saved.id, &[]).unwrap();
        assert_eq!(lib.chapter_text(s.id, s.chapters[0].id, &[]).unwrap().html, "<p>hi</p>");
        let mut other = page("https://example.com/x", "a", None, "x", &[]);
        other.site = "example".into();
        assert!(lib.save_story(&other, None).is_err());
    }

    #[test]
    fn search_hides_and_sorts_as_nexus_does() {
        let (_d, lib) = lib();
        let a = lib.save_story(&page("https://archiveofourown.org/works/1", "a", None, "<p>a b c</p>", &["rating:explicit", "dragons"]), None).unwrap().id;
        let b = lib.save_story(&page("https://archiveofourown.org/works/2", "a", None, "<p>a</p>", &["dragons"]), None).unwrap().id;
        let found = lib.search_stories(&StorySearch { terms: vec!["dragons".into()], sort: StorySort::Words, descending: true, ..Default::default() }, &[]).unwrap();
        assert_eq!(found.stories.iter().map(|c| c.id).collect::<Vec<_>>(), [a, b]);
        let hidden = ["rating:explicit".to_string()];
        let found = lib.search_stories(&StorySearch::default(), &hidden).unwrap();
        assert_eq!(found.stories.iter().map(|c| c.id).collect::<Vec<_>>(), [b]);
        assert!(matches!(lib.story(a, &hidden), Err(LibraryError::NoSuchStory(_))));
        assert!(lib.search_stories(&StorySearch { terms: vec!["system:inbox".into()], ..Default::default() }, &[]).is_err());
        assert_eq!(lib.similar_stories(b, &[], 10).unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), [a]);
    }

    #[test]
    fn series_keep_an_order_and_renaming_a_tag_merges() {
        let (_d, lib) = lib();
        let ids: Vec<u64> = (1..=3).map(|i| lib.save_story(&page(&format!("https://archiveofourown.org/works/{i}"), "a", None, "<p>x</p>", &["old name"]), None).unwrap().id).collect();
        for id in &ids {
            lib.edit_story(*id, &StoryBody { add_tags: vec!["series:saga".into()], ..Default::default() }, &[], None).unwrap();
        }
        lib.move_in_series("saga", &[ids[2], ids[0]], &[], None).unwrap();
        let found = lib.search_stories(&StorySearch { terms: vec!["series:saga".into()], sort: StorySort::Series, ..Default::default() }, &[]).unwrap();
        assert_eq!(found.stories.iter().map(|c| c.id).collect::<Vec<_>>(), [ids[2], ids[0], ids[1]]);
        assert_eq!(found.stories[0].series, Some(("saga".into(), 0)));
        assert_eq!(lib.rename_story_tag("old name", "new name", &[], None).unwrap(), 3);
        assert!(lib.story(ids[0], &[]).unwrap().tags.contains(&"new name".to_string()));
        assert_eq!(lib.rename_story_tag("series:saga", "series:epic", &[], None).unwrap(), 3);
        assert_eq!(lib.story(ids[2], &[]).unwrap().positions.get("epic"), Some(&0));
        assert_eq!(lib.remove_story_tag("new name", &[], None).unwrap(), 3);
    }

    #[test]
    fn merging_moves_the_chapters_and_removes_the_other() {
        let (_d, lib) = lib();
        let a = lib.save_story(&page("https://archiveofourown.org/works/1", "a", None, "<p>first</p>", &["x"]), None).unwrap().id;
        let b = lib.save_story(&page("https://archiveofourown.org/works/2", "b", None, "<p>second one</p>", &["y"]), None).unwrap().id;
        let merged = lib.merge_stories(a, b, &[], None).unwrap();
        assert_eq!(merged.chapters.len(), 2);
        assert_eq!(merged.words, 3);
        assert_eq!(merged.tags, ["x", "y"]);
        assert_eq!(lib.chapter_text(a, merged.chapters[1].id, &[]).unwrap().html, "<p>second one</p>");
        assert!(lib.story(b, &[]).is_err());
        assert!(lib.store.read().unwrap().story_chapters(b).unwrap().is_empty());
        // and a chapter can go again
        let left = lib.delete_story_chapter(a, merged.chapters[0].id, &[], None).unwrap();
        assert_eq!((left.chapters.len(), left.words), (1, 2));
    }

    #[test]
    fn the_reader_look_lays_story_over_author_over_everywhere() {
        let (_d, lib) = lib();
        let id = lib.save_story(&page("https://archiveofourown.org/works/1", "a", None, "<p>x</p>", &[]), None).unwrap().id;
        lib.set_reader_look(&ReaderLook { font_size: Some(20.0), theme: Some("ink".into()), ..Default::default() }, None).unwrap();
        lib.set_author_look("someone", &ReaderLook { font_size: Some(22.0), font: Some("nonsense".into()), ..Default::default() }, None).unwrap();
        lib.edit_story(id, &StoryBody { look: Some(ReaderLook { width: Some(500), ..Default::default() }), progress: Some(Some(StoryProgress { chapter: 1, para: 4 })), ..Default::default() }, &[], None).unwrap();
        let r = lib.story_to_read(id, &[]).unwrap();
        assert_eq!(r.look.font_size, Some(22.0));
        assert_eq!(r.look.theme.as_deref(), Some("ink"));
        // a font not offered is not kept; a width out of range is brought in
        assert_eq!(r.look.font.as_deref(), Some("serif"));
        assert_eq!(r.look.width, Some(110));
        assert_eq!(r.story.progress, Some(StoryProgress { chapter: 1, para: 4 }));
        assert_eq!(lib.clear_reader_looks(None).unwrap(), 2);
        assert_eq!(lib.story_to_read(id, &[]).unwrap().look.font_size, Some(20.0));
    }

    #[test]
    fn a_long_furaffinity_description_is_the_story_when_the_page_has_none() {
        let (_d, lib) = lib();
        let words = (0..250).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
        let html = format!("{words}<br><br>second paragraph");
        let save = StorySave {
            site: "furaffinity".into(),
            source_url: "https://www.furaffinity.net/view/1/".into(),
            title: Some("T".into()),
            description: Some(words.clone()),
            description_html: Some(html),
            chapters: vec![StorySaveChapter { content: Some("<p>short</p>".into()), ..Default::default() }],
            ..Default::default()
        };
        let id = lib.save_story(&save, None).unwrap().id;
        let s = lib.story(id, &[]).unwrap();
        assert!(s.description.ends_with('\u{2026}'));
        let body = lib.chapter_text(id, s.chapters[0].id, &[]).unwrap().html;
        assert!(body.starts_with("<p>w0 w1") && body.ends_with("</p><p>second paragraph</p>"), "{body}");
    }

    #[test]
    fn an_author_keeps_their_first_picture() {
        let (_d, lib) = lib();
        let png = {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::new(2, 2).write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let mut save = page("https://archiveofourown.org/works/1", "a", None, "<p>x</p>", &[]);
        save.author_avatar_url = Some("https://example.com/a.png".into());
        lib.save_story(&save, None).unwrap();
        assert!(lib.author_avatar("someone").unwrap().is_none());
        assert_eq!(lib.vellum_settings().unwrap().authors["someone"].avatar_url, "https://example.com/a.png");
        save.author_avatar_b64 = Some(format!("data:image/png;base64,{}", encode(&png)));
        lib.save_story(&save, None).unwrap();
        let (bytes, mime) = lib.author_avatar("someone").unwrap().unwrap();
        assert_eq!((bytes, mime.as_str()), (png, "image/png"));
        let authors = lib.story_authors(&[]).unwrap();
        assert_eq!((authors[0].stories, authors[0].avatar), (1, true));
    }

    fn encode(b: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in b.chunks(3) {
            let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
            for i in 0..4 {
                if i <= c.len() {
                    out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    fn base64_reads_back() {
        assert_eq!(decode_base64(&encode(b"any bytes \xff\x00")).unwrap(), b"any bytes \xff\x00");
    }
}
