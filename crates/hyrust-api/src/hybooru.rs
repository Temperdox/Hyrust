//! A Hybooru-compatible subset, so booru front ends written for Hybooru read
//! the library directly instead of a nightly copy of Hydrus's database.
//!
//! Mounted under `/api/v1/hybooru` behind the usual access keys (search and
//! fetch permission), so a front end points its Hybooru base url there and
//! sends a `Hyrust-Access-Key` header:
//!
//! * `GET /api/post?query=&page=` posts, 72 a page: `{posts, total, pageSize}`;
//!   page 0 also carries `tags`, the tags most common on that page as
//!   `[[tag, count in the library]]`, for an e621-style tag sidebar
//! * `GET /api/post/{id}` one post with `tags` (`{tag: count}`) and `sources`
//! * `GET /api/tags?query=*tok*` tag completion: `{tags: {tag: count}}`
//! * `GET /api/ids?query=` every post id a query finds, unpaged: `{ids}`
//!   (ascending), so a front end can test its own tag rules (stream mode)
//!   against posts without fetching each one's tags
//! * `GET /api/events` server-sent events: `files_added`, `files_changed`
//!   (`{"change":{"ids":[…],"field":"tags"}}`) and `files_purged` for the
//!   posts this caller may see, and `resync` when anything broader changed,
//!   so a front end can re-read what it shows the moment it changes
//!   Posts carry `up` and `down`, the votes accounts gave them. For a
//!   signed-in account the listing leaves out what its blacklist catches
//!   (`blacklist=false` shows it), and can be narrowed to its favourites
//!   (`favourites=true`), to the new posts of the searches it follows
//!   (`feed=true`) or to a collection (`collection=<id>`; without a query,
//!   in the collection's own order). `surprise=<number>` puts any of these
//!   in a "surprise me" order: most like what the account favourited or
//!   voted up and least looked at first (a shuffle for anyone else); a new
//!   number is a new order. The rest of what accounts keep is in
//!   `crate::social`.
//! * `GET /files/f<sha256>.<ext>` the file (byte ranges, so videos seek)
//! * `GET /files/t<sha256>.thumbnail` its thumbnail
//! * `GET /files/p<sha256>.preview` a smaller copy to show while it loads
//!
//! Hybooru writes tags with underscores for spaces, so a tag is one word in a
//! space-separated query; tags go out that way and queries come back in.
//! `order:` picks the sort (`posted`, `id`, `size`, `width`, `height`,
//! `duration`, `random`; `_asc` for ascending). Files hidden from the key
//! stay hidden here too.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Extension, Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::Query;
use hyrust_api_types::{InboxScope, SearchRequest, SortField};
use hyrust_core::{FileId, Permission, RatingValue};
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::{ApiError, ApiResult, Caller, SharedState, blocking};

pub const PAGE_SIZE: usize = 72;
/// How many tags the first page's sidebar lists.
pub const SIDEBAR_TAGS: usize = 25;

pub fn router() -> axum::Router<SharedState> {
    use axum::routing::get;
    axum::Router::new()
        .route("/api/post", get(posts))
        .route("/api/post/{id}", get(post))
        .route("/api/tags", get(tags))
        .route("/api/ids", get(ids))
        .route("/api/events", get(events))
        // when the server was running, for the app's title graph: whoever
        // may browse the booru may see it
        .route("/api/uptime", get(crate::uptime::report))
        // how far the server is with the posts' colours (the ambient
        // colour experiment), for its settings card
        .route("/api/colours", get(colours))
        .route("/files/{name}", get(file))
        // a game's cover or screenshot, when the game is a post the caller sees
        .route("/api/item-image/{name}", get(item_image))
        // a story's post: a chapter's text (from 0), its author's picture
        .route("/api/story/{post}/chapters/{at}", get(story_chapter))
        .route("/api/story/{post}/author-image", get(story_author_image))
        .merge(crate::social::router())
}

/// Hybooru's tag spelling: underscores for spaces.
fn out_tag(tag: &str) -> String {
    tag.replace(' ', "_")
}

/// A Hybooru query as Hyrust search terms and an order.
pub fn translate(query: &str) -> (Vec<String>, SortField, bool) {
    let (mut sort, mut descending) = (SortField::ImportTime, true);
    let mut terms = Vec::new();
    for tok in query.split_whitespace() {
        if let Some(order) = tok.strip_prefix("order:") {
            let (name, asc) = match order.strip_suffix("_asc") {
                Some(n) => (n, true),
                None => (order.strip_suffix("_desc").unwrap_or(order), false),
            };
            sort = match name {
                "id" => SortField::Id,
                "size" | "filesize" => SortField::Size,
                "width" => SortField::Width,
                "height" => SortField::Height,
                "duration" => SortField::Duration,
                "random" => SortField::Random,
                _ => SortField::ImportTime,
            };
            descending = !asc;
            continue;
        }
        let (neg, t) = match tok.strip_prefix('-') {
            Some(t) => ("-", t),
            None => ("", tok),
        };
        if t.is_empty() {
            continue;
        }
        let t = if t.starts_with("system:") { t.to_string() } else { t.replace('_', " ") };
        terms.push(format!("{neg}{t}"));
    }
    (terms, sort, descending)
}

/// The post fields Hybooru lists in search results.
fn post_json(s: &hyrust_api_types::FileSummary) -> Value {
    json!({
        "id": s.id,
        "hash": s.sha256,
        "sha256": s.sha256,
        "extension": format!(".{}", s.extension),
        "mime": s.mime,
        "posted": posted(s.import_time_ms),
        "size": s.size,
        "width": s.width,
        "height": s.height,
        "duration": s.duration_ms.map(|d| d as f64 / 1000.0),
        "frames": s.num_frames,
        "has_audio": s.has_audio,
    })
}

/// `GET /api/colours`: whether the ambient colour experiment is on, what
/// the colour worker is doing (`off`, `working`, `done`) and how many
/// files have their colour of how many.
async fn colours(State(state): State<SharedState>) -> ApiResult<Json<Value>> {
    use hyrust_library::access::Rules;
    use hyrust_library::colours::{DONE, WORKER, WORKING};
    let lib = Arc::clone(&state.library);
    let (on, (done, all)) = blocking(move || Ok::<_, hyrust_library::LibraryError>((lib.access_rules()?.feature_on("ambient"), lib.colour_progress()?))).await?;
    let worker = match WORKER.load(std::sync::atomic::Ordering::Relaxed) {
        _ if !on => "off",
        WORKING => "working",
        DONE => "done",
        _ => "starting",
    };
    Ok(Json(json!({ "on": on, "state": worker, "done": done, "all": all })))
}

fn posted(ms: u64) -> Option<String> {
    jiff::Timestamp::from_millisecond(ms as i64).ok().map(|t| t.to_string())
}

#[derive(Deserialize)]
pub struct PostsQuery {
    #[serde(default)]
    query: String,
    #[serde(default)]
    page: usize,
    /// "false" shows what the caller's blacklist catches.
    #[serde(default)]
    blacklist: String,
    #[serde(default)]
    favourites: String,
    #[serde(default)]
    feed: String,
    #[serde(default)]
    collection: Option<u64>,
    /// "Surprise me": the listing in the order `Library::surprise_order`
    /// gives for this number, whatever sort the query names.
    #[serde(default)]
    surprise: Option<u64>,
    /// What the listing holds: `all`, `art`, `games` or `stories`. Not
    /// said: the files alone (art), as before games and stories came in.
    #[serde(default)]
    kind: String,
}

/// One "surprise me" order, kept while its pages are read: the order
/// depends on what the account has looked at, which changes as it looks,
/// and pages worked out one by one would repeat and skip posts.
type SurpriseKey = (Option<u32>, u64, String, bool, bool, Option<u64>, bool);
static SURPRISES: std::sync::Mutex<Vec<(SurpriseKey, Arc<Vec<u32>>)>> = std::sync::Mutex::new(Vec::new());
const SURPRISES_KEPT: usize = 16;

fn surprise_cached(key: &SurpriseKey) -> Option<Arc<Vec<u32>>> {
    let mut kept = SURPRISES.lock().unwrap_or_else(|e| e.into_inner());
    let at = kept.iter().position(|(k, _)| k == key)?;
    let hit = kept.remove(at);
    let order = Arc::clone(&hit.1);
    kept.push(hit); // the most recently used last
    Some(order)
}

fn surprise_keep(key: SurpriseKey, order: Arc<Vec<u32>>) {
    let mut kept = SURPRISES.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|(k, _)| *k != key);
    if kept.len() >= SURPRISES_KEPT {
        kept.remove(0);
    }
    kept.push((key, order));
}

fn on(flag: &str) -> bool {
    matches!(flag.trim(), "1" | "true" | "yes" | "on")
}

fn off(flag: &str) -> bool {
    matches!(flag.trim(), "0" | "false" | "no" | "off")
}

/// Posts as a listing gives them: the summary, the votes, and the colour
/// signature for the ambient colour (`hyrust_core::colour`; absent while
/// the background pass has not reached it).
pub(crate) fn posts_json(lib: &hyrust_library::Library, ids: &[u32]) -> hyrust_library::Result<Vec<Value>> {
    crate::hybooru_items::posts_json(lib, ids, file_posts_json)
}

fn file_posts_json(lib: &hyrust_library::Library, ids: &[u32]) -> hyrust_library::Result<Vec<Value>> {
    let summaries = lib.summaries(ids)?;
    let shown: Vec<u32> = summaries.iter().map(|s| s.id).collect();
    let scores = lib.scores(&shown)?;
    let colours = lib.colours(&shown)?;
    Ok(summaries
        .iter()
        .zip(scores)
        .zip(colours)
        .map(|((s, (up, down)), colour)| {
            let mut p = post_json(s);
            p["up"] = json!(up);
            p["down"] = json!(down);
            if let Some(c) = colour {
                p["colour"] = json!(c);
            }
            p
        })
        .collect())
}

async fn posts(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<PostsQuery>,
) -> ApiResult<Json<Value>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden_booru(&state, &caller).await?;
    let (terms, sort, descending) = translate(&q.query);
    let req = SearchRequest {
        scope: InboxScope::All,
        terms,
        file_domain: None,
        tag_domain: None,
        sort,
        descending,
        offset: q.page.saturating_mul(PAGE_SIZE),
        limit: PAGE_SIZE,
        // a stable shuffle per query, so paging a random order neither
        // repeats nor skips posts
        seed: (sort == SortField::Random).then(|| {
            q.query.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
        }),
        ids_only: true,
    };
    let lib = Arc::clone(&state.library);
    let first = q.page == 0;
    let user = crate::social::keeper(&caller);
    let (favourites, feed) = (on(&q.favourites), on(&q.feed));
    if (favourites || feed) && user.is_none() {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "sign in with an account for this"));
    }
    let (show_blacklisted, collection, page, plain) = (off(&q.blacklist), q.collection, q.page, q.query.trim().is_empty());
    let kinds = crate::hybooru_items::Kinds::of(&q.kind);
    // a surprise order is kept per query and kind
    let (surprise, query_text) = (q.surprise, format!("{}\u{1}{}", q.query.trim(), q.kind.trim()));
    let (total, posts, tags) = blocking(move || {
        // What this listing leaves out: what the content rules hide, what
        // the account's blacklist catches, and everything outside the set
        // asked for (favourites, the feed, a collection).
        let mut hide = hidden.as_deref().cloned().unwrap_or_default();
        let mut only: Option<roaring::RoaringBitmap> = None;
        let mut ordered: Option<Vec<u32>> = None;
        if let Some(u) = user {
            let profile = lib.profile(u)?;
            if !show_blacklisted && !profile.blacklist.is_empty() {
                hide |= lib.match_lines_posts(&profile.blacklist)?;
            }
            if favourites {
                only = Some(lib.favourites(u)?);
            }
            if feed {
                let follows = lib.match_lines_posts(&profile.follows)?;
                only = Some(match only {
                    Some(o) => o & follows,
                    None => follows,
                });
            }
        }
        if let Some(id) = collection {
            let Some(c) = lib.collection(user, id)? else {
                return Err(hyrust_library::LibraryError::Invalid(format!("no collection {id}")));
            };
            let set: roaring::RoaringBitmap = c.files.iter().copied().collect();
            only = Some(match only {
                Some(o) => o & set,
                None => set,
            });
            if plain && !favourites && !feed {
                ordered = Some(c.files);
            }
        }
        if let Some(only) = &only {
            let mut outside = crate::social::visible(&lib, None)?;
            outside -= only;
            hide |= outside;
        }
        // The page's most common tags, each with how many visible files in
        // the library carry it.
        let side_tags = |page_ids: &[u32]| -> hyrust_library::Result<Vec<Value>> {
            let mut tags: Vec<(String, u64)> = Vec::new();
            if !first {
                return Ok(Vec::new());
            }
            let (files_on, items_on): (Vec<u32>, Vec<u32>) = page_ids.iter().copied().partition(|i| hyrust_library::booru_items::is_file_post(*i));
            if !files_on.is_empty() {
                let ids: Vec<FileId> = files_on.iter().map(|i| FileId::new(*i)).collect();
                for e in lib.tag_summary(None, &ids, SIDEBAR_TAGS, true)? {
                    let t = e.tag.to_string();
                    let mut files = lib.search_bitmap(std::slice::from_ref(&t), None, None).unwrap_or_default();
                    if let Some(h) = hidden.as_deref() {
                        files -= h;
                    }
                    tags.push((out_tag(&t), files.len()));
                }
            }
            // the games' and stories' tags on the page: the most common
            // there first, each counted over everything visible
            if !items_on.is_empty() {
                let totals = lib.booru_item_tag_counts(hidden.as_deref())?;
                let mut here: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
                for i in lib.booru_items()?.into_iter().filter(|i| items_on.contains(&i.post)) {
                    for t in i.tags {
                        *here.entry(out_tag(&t)).or_insert(0) += 1;
                    }
                }
                let mut here: Vec<(String, u64)> = here.into_iter().collect();
                here.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                for (t, _) in here {
                    let n = totals.get(&t).or_else(|| totals.get(&t.replace('_', " "))).copied().unwrap_or(0);
                    if let Some(known) = tags.iter_mut().find(|(x, _)| *x == t) {
                        known.1 += n;
                    } else if tags.len() < SIDEBAR_TAGS {
                        tags.push((t, n));
                    }
                }
            }
            Ok(tags.into_iter().map(|(t, n)| json!([t, n])).collect())
        };
        if let Some(seed) = surprise {
            // Everything the listing holds, in the surprise order.
            let mut all = if kinds.files { lib.search_bitmap(&req.terms, None, None)? } else { roaring::RoaringBitmap::new() };
            all.extend(crate::hybooru_items::listed(&lib, kinds, &req.terms, &hide)?.iter().map(|i| i.post));
            all -= &hide;
            let key: SurpriseKey = (user, seed, query_text, favourites, feed, collection, show_blacklisted);
            // one order per number: asking again with the same number (the
            // next page, or the page re-read as the library changes) gets
            // the same order; a new number is a new order
            let order = match surprise_cached(&key) {
                Some(o) => o,
                None => {
                    let o = Arc::new(lib.surprise_order(user, &all, seed)?);
                    surprise_keep(key, Arc::clone(&o));
                    o
                }
            };
            // what has gone since (deleted, hidden) is left out
            let ids: Vec<u32> =
                order.iter().copied().filter(|f| all.contains(*f)).skip(page.saturating_mul(PAGE_SIZE)).take(PAGE_SIZE).collect();
            return Ok((all.len(), posts_json(&lib, &ids)?, side_tags(&ids)?));
        }
        if let Some(files) = ordered {
            // A collection, in the order its files were added.
            let mine = crate::social::visible(&lib, Some(&hide))?;
            let files: Vec<u32> = files.into_iter().filter(|f| mine.contains(*f) && kinds.holds(*f)).collect();
            let ids: Vec<u32> = files.iter().copied().skip(page.saturating_mul(PAGE_SIZE)).take(PAGE_SIZE).collect();
            return Ok((files.len() as u64, posts_json(&lib, &ids)?, Vec::new()));
        }
        if kinds.items() {
            // games and stories among (or instead of) the files
            let items = crate::hybooru_items::listed(&lib, kinds, &req.terms, &hide)?;
            let (total, ids) = crate::hybooru_items::mixed_page(&lib, &req, kinds.files, &hide, &items, page)?;
            return Ok((total, posts_json(&lib, &ids)?, side_tags(&ids)?));
        }
        let res = lib.search_filtered(&req, (!hide.is_empty()).then_some(&hide))?;
        Ok((res.total as u64, posts_json(&lib, &res.ids)?, side_tags(&res.ids)?))
    })
    .await?;
    // `colours`: the ambient colour (an experiment) is on here, and this
    // server works out the posts' colours itself, so the apps need not (a
    // post without one is not done yet)
    let colours = {
        use hyrust_library::access::Rules;
        state.library.access_rules().is_ok_and(|r| r.feature_on("ambient"))
    };
    let mut out = json!({ "posts": posts, "total": total, "pageSize": PAGE_SIZE, "colours": colours });
    if first {
        out["tags"] = json!(tags);
    }
    Ok(Json(out))
}

async fn post(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
) -> ApiResult<Json<Value>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden_booru(&state, &caller).await?;
    if crate::visibility::is_hidden(&hidden, id) {
        return Err(ApiError::not_found(format!("no post {id}")));
    }
    let lib = Arc::clone(&state.library);
    if !hyrust_library::booru_items::is_file_post(id) {
        let out = blocking(move || crate::hybooru_items::item_detail(&lib, id, hidden.as_deref())).await?;
        return out.map(Json).ok_or_else(|| ApiError::not_found(format!("no post {id}")));
    }
    let out = blocking(move || {
        let Some(d) = lib.detail(FileId::new(id))? else {
            return Ok(None);
        };
        // Only what the listings show: a file outside my files (trashed) is
        // not a post any more.
        let mine = lib.my_files()?.id.raw();
        if !d.domains.iter().any(|x| x.service_id == mine) {
            return Ok(None);
        }
        // The tags as Hydrus shows them (siblings and parents applied), from
        // every tag service, each with how many files carry it.
        let mut names: Vec<String> = d.tags.iter().flat_map(|s| s.display.iter().cloned()).collect();
        names.sort();
        names.dedup();
        let mut tags = BTreeMap::new();
        for t in names {
            let mut files = lib.search_bitmap(std::slice::from_ref(&t), None, None).unwrap_or_default();
            if let Some(h) = hidden.as_deref() {
                files -= h;
            }
            tags.insert(out_tag(&t), files.len());
        }
        let rating = d.ratings.iter().find_map(|r| match r.value {
            RatingValue::Numerical(v) => Some(json!((v * 100.0).round() / 100.0)),
            RatingValue::Like(l) => Some(json!(if l { 1 } else { 0 })),
            RatingValue::IncDec(_) => None,
        });
        let mut p = post_json(&d.summary);
        p["tags"] = json!(tags);
        p["sources"] = json!(d.urls);
        p["rating"] = rating.unwrap_or(Value::Null);
        let (up, down) = lib.score(id)?;
        p["up"] = json!(up);
        p["down"] = json!(down);
        if let Some(c) = lib.colours(&[id])?.pop().flatten() {
            p["colour"] = json!(c);
        }
        Ok(Some(p))
    })
    .await?;
    out.map(Json).ok_or_else(|| ApiError::not_found(format!("no post {id}")))
}

/// What changes, for this caller's posts only (see `handlers::EventView`).
async fn events(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<impl IntoResponse> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    Ok(crate::handlers::event_stream(state, caller, crate::handlers::EventView::Booru))
}

/// Every visible post a query finds, ids only. A query the search cannot
/// read finds nothing rather than failing, so one bad tag in a front end's
/// list does not spoil the rest.
async fn ids(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<PostsQuery>,
) -> ApiResult<Json<Value>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden_booru(&state, &caller).await?;
    let (terms, _, _) = translate(&q.query);
    let lib = Arc::clone(&state.library);
    let ids = blocking(move || {
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let mut found = lib.search_bitmap(&terms, None, None).unwrap_or_default();
        // the games and stories it finds too, so stream mode's rules reach them
        found |= lib.booru_items_matching(&terms).unwrap_or_default();
        if let Some(h) = hidden.as_deref() {
            found -= h;
        }
        Ok(found.iter().collect::<Vec<u32>>())
    })
    .await?;
    Ok(Json(json!({ "ids": ids })))
}

#[derive(Deserialize)]
pub struct TagsQuery {
    #[serde(default)]
    query: String,
}

async fn tags(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<TagsQuery>,
) -> ApiResult<Json<Value>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    // Hybooru takes a pattern ("*fox*"); completion here is by prefix.
    let prefix = q.query.trim_matches('*').replace('_', " ");
    if prefix.is_empty() {
        return Ok(Json(json!({ "tags": {} })));
    }
    let lib = Arc::clone(&state.library);
    let (view, key) = (caller.view.clone(), caller.key_prefix.clone());
    let user = crate::social::keeper(&caller);
    let hits = blocking(move || {
        let mut hidden_tags = lib.hidden_tags_seen(&view, key.as_deref())?;
        // Tags blocked for this account are not offered to it either.
        if let Some(u) = user {
            for t in lib.user_blocked_tags(u)? {
                if !hidden_tags.contains(&t) {
                    hidden_tags.push(t);
                }
            }
        }
        let hidden = if hidden_tags.is_empty() { None } else { Some(lib.hidden_files_cached(&hidden_tags)?) };
        let hits = lib.autocomplete_visible(None, &prefix, 50, true, &hidden_tags, hidden.as_deref())?;
        // the games' and stories' tags too, counted with the files'
        let items_hidden = lib.booru_items_hidden_by(&hidden_tags)?;
        let mut tags: BTreeMap<String, u64> = hits.into_iter().map(|h| (h.tag.to_string(), h.count)).collect();
        for (t, n) in lib.booru_item_tag_counts(Some(&items_hidden))? {
            if t.starts_with(prefix.as_str()) || t.split_once(':').is_some_and(|(_, s)| s.starts_with(prefix.as_str())) {
                *tags.entry(t).or_insert(0) += n;
            }
        }
        let mut tags: Vec<(String, u64)> = tags.into_iter().collect();
        tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        tags.truncate(50);
        Ok(tags)
    })
    .await?;
    let tags: BTreeMap<String, u64> = hits.into_iter().map(|(t, n)| (out_tag(&t), n)).collect();
    Ok(Json(json!({ "tags": tags })))
}

/// `GET /api/item-image/<name>`: a game's cover or screenshot (a name
/// Nexus keeps, starting with its game's id), when that game is a post the
/// caller may see.
async fn item_image(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(name): Path<String>) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let gone = || ApiError::not_found("no such picture");
    let game: u64 = name.split('-').next().and_then(|n| n.parse().ok()).ok_or_else(gone)?;
    let post = hyrust_library::booru_items::post_of(hyrust_library::booru_items::ItemKind::Game, game).ok_or_else(gone)?;
    let hidden = crate::visibility::hidden_booru(&state, &caller).await?;
    if crate::visibility::is_hidden(&hidden, post) {
        return Err(gone());
    }
    let lib = Arc::clone(&state.library);
    let (bytes, mime) = blocking(move || {
        // the picture must be this game's own
        let g = lib.game(game, &[])?;
        if g.cover != name && g.banner != name && !g.screenshots.contains(&name) {
            return Err(hyrust_library::LibraryError::Invalid("not this game's picture".into()));
        }
        lib.game_image_bytes(&name)
    })
    .await
    .map_err(|_| gone())?;
    Ok(([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "private, max-age=31536000, immutable".to_string())], bytes).into_response())
}

/// The story a post is, when the caller may see it.
async fn story_seen(state: &SharedState, caller: &Caller, post: u32) -> ApiResult<u64> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden_booru(state, caller).await?;
    match hyrust_library::booru_items::item_of(post) {
        Some((hyrust_library::booru_items::ItemKind::Story, id)) if !crate::visibility::is_hidden(&hidden, post) => Ok(id),
        _ => Err(ApiError::not_found("no such story")),
    }
}

/// `GET /api/story/<post>/chapters/<n>` (from 0): `{title, html}`, the HTML
/// kept to a reader's tags.
async fn story_chapter(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path((post, at)): Path<(u32, usize)>) -> ApiResult<Json<Value>> {
    let id = story_seen(&state, &caller, post).await?;
    let lib = Arc::clone(&state.library);
    let found = blocking(move || lib.booru_chapter(id, at)).await?;
    let (title, html) = found.ok_or_else(|| ApiError::not_found("no such chapter"))?;
    Ok(Json(json!({ "title": title, "html": html })))
}

/// `GET /api/story/<post>/author-image`: the picture kept of its author.
async fn story_author_image(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(post): Path<u32>) -> ApiResult<Response> {
    let id = story_seen(&state, &caller, post).await?;
    let lib = Arc::clone(&state.library);
    let found = blocking(move || lib.author_avatar(&lib.story(id, &[])?.author)).await?;
    let (bytes, mime) = found.ok_or_else(|| ApiError::not_found("no picture"))?;
    Ok(([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "private, max-age=3600".to_string())], bytes).into_response())
}

/// Which copy of a file a name asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    Full,
    Thumbnail,
    Preview,
}

/// `f<sha256>.<ext>`, `t<sha256>.thumbnail` or `p<sha256>.preview`.
fn parse_file_name(name: &str) -> Option<(Which, &str)> {
    let copy = match name.as_bytes().first()? {
        b'f' => Which::Full,
        b't' => Which::Thumbnail,
        b'p' => Which::Preview,
        _ => return None,
    };
    let hash = name.get(1..65)?;
    hash.bytes().all(|b| b.is_ascii_hexdigit()).then_some((copy, hash))
}

async fn file(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let (copy, hash) = parse_file_name(&name).ok_or_else(|| ApiError::not_found("no such file"))?;
    let hash = hash.to_ascii_lowercase();
    let hidden = crate::visibility::hidden_booru(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let id = blocking(move || lib.resolve_file(&hash)).await.map_err(|_| ApiError::not_found("no such file"))?;
    if crate::visibility::is_hidden(&hidden, id.raw()) {
        return Err(ApiError::not_found("no such file"));
    }
    let lib = Arc::clone(&state.library);
    if copy != Which::Full {
        let made = blocking(move || if copy == Which::Preview { lib.preview(id) } else { lib.thumbnail(id) }).await?;
        let Some((bytes, mime)) = made else {
            return Err(ApiError::not_found("no such copy"));
        };
        return Ok(([(header::CONTENT_TYPE, mime.mime_type())], bytes).into_response());
    }
    let Some((path, mime)) = blocking(move || lib.content_path(id)).await? else {
        return Err(ApiError::not_found("no such file"));
    };
    if !path.exists() {
        return Err(ApiError::not_found("file is missing from the file store"));
    }
    let mut res = ServeFile::new(path)
        .oneshot(req)
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .into_response();
    let h = res.headers_mut();
    h.insert(header::X_CONTENT_TYPE_OPTIONS, axum::http::HeaderValue::from_static("nosniff"));
    if matches!(mime, hyrust_core::Mime::ImageSvg | hyrust_core::Mime::TextHtml) {
        h.insert(header::CONTENT_SECURITY_POLICY, axum::http::HeaderValue::from_static("default-src 'none'; sandbox"));
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_translate() {
        let (t, s, d) = translate("blue_sky -cloud  species:red_fox order:size_asc");
        assert_eq!(t, ["blue sky", "-cloud", "species:red fox"]);
        assert_eq!((s, d), (SortField::Size, false));
        let (t, s, d) = translate("fo* system:width>=1920 order:posted");
        assert_eq!(t, ["fo*", "system:width>=1920"]);
        assert_eq!((s, d), (SortField::ImportTime, true));
        assert_eq!(translate("").0, Vec::<String>::new());
        assert_eq!(translate("- order:random").1, SortField::Random);
    }

    #[test]
    fn file_names_parse() {
        let h = "a".repeat(64);
        assert_eq!(parse_file_name(&format!("f{h}.jpg")), Some((Which::Full, h.as_str())));
        assert_eq!(parse_file_name(&format!("t{h}.thumbnail")), Some((Which::Thumbnail, h.as_str())));
        assert_eq!(parse_file_name("fabc.jpg"), None);
        assert_eq!(parse_file_name(&format!("x{h}")), None);
        assert_eq!(parse_file_name(&format!("f{}", "g".repeat(64))), None);
    }
}
