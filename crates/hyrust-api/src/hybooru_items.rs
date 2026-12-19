//! Games and stories in the booru's listings (see
//! `hyrust_library::booru_items`): which a listing asks for, their posts as
//! JSON, and a page of files and items together in the listing's order.

use std::collections::HashMap;

use hyrust_api_types::{SearchRequest, SortField};
use hyrust_library::Library;
use hyrust_library::booru_items::{BooruItem, ItemKind, is_file_post, item_of};
use roaring::RoaringBitmap;
use serde_json::{Value, json};

use super::hybooru::PAGE_SIZE;

/// What a listing holds, from its `kind`: nothing said is the files alone,
/// as before games and stories came in (the web page, older apps).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kinds {
    pub files: bool,
    pub games: bool,
    pub stories: bool,
}

impl Kinds {
    pub fn of(kind: &str) -> Self {
        match kind.trim() {
            "all" => Self { files: true, games: true, stories: true },
            "games" | "game" => Self { files: false, games: true, stories: false },
            "stories" | "story" => Self { files: false, games: false, stories: true },
            _ => Self { files: true, games: false, stories: false },
        }
    }

    pub fn items(self) -> bool {
        self.games || self.stories
    }

    pub fn holds(self, post: u32) -> bool {
        match item_of(post) {
            None => self.files,
            Some((ItemKind::Game, _)) => self.games,
            Some((ItemKind::Story, _)) => self.stories,
        }
    }
}

/// The games and stories a listing shows: of its kinds, found by its
/// terms, none it hides.
pub fn listed(lib: &Library, kinds: Kinds, terms: &[String], hide: &RoaringBitmap) -> hyrust_library::Result<Vec<BooruItem>> {
    if !kinds.items() {
        return Ok(Vec::new());
    }
    let found = lib.booru_items_found(terms)?;
    Ok(lib.booru_items()?.into_iter().filter(|i| kinds.holds(i.post) && found.contains(i.post) && !hide.contains(i.post)).collect())
}

fn posted(ms: u64) -> Option<String> {
    jiff::Timestamp::from_millisecond(ms as i64).ok().map(|t| t.to_string())
}

/// An item's post as a listing gives it: the fields a file's has (empty),
/// and `item`, what it is.
pub fn item_json(i: &BooruItem, (up, down): (u32, u32)) -> Value {
    json!({
        "id": i.post,
        "hash": "",
        "sha256": "",
        "extension": "",
        "mime": "",
        "posted": posted(i.added_ms),
        "size": 0,
        "width": null,
        "height": null,
        "duration": null,
        "frames": null,
        "has_audio": null,
        "up": up,
        "down": down,
        "item": {
            "kind": i.kind.word(),
            "id": i.id,
            "title": i.title,
            "by": i.by,
            "site": i.site,
            "cover": i.cover,
            "words": i.words,
            "chapters": i.chapters,
            "summary": i.summary,
        },
    })
}

/// Posts in this order, files and items alike.
pub fn posts_json(lib: &Library, ids: &[u32], file_json: impl Fn(&Library, &[u32]) -> hyrust_library::Result<Vec<Value>>) -> hyrust_library::Result<Vec<Value>> {
    let files: Vec<u32> = ids.iter().copied().filter(|i| is_file_post(*i)).collect();
    if files.len() == ids.len() {
        return file_json(lib, ids);
    }
    let mut out: HashMap<u32, Value> = HashMap::new();
    for p in file_json(lib, &files)? {
        if let Some(id) = p["id"].as_u64() {
            out.insert(id as u32, p);
        }
    }
    let items: HashMap<u32, BooruItem> = lib.booru_items()?.into_iter().map(|i| (i.post, i)).collect();
    let wanted: Vec<u32> = ids.iter().copied().filter(|i| items.contains_key(i)).collect();
    for (post, score) in wanted.iter().zip(lib.scores(&wanted)?) {
        out.insert(*post, item_json(&items[post], score));
    }
    Ok(ids.iter().filter_map(|i| out.remove(i)).collect())
}

/// splitmix64: a steady shuffle from a seed.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The number of files a search finds.
fn files_total(lib: &Library, req: &SearchRequest, hide: Option<&RoaringBitmap>) -> hyrust_library::Result<usize> {
    let mut r = req.clone();
    r.offset = 0;
    r.limit = 1;
    Ok(lib.search_filtered(&r, hide)?.total as usize)
}

/// One page of a listing that holds files and items (or items alone):
/// the total and the posts of page `page`.
///
/// By the time they came in (the usual order) items go among the files by
/// their own time: the page's files are read with a margin as wide as the
/// items are many, so where the page starts among them is known exactly.
/// A random order puts each item at a place its seed gives; any other order
/// (size, width…, which an item has none of) puts them after the files.
pub fn mixed_page(lib: &Library, req: &SearchRequest, files_on: bool, hide: &RoaringBitmap, items: &[BooruItem], page: usize) -> hyrust_library::Result<(u64, Vec<u32>)> {
    let o = page.saturating_mul(PAGE_SIZE);
    let hide_opt = (!hide.is_empty()).then_some(hide);
    let desc = req.descending;
    let seed = req.seed.unwrap_or(0);
    // the items in the listing's order
    let mut its: Vec<(u64, u32)> = items.iter().map(|i| (i.added_ms, i.post)).collect();
    match req.sort {
        SortField::ImportTime if desc => its.sort_by(|a, b| b.cmp(a)),
        SortField::ImportTime => its.sort(),
        SortField::Random => its.sort_by_key(|(_, p)| mix(seed ^ *p as u64)),
        _ => its.sort_by(|a, b| b.cmp(a)),
    }
    let e = its.len();
    if !files_on {
        return Ok((e as u64, its.iter().skip(o).take(PAGE_SIZE).map(|i| i.1).collect()));
    }
    if req.sort == SortField::ImportTime {
        // an item goes before a file when newer (older, ascending); a tie: the file first
        let before = |item: u64, file: u64| if desc { item > file } else { item < file };
        let w = o.saturating_sub(e);
        let mut r = req.clone();
        r.offset = w;
        r.limit = PAGE_SIZE + e;
        let res = lib.search_filtered(&r, hide_opt)?;
        let f_total = res.total as usize;
        let times: HashMap<u32, u64> = lib.summaries(&res.ids)?.iter().map(|s| (s.id, s.import_time_ms)).collect();
        let files: Vec<(u64, u32)> = res.ids.iter().map(|id| (times.get(id).copied().unwrap_or(0), *id)).collect();
        let files_end = w + files.len() >= f_total;
        // where the window starts in the merged list, and the first item after it
        let (start, first) = if w == 0 {
            (0, 0)
        } else if let Some(f0) = files.first() {
            let c = its.iter().take_while(|it| before(it.0, f0.0)).count();
            (w + c, c)
        } else if f_total == 0 {
            (0, 0)
        } else {
            // every file comes before the page: the items after the last one
            let mut r = req.clone();
            r.offset = f_total - 1;
            r.limit = 1;
            let last = lib.search_filtered(&r, hide_opt)?.ids;
            let t = lib.summaries(&last)?.first().map_or(0, |s| s.import_time_ms);
            let c = its.iter().take_while(|it| before(it.0, t)).count();
            (f_total + c, c)
        };
        let mut seq = Vec::with_capacity(PAGE_SIZE * 2);
        let (mut a, mut b) = (0, first);
        while start + seq.len() < o + PAGE_SIZE {
            match (files.get(a), its.get(b)) {
                (Some(f), Some(it)) if before(it.0, f.0) => {
                    seq.push(it.1);
                    b += 1;
                }
                (Some(f), _) => {
                    seq.push(f.1);
                    a += 1;
                }
                (None, Some(it)) if files_end => {
                    seq.push(it.1);
                    b += 1;
                }
                _ => break,
            }
        }
        let ids = seq.into_iter().skip(o.saturating_sub(start)).take(PAGE_SIZE).collect();
        return Ok(((f_total + e) as u64, ids));
    }
    // each item at its own place
    let f_total = files_total(lib, req, hide_opt)?;
    let total = f_total + e;
    let mut places: Vec<(usize, u32)> = Vec::with_capacity(e);
    let mut last: Option<usize> = None;
    for (k, (_, post)) in its.iter().enumerate() {
        let at = if req.sort == SortField::Random { ((mix(seed ^ *post as u64 ^ 0xA5A5) as u128 * total as u128) >> 64) as usize } else { f_total + k };
        let at = at.max(last.map_or(0, |l| l + 1)).min(f_total + k);
        places.push((at, *post));
        last = Some(at);
    }
    let end = (o + PAGE_SIZE).min(total);
    let before_page = places.iter().filter(|p| p.0 < o).count();
    let in_page: Vec<(usize, u32)> = places.iter().copied().filter(|p| p.0 >= o && p.0 < end).collect();
    let wanted_files = end.saturating_sub(o).saturating_sub(in_page.len());
    let files = if wanted_files > 0 {
        let mut r = req.clone();
        r.offset = o - before_page;
        r.limit = wanted_files;
        lib.search_filtered(&r, hide_opt)?.ids
    } else {
        Vec::new()
    };
    let (mut fi, mut ii) = (files.into_iter(), in_page.into_iter().peekable());
    let mut ids = Vec::with_capacity(PAGE_SIZE);
    for at in o..end {
        if ii.peek().is_some_and(|p| p.0 == at) {
            ids.push(ii.next().map(|p| p.1).unwrap_or_default());
        } else if let Some(f) = fi.next() {
            ids.push(f);
        }
    }
    Ok((total as u64, ids))
}

/// One game's or story's post with all it has: its tags (each with how
/// many visible posts carry it), where it came from, and what its post
/// page shows.
pub fn item_detail(lib: &Library, post: u32, hidden: Option<&RoaringBitmap>) -> hyrust_library::Result<Option<Value>> {
    let Some((kind, id)) = item_of(post) else { return Ok(None) };
    let Some(item) = lib.booru_items()?.into_iter().find(|i| i.post == post) else { return Ok(None) };
    let counts = lib.booru_item_tag_counts(hidden)?;
    let mut tags = serde_json::Map::new();
    for t in &item.tags {
        let mut files = lib.search_bitmap(std::slice::from_ref(t), None, None).unwrap_or_default();
        if let Some(h) = hidden {
            files -= h;
        }
        tags.insert(t.replace(' ', "_"), json!(files.len() + counts.get(t).copied().unwrap_or(0)));
    }
    let score = lib.score(post)?;
    let mut p = item_json(&item, score);
    p["tags"] = Value::Object(tags);
    p["rating"] = Value::Null;
    match kind {
        ItemKind::Game => {
            let g = lib.game(id, &[])?;
            let pictures: Vec<&String> = g.screenshots.iter().filter(|s| !s.contains("://")).collect();
            p["sources"] = json!(g.sources.iter().map(|s| s.url.clone()).chain(g.links.iter().cloned()).collect::<Vec<_>>());
            p["item"]["description"] = json!(g.description);
            p["item"]["screenshots"] = json!(pictures);
            p["item"]["engine"] = json!(g.engine);
            p["item"]["version"] = json!(g.version);
            p["item"]["banner"] = json!(if g.banner.contains("://") { "" } else { g.banner.as_str() });
        }
        ItemKind::Story => {
            let s = lib.story(id, &[])?;
            p["sources"] = json!(if s.source_url.is_empty() { Vec::new() } else { vec![s.source_url.clone()] });
            p["item"]["description"] = json!(s.description);
            p["item"]["chapter_titles"] = json!(s.chapters.iter().map(|c| c.title.clone()).collect::<Vec<_>>());
            p["item"]["rating"] = json!(s.rating);
            p["item"]["score"] = json!(s.score);
            p["item"]["by_url"] = json!(s.author_url);
            p["item"]["published"] = json!(s.published);
        }
    }
    Ok(Some(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_read_from_the_query() {
        assert_eq!(Kinds::of(""), Kinds { files: true, games: false, stories: false });
        assert_eq!(Kinds::of("all"), Kinds { files: true, games: true, stories: true });
        assert!(Kinds::of("games").holds(hyrust_library::booru_items::GAME_POSTS | 4));
        assert!(!Kinds::of("games").holds(4));
        assert!(!Kinds::of("stories").holds(hyrust_library::booru_items::GAME_POSTS | 4));
    }
}
