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
//! * `GET /files/f<sha256>.<ext>` the file (byte ranges, so videos seek)
//! * `GET /files/t<sha256>.thumbnail` its thumbnail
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
        .route("/files/{name}", get(file))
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

fn posted(ms: u64) -> Option<String> {
    jiff::Timestamp::from_millisecond(ms as i64).ok().map(|t| t.to_string())
}

#[derive(Deserialize)]
pub struct PostsQuery {
    #[serde(default)]
    query: String,
    #[serde(default)]
    page: usize,
}

async fn posts(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<PostsQuery>,
) -> ApiResult<Json<Value>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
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
    let (total, posts, tags) = blocking(move || {
        let res = lib.search_filtered(&req, hidden.as_deref())?;
        let summaries = lib.summaries(&res.ids)?;
        // The page's most common tags, each with how many visible files in
        // the library carry it.
        let mut tags = Vec::new();
        if first && !res.ids.is_empty() {
            let ids: Vec<FileId> = res.ids.iter().map(|i| FileId::new(*i)).collect();
            for e in lib.tag_summary(None, &ids, SIDEBAR_TAGS, true)? {
                let t = e.tag.to_string();
                let mut files = lib.search_bitmap(std::slice::from_ref(&t), None, None).unwrap_or_default();
                if let Some(h) = hidden.as_deref() {
                    files -= h;
                }
                tags.push(json!([out_tag(&t), files.len()]));
            }
        }
        Ok((res.total, summaries.iter().map(post_json).collect::<Vec<_>>(), tags))
    })
    .await?;
    let mut out = json!({ "posts": posts, "total": total, "pageSize": PAGE_SIZE });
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
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    if crate::visibility::is_hidden(&hidden, id) {
        return Err(ApiError::not_found(format!("no post {id}")));
    }
    let lib = Arc::clone(&state.library);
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
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let (terms, _, _) = translate(&q.query);
    let lib = Arc::clone(&state.library);
    let ids = blocking(move || {
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let mut found = lib.search_bitmap(&terms, None, None).unwrap_or_default();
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
    let (role, key) = (caller.role, caller.key_prefix.clone());
    let hits = blocking(move || {
        let hidden_tags = lib.hidden_tags_for(role, key.as_deref())?;
        let hidden = if hidden_tags.is_empty() { None } else { Some(lib.hidden_files(&hidden_tags)?) };
        lib.autocomplete_visible(None, &prefix, 50, true, &hidden_tags, hidden.as_ref())
    })
    .await?;
    let tags: BTreeMap<String, u64> = hits.into_iter().map(|h| (out_tag(&h.tag.to_string()), h.count)).collect();
    Ok(Json(json!({ "tags": tags })))
}

/// `f<sha256>.<ext>` or `t<sha256>.thumbnail`.
fn parse_file_name(name: &str) -> Option<(bool, &str)> {
    let thumb = match name.as_bytes().first()? {
        b'f' => false,
        b't' => true,
        _ => return None,
    };
    let hash = name.get(1..65)?;
    hash.bytes().all(|b| b.is_ascii_hexdigit()).then_some((thumb, hash))
}

async fn file(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let (thumb, hash) = parse_file_name(&name).ok_or_else(|| ApiError::not_found("no such file"))?;
    let hash = hash.to_ascii_lowercase();
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let id = blocking(move || lib.resolve_file(&hash)).await.map_err(|_| ApiError::not_found("no such file"))?;
    if crate::visibility::is_hidden(&hidden, id.raw()) {
        return Err(ApiError::not_found("no such file"));
    }
    let lib = Arc::clone(&state.library);
    if thumb {
        let Some((bytes, mime)) = blocking(move || lib.thumbnail(id)).await? else {
            return Err(ApiError::not_found("no thumbnail"));
        };
        return Ok(([(header::CONTENT_TYPE, mime.mime_type())], bytes).into_response());
    }
    let Some((path, _)) = blocking(move || lib.content_path(id)).await? else {
        return Err(ApiError::not_found("no such file"));
    };
    if !path.exists() {
        return Err(ApiError::not_found("file is missing from the file store"));
    }
    let res = ServeFile::new(path)
        .oneshot(req)
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(res.into_response())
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
        assert_eq!(parse_file_name(&format!("f{h}.jpg")), Some((false, h.as_str())));
        assert_eq!(parse_file_name(&format!("t{h}.thumbnail")), Some((true, h.as_str())));
        assert_eq!(parse_file_name("fabc.jpg"), None);
        assert_eq!(parse_file_name(&format!("x{h}")), None);
        assert_eq!(parse_file_name(&format!("f{}", "g".repeat(64))), None);
    }
}
