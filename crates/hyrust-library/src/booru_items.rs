//! Games (Nexus) and stories (Vellum) as booru posts, beside the files.
//!
//! A booru post is a `u32`. Files keep their own ids; games and stories take
//! ids from the top of the range ([`GAME_POSTS`] and [`STORY_POSTS`] plus
//! their own id), so everything the booru keeps by post (favourites, votes,
//! collections, views, reports, stream mode's id lists) holds them as it
//! holds files. Their tags answer the same terms as their own pages: the
//! content rules' hidden tags hide them, a blacklist line catches them, a
//! followed search finds them.


use hyrust_index::{Predicate, parse_term, tag_glob};
use roaring::RoaringBitmap;

use crate::tag_lines::{evaluate, parse, tags_of};
use crate::{Library, Result};

/// A game's post is this plus the game's id.
pub const GAME_POSTS: u32 = 0x8000_0000;
/// A story's post is this plus the story's id.
pub const STORY_POSTS: u32 = 0xC000_0000;
/// The largest game or story id a post can carry.
const LARGEST_ID: u64 = 0x3FFF_FFFF;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Game,
    Story,
}

impl ItemKind {
    pub fn word(self) -> &'static str {
        match self {
            ItemKind::Game => "game",
            ItemKind::Story => "story",
        }
    }
}

/// The post a game or story is, when its id fits.
pub fn post_of(kind: ItemKind, id: u64) -> Option<u32> {
    (id <= LARGEST_ID).then_some(match kind {
        ItemKind::Game => GAME_POSTS | id as u32,
        ItemKind::Story => STORY_POSTS | id as u32,
    })
}

/// The game or story a post is; None for a file's post.
pub fn item_of(post: u32) -> Option<(ItemKind, u64)> {
    if post & GAME_POSTS == 0 {
        None
    } else if post & STORY_POSTS == STORY_POSTS {
        Some((ItemKind::Story, (post & !STORY_POSTS) as u64))
    } else {
        Some((ItemKind::Game, (post & !GAME_POSTS) as u64))
    }
}

/// Whether a post is a file's.
pub fn is_file_post(post: u32) -> bool {
    post & GAME_POSTS == 0
}

/// A game or story as the booru lists it.
#[derive(Clone, Debug)]
pub struct BooruItem {
    pub post: u32,
    pub kind: ItemKind,
    pub id: u64,
    /// Its tags, `_` as a space, as its own page searches them.
    pub tags: Vec<String>,
    pub added_ms: u64,
    pub title: String,
    /// Who made it: the developers, or the author.
    pub by: String,
    /// The site it came from (a story's; a game's first source's).
    pub site: String,
    /// A game's cover: the name of a picture Nexus keeps (empty: none yet).
    pub cover: String,
    pub words: u64,
    pub chapters: u32,
    pub summary: String,
}

fn same(text: &str) -> String {
    text.replace('_', " ")
}

/// Whether a term holds for these tags. `system:everything` holds for
/// every post; the files' other `system:` terms hold for none (and their
/// negations for all).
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
        Predicate::System(s) => matches!(s, hyrust_index::SystemPredicate::Everything),
    }
}

/// Whether a word of a search names a game or story: plain words are
/// looked for in its name and in who made it, `title:` (or `name:`) words
/// in its name alone, and `author:` (`creator:`, `developer:`, `by:`)
/// words in who made it. Letters alike, and part of a word is enough. A
/// term with `*` in it (`glob`) is matched as a tag's would be: from the
/// start of the name or of any word in it, unless it starts with `*`.
fn named(term: &str, glob: bool, i: &BooruItem) -> bool {
    let (title, by) = (i.title.to_lowercase(), i.by.to_lowercase());
    let term = term.to_lowercase();
    let has = |text: &str, words: &str| !words.is_empty() && if glob { tag_glob(words, text) } else { text.contains(words) };
    match term.split_once(':') {
        Some(("title" | "name", words)) => has(&title, words),
        Some(("author" | "creator" | "developer" | "by" | "writer", words)) => has(&by, words),
        Some(_) => false,
        None => has(&title, &term) || has(&by, &term),
    }
}

/// Whether a term of a search finds a game or story: by its tags, as
/// [`answers`], or by its name or who made it. A term that takes posts
/// away (`-word`) goes by the tags alone, as it does for files.
fn finds(p: &Predicate, i: &BooruItem) -> bool {
    match p {
        Predicate::Tag(t) => answers(p, &i.tags) || named(&same(&t.to_string()), false, i),
        Predicate::Wildcard(w) => answers(p, &i.tags) || named(&same(w), true, i),
        Predicate::And(all) => all.iter().all(|p| finds(p, i)),
        Predicate::Or(any) => any.iter().any(|p| finds(p, i)),
        _ => answers(p, &i.tags),
    }
}

/// The terms of a search, read once; a term that does not read finds nothing.
fn read_terms(terms: &[String]) -> Option<Vec<Predicate>> {
    terms.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).map(|t| parse_term(t).ok()).collect()
}

impl Library {
    /// Every game and story, as booru posts, oldest first.
    pub fn booru_items(&self) -> Result<Vec<BooruItem>> {
        let mut out = Vec::new();
        for g in self.games_all()?.iter() {
            let Some(post) = post_of(ItemKind::Game, g.id) else { continue };
            out.push(BooruItem {
                post,
                kind: ItemKind::Game,
                id: g.id,
                tags: g.tags.iter().map(|t| same(t)).collect(),
                added_ms: g.added_ms,
                title: g.title.clone(),
                by: g.developers.join(", "),
                site: g.sources.first().map(|s| s.site.clone()).unwrap_or_default(),
                cover: if g.cover.contains("://") { String::new() } else { g.cover.clone() },
                words: 0,
                chapters: 0,
                summary: g.description.chars().take(400).collect(),
            });
        }
        for s in self.stories_all()?.iter() {
            let Some(post) = post_of(ItemKind::Story, s.id) else { continue };
            out.push(BooruItem {
                post,
                kind: ItemKind::Story,
                id: s.id,
                tags: s.tags.iter().map(|t| same(t)).collect(),
                added_ms: s.added_ms,
                title: s.title.clone(),
                by: s.author.clone(),
                site: s.site.clone(),
                cover: String::new(),
                words: s.words,
                chapters: s.chapters.len() as u32,
                summary: s.description.chars().take(400).collect(),
            });
        }
        out.sort_by_key(|i| (i.added_ms, i.post));
        Ok(out)
    }

    /// Every game's and story's post.
    pub fn booru_item_posts(&self) -> Result<RoaringBitmap> {
        Ok(self.booru_items()?.iter().map(|i| i.post).collect())
    }

    /// The games and stories a search finds (the booru's terms, `_` or a
    /// space). No terms: all of them.
    pub fn booru_items_matching(&self, terms: &[String]) -> Result<RoaringBitmap> {
        let Some(terms) = read_terms(terms) else {
            return Ok(RoaringBitmap::new());
        };
        Ok(self.booru_items()?.iter().filter(|i| terms.iter().all(|p| answers(p, &i.tags))).map(|i| i.post).collect())
    }

    /// The games and stories a search typed into the booru finds: as
    /// [`Library::booru_items_matching`], and a word that is no tag of
    /// theirs finds them by their name or by who made them. Lists of
    /// lines (a blacklist, follows, stream mode) go by tags alone.
    pub fn booru_items_found(&self, terms: &[String]) -> Result<RoaringBitmap> {
        let Some(terms) = read_terms(terms) else {
            return Ok(RoaringBitmap::new());
        };
        Ok(self.booru_items()?.iter().filter(|i| terms.iter().all(|p| finds(p, i))).map(|i| i.post).collect())
    }

    /// The games and stories one of these tags (or tag terms) hides.
    pub fn booru_items_hidden_by(&self, hidden: &[String]) -> Result<RoaringBitmap> {
        if hidden.is_empty() {
            return Ok(RoaringBitmap::new());
        }
        let hiding: Vec<Predicate> = hidden.iter().filter_map(|t| parse_term(t).ok()).collect();
        Ok(self.booru_items()?.iter().filter(|i| hiding.iter().any(|p| answers(p, &i.tags))).map(|i| i.post).collect())
    }

    /// `match_lines` for the booru: the files and the games and stories
    /// the lines catch (a blacklist, followed searches).
    pub fn match_lines_posts(&self, lines: &[String]) -> Result<RoaringBitmap> {
        let mut out = self.match_lines(lines)?;
        let items = self.booru_items()?;
        if items.is_empty() {
            return Ok(out);
        }
        let all: RoaringBitmap = items.iter().map(|i| i.post).collect();
        for line in lines {
            let parsed = parse(line);
            if parsed.is_empty() {
                continue;
            }
            let found: Vec<(String, RoaringBitmap)> = tags_of(&parsed)
                .into_iter()
                .map(|t| {
                    let set = match parse_term(&t) {
                        Ok(p) => items.iter().filter(|i| answers(&p, &i.tags)).map(|i| i.post).collect(),
                        Err(_) => RoaringBitmap::new(),
                    };
                    (t, set)
                })
                .collect();
            let posts = |t: &str| found.iter().find(|(x, _)| x == t).map(|(_, s)| s.clone()).unwrap_or_default();
            out |= evaluate(&parsed, &posts, &all);
        }
        Ok(out)
    }

    /// A story's chapter by its place (from 0), for the booru to read: its
    /// title and its text, cut down to a reader's tags once more, as the web
    /// page puts it in itself.
    pub fn booru_chapter(&self, story: u64, at: usize) -> Result<Option<(String, String)>> {
        let Some(chapter) = self.story(story, &[])?.chapters.get(at).map(|c| c.id) else { return Ok(None) };
        let text = self.chapter_text(story, chapter, &[])?;
        Ok(Some((text.title, hyrust_vellum::clean::kept_html(&text.html))))
    }

    /// How many visible games and stories carry each of these tags.
    pub fn booru_item_tag_counts(&self, hidden: Option<&RoaringBitmap>) -> Result<std::collections::HashMap<String, u64>> {
        let mut counts = std::collections::HashMap::new();
        for i in self.booru_items()? {
            if hidden.is_some_and(|h| h.contains(i.post)) {
                continue;
            }
            for t in i.tags {
                *counts.entry(t).or_insert(0u64) += 1;
            }
        }
        Ok(counts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posts_and_items_go_both_ways() {
        assert_eq!(item_of(post_of(ItemKind::Game, 7).unwrap()), Some((ItemKind::Game, 7)));
        assert_eq!(item_of(post_of(ItemKind::Story, 7).unwrap()), Some((ItemKind::Story, 7)));
        assert_eq!(item_of(123), None);
        assert!(is_file_post(0x7FFF_FFFF));
        assert!(!is_file_post(GAME_POSTS));
        assert_eq!(post_of(ItemKind::Story, LARGEST_ID + 1), None);
        assert_ne!(post_of(ItemKind::Game, 3), post_of(ItemKind::Story, 3));
    }

    #[test]
    fn terms_answer_like_their_own_pages() {
        let tags = vec!["adventure".to_string(), "genre:slice of life".to_string()];
        let t = |s: &str| parse_term(s).unwrap();
        assert!(answers(&t("adventure"), &tags));
        assert!(answers(&t("genre:slice_of_life"), &tags));
        assert!(!answers(&t("-adventure"), &tags));
        assert!(answers(&t("adv*"), &tags));
        assert!(answers(&t("genre:*"), &tags));
        assert!(answers(&t("system:everything"), &tags));
        assert!(!answers(&t("system:width>100"), &tags));
    }

    #[test]
    fn a_search_finds_a_game_or_story_by_its_name_and_by_who_made_it() {
        let i = BooruItem { post: 1, kind: ItemKind::Game, id: 1, tags: vec!["adventure".into()], added_ms: 0, title: "Lighthouse Keeper".into(), by: "Saltwind Games, Marrow Quill".into(), site: String::new(), cover: String::new(), words: 0, chapters: 0, summary: String::new() };
        let f = |s: &str| s.split(' ').all(|t| finds(&parse_term(t).unwrap(), &i));
        assert!(f("adventure") && f("lighthouse") && f("keeper light") && f("saltwind") && f("quill adventure"));
        assert!(f("lighthouse_keeper") && f("title:lighthouse_keeper") && f("name:keeper") && f("author:marrow_quill") && f("creator:saltwind") && f("developer:saltwind_games"));
        assert!(!f("orchard") && !f("title:saltwind") && !f("author:lighthouse") && !f("genre:lighthouse") && !f("lighthouse orchard"));
        // a wildcard, as for tags: from the start of the name or of a word in it
        assert!(f("light*") && f("keep*") && f("*house*") && f("light*keeper") && f("salt*") && f("quill*") && f("title:light*") && f("author:mar*") && f("adv* keep*"));
        assert!(!f("house*") && !f("orch*") && !f("title:salt*") && !f("author:light*") && !f("genre:light*") && !f("-adv*") && f("-light*"));
        // taking away goes by tags, as it does for files
        assert!(f("-lighthouse") && !f("-adventure"));
    }
}
