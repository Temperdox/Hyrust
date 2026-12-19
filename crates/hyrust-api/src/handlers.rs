use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Extension, Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::Query;
use hyrust_api_types::*;
use hyrust_core::{FileId, Permission, Tag};
use hyrust_library::{ImportOptions, TagEdit};
use serde::Deserialize;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::{ApiError, ApiResult, Caller, SharedState, blocking};

// Basics

pub async fn version(State(state): State<SharedState>) -> Json<VersionInfo> {
    Json(VersionInfo {
        api_version: API_VERSION,
        hyrust_version: hyrust_core::VERSION.to_string(),
        booru_port: state.config.booru_port,
    })
}

pub async fn verify(Extension(caller): Extension<Caller>) -> Json<VerifyResponse> {
    Json(VerifyResponse {
        name: caller.name,
        permissions: caller.permissions,
        role: caller.role,
        sees: hyrust_api_types::Sees { level: hyrust_api_types::SeesLevel::of(caller.view.level), hide: caller.view.hide },
    })
}

/// What the daemon is doing right now: traffic, clients, jobs, store.
pub async fn status(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<hyrust_api_types::DaemonStatus>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let m = Arc::clone(&state.metrics);
    let now_secs = hyrust_core::now_ms() / 1000;
    let (n_req, n_err, n_min) = m.native.snapshot(now_secs);
    let (h_req, h_err, h_min) = m.hydrus.snapshot(now_secs);
    let net = state.jobs.fetcher().stats();
    let lib = Arc::clone(&state.library);
    let (routes, solver, running, queued, keys_total, store_bytes) = blocking(move || {
        let settings = lib.network_settings()?;
        let jobs = lib.jobs()?;
        let running = jobs.iter().filter(|j| matches!(j.state, hyrust_core::JobState::Running)).count() as u64;
        let queued = jobs.iter().filter(|j| matches!(j.state, hyrust_core::JobState::Queued)).count() as u64;
        let keys_total = lib.access_keys()?.len() as u64;
        let store_bytes = std::fs::metadata(lib.store.path()).map(|md| md.len()).unwrap_or(0);
        Ok((settings.routes.iter().map(|r| r.name.clone()).collect::<Vec<_>>(), !settings.flaresolverr_url.trim().is_empty(), running, queued, keys_total, store_bytes))
    })
    .await?;
    let hydrus_up = m.hydrus_up.load(std::sync::atomic::Ordering::Relaxed);
    Ok(Json(hyrust_api_types::DaemonStatus {
        version: hyrust_core::VERSION.to_string(),
        started_ms: m.started_ms,
        uptime_secs: m.started.elapsed().as_secs(),
        apis: vec![
            hyrust_api_types::ApiStatus {
                name: "native".into(),
                bind: state.config.bind.map(|b| b.to_string()),
                active: true,
                requests: n_req,
                requests_last_minute: n_min,
                errors: n_err,
            },
            hyrust_api_types::ApiStatus {
                name: "hydrus-compatible".into(),
                bind: state.config.hydrus_bind.map(|b| b.to_string()),
                active: hydrus_up,
                requests: h_req,
                requests_last_minute: h_min,
                errors: h_err,
            },
        ],
        event_streams: m.event_streams.load(std::sync::atomic::Ordering::Relaxed),
        keys_active: m.keys_active(300_000),
        keys_total,
        compat_sessions: state.hydrus.session_count() as u64,
        net_requests: net.requests,
        net_bytes_in: net.bytes_in,
        net_errors: net.errors,
        net_in_flight: net.in_flight,
        routes,
        solver_configured: solver,
        jobs_running: running,
        jobs_queued: queued,
        job_workers: state.jobs.workers() as u64,
        store_bytes,
        schema_version: hyrust_library::SCHEMA_VERSION,
    }))
}

pub async fn services(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<Vec<ServiceInfo>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    let services = blocking(move || lib.services()).await?;
    Ok(Json(services.iter().map(ServiceInfo::from).collect()))
}

pub async fn stats(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<LibraryStats>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.stats()).await?))
}

// Search

#[derive(Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    pub q: Vec<String>,
    pub file_domain: Option<String>,
    pub tag_domain: Option<String>,
    pub sort: Option<String>,
    pub order: Option<String>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
    pub seed: Option<u64>,
    pub ids_only: Option<bool>,
}

async fn run_search(state: SharedState, caller: &Caller, req: SearchRequest) -> ApiResult<Json<SearchResponse>> {
    let hidden = crate::visibility::hidden(&state, caller).await?;
    let lib = Arc::clone(&state.library);
    let (result, files) = blocking(move || {
        let result = lib.search_filtered(&req, hidden.as_deref())?;
        let files = if req.ids_only {
            Vec::new()
        } else {
            lib.summaries(&result.ids)?
        };
        Ok((result, files))
    })
    .await?;
    Ok(Json(SearchResponse { result, files }))
}

pub async fn search_get(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<SearchQuery>,
) -> ApiResult<Json<SearchResponse>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let sort = match q.sort.as_deref() {
        Some(s) => SortField::parse(s)
            .ok_or_else(|| ApiError::bad_request(format!("unknown sort {s:?}")))?,
        None => SortField::ImportTime,
    };
    let descending = match q.order.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None | Some("desc") | Some("descending") => true,
        Some("asc") | Some("ascending") => false,
        Some(o) => return Err(ApiError::bad_request(format!("unknown order {o:?}"))),
    };
    let req = SearchRequest {
        scope: Default::default(),
        terms: q.q,
        file_domain: q.file_domain,
        tag_domain: q.tag_domain,
        sort,
        descending,
        offset: q.offset.unwrap_or(0),
        limit: q.limit.unwrap_or(100),
        seed: q.seed,
        ids_only: q.ids_only.unwrap_or(false),
    };
    run_search(state, &caller, req).await
}

/// Summaries for explicit ids, in the order given; unknown ids are dropped.
/// Pages with a manual order fetch their files through this.
pub async fn files_summaries(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<SummariesBody>,
) -> ApiResult<Json<Vec<FileSummary>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    if body.ids.len() > 10_000 {
        return Err(ApiError::bad_request("at most 10000 ids per request"));
    }
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let ids: Vec<u32> = body.ids.iter().copied().filter(|i| !crate::visibility::is_hidden(&hidden, *i)).collect();
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.summaries(&ids)).await?))
}

pub async fn search_post(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(req): Json<SearchRequest>,
) -> ApiResult<Json<SearchResponse>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    run_search(state, &caller, req).await
}

// Files

fn file_id(id: u32) -> FileId {
    FileId::new(id)
}

pub async fn file_detail(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
) -> ApiResult<Json<FileDetail>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    if crate::visibility::is_hidden(&hidden, id) {
        return Err(ApiError::not_found(format!("no file {id}")));
    }
    let lib = Arc::clone(&state.library);
    let detail = blocking(move || lib.detail(file_id(id))).await?;
    detail
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("no file {id}")))
}

pub async fn file_by_hash(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(sha256): Path<String>,
) -> ApiResult<Json<FileDetail>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let detail = blocking(move || {
        let id = lib.resolve_file(&sha256)?;
        if hyrust_library::visibility::is_hidden(id, hidden.as_deref()) {
            return Ok(None);
        }
        lib.detail(id)
    })
    .await?;
    detail
        .map(Json)
        .ok_or_else(|| ApiError::not_found("no such file"))
}

pub async fn file_content(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
    req: Request,
) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    if crate::visibility::is_hidden(&hidden, id) {
        return Err(ApiError::not_found(format!("no file {id}")));
    }
    let lib = Arc::clone(&state.library);
    let Some((path, mime)) = blocking(move || lib.content_path(file_id(id))).await? else {
        return Err(ApiError::not_found(format!("no file {id}")));
    };
    if !path.exists() {
        return Err(ApiError::not_found(format!(
            "file {id} is missing from the file store"
        )));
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

pub async fn file_thumbnail(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    if crate::visibility::is_hidden(&hidden, id) {
        return Err(ApiError::not_found(format!("no thumbnail for file {id}")));
    }
    let lib = Arc::clone(&state.library);
    let Some((bytes, mime)) = blocking(move || lib.thumbnail(file_id(id))).await? else {
        return Err(ApiError::not_found(format!("no thumbnail for file {id}")));
    };
    Ok((
        [
            (header::CONTENT_TYPE, mime.mime_type().to_string()),
            (
                header::CACHE_CONTROL,
                "public, max-age=31536000, immutable".to_string(),
            ),
        ],
        Body::from(bytes),
    )
        .into_response())
}

/// A smaller copy of a picture, for a viewer to show while the picture itself
/// loads.
pub async fn file_preview(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    if crate::visibility::is_hidden(&hidden, id) {
        return Err(ApiError::not_found(format!("no preview for file {id}")));
    }
    let lib = Arc::clone(&state.library);
    let Some((bytes, mime)) = blocking(move || lib.preview(file_id(id))).await? else {
        return Err(ApiError::not_found(format!("no preview for file {id}")));
    };
    Ok((
        [
            (header::CONTENT_TYPE, mime.mime_type().to_string()),
            (
                header::CACHE_CONTROL,
                "public, max-age=31536000, immutable".to_string(),
            ),
        ],
        Body::from(bytes),
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct ThumbnailPackQuery {
    /// Comma-separated file ids, at most 200.
    pub ids: String,
}

/// Many thumbnails in one response, so a fast scroll costs a few requests
/// instead of hundreds. Framing per entry: u32 LE id, u16 LE mime length,
/// mime bytes, u32 LE data length, data. Files without a thumbnail are left
/// out.
pub async fn file_thumbnails_pack(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<ThumbnailPackQuery>,
) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let ids: Vec<u32> = q
        .ids
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .filter(|i| !crate::visibility::is_hidden(&hidden, *i))
        .take(200)
        .collect();
    let lib = Arc::clone(&state.library);
    let pack = blocking(move || {
        let mut out: Vec<u8> = Vec::with_capacity(ids.len() * 16 * 1024);
        // One file whose thumbnail cannot be made must not sink the whole
        // pack: it is left out, and the grid shows it as having none.
        for id in ids {
            match lib.thumbnail(file_id(id)) {
                Ok(Some((bytes, mime))) => {
                    let mime = mime.mime_type();
                    out.extend_from_slice(&id.to_le_bytes());
                    out.extend_from_slice(&(mime.len() as u16).to_le_bytes());
                    out.extend_from_slice(mime.as_bytes());
                    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                    out.extend_from_slice(&bytes);
                }
                Ok(None) => {}
                Err(e) => tracing::debug!(id, error = %e, "thumbnail skipped in pack"),
            }
        }
        Ok(out)
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CACHE_CONTROL, "private, max-age=0".to_string()),
        ],
        Body::from(pack),
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct DistanceQuery {
    pub distance: Option<u32>,
    pub limit: Option<usize>,
}

pub async fn file_similar(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
    Query(q): Query<DistanceQuery>,
) -> ApiResult<Json<Vec<SimilarHit>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    if crate::visibility::is_hidden(&hidden, id) {
        return Err(ApiError::not_found(format!("no file {id}")));
    }
    let lib = Arc::clone(&state.library);
    let mut hits =
        blocking(move || lib.similar(file_id(id), q.distance.unwrap_or(4), q.limit.unwrap_or(50)))
            .await?;
    hits.retain(|h| !crate::visibility::is_hidden(&hidden, h.id));
    Ok(Json(hits))
}

pub async fn duplicates(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<DistanceQuery>,
) -> ApiResult<Json<DuplicatesResponse>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let mut res =
        blocking(move || lib.duplicate_pairs(q.distance.unwrap_or(4), q.limit.unwrap_or(100)))
            .await?;
    if let Some(h) = hidden.as_deref() {
        let before = res.pairs.len() as u64;
        res.pairs.retain(|p| !h.contains(p.a) && !h.contains(p.b));
        let dropped = before - res.pairs.len() as u64;
        res.total = res.total.saturating_sub(dropped);
    }
    Ok(Json(res))
}

// Duplicate filter

pub async fn quality_stats(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<hyrust_api_types::QualityStats>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.quality_stats()).await?))
}

#[derive(Deserialize, Default)]
pub struct QualityScanBody {
    /// Forget what was found and look at everything again.
    #[serde(default)]
    pub again: bool,
}

/// Start the quality scan in the background (it reads every picture once,
/// so it takes a while on a large library); the stats say how far it is.
pub async fn quality_scan(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    body: Option<Json<QualityScanBody>>,
) -> ApiResult<Json<hyrust_api_types::QualityStats>> {
    caller.require(Permission::EditFileRelationships)?;
    let again = body.map(|b| b.0.again).unwrap_or(false);
    let lib = Arc::clone(&state.library);
    tokio::task::spawn_blocking(move || {
        if let Err(e) = lib.quality_scan(again) {
            tracing::warn!("quality scan: {e}");
        }
    });
    // let it mark itself as running before the answer is read
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.quality_stats()).await?))
}

pub async fn quality_stop(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<hyrust_api_types::QualityStats>> {
    caller.require(Permission::EditFileRelationships)?;
    state.library.quality_scan_stop();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.quality_stats()).await?))
}

pub async fn duplicates_stats(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<hyrust_api_types::DuplicateStats>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.duplicate_stats()).await?))
}

#[derive(Deserialize)]
pub struct PairsQuery {
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

pub async fn duplicates_pairs(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<PairsQuery>,
) -> ApiResult<Json<hyrust_api_types::DuplicatePairsResponse>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let (offset, limit) = (q.offset.unwrap_or(0), q.limit.unwrap_or(20));
    Ok(Json(blocking(move || lib.potential_pairs(offset, limit, hidden.as_deref())).await?))
}

pub async fn duplicates_search(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::DuplicateSearchBody>,
) -> ApiResult<Json<hyrust_api_types::DuplicateSearchResponse>> {
    caller.require(Permission::EditFileRelationships)?;
    if body.distance > 16 {
        return Err(ApiError::bad_request("distance is at most 16"));
    }
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.find_potential_pairs(body.distance)).await?))
}

pub async fn duplicates_decide(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::DuplicateDecisionBody>,
) -> ApiResult<Json<hyrust_api_types::DuplicateStats>> {
    caller.require(Permission::EditFileRelationships)?;
    if body.delete_other {
        caller.require(Permission::ImportAndDeleteFiles)?;
    }
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    if crate::visibility::is_hidden(&hidden, body.a) || crate::visibility::is_hidden(&hidden, body.b) {
        return Err(ApiError::not_found("no such file"));
    }
    let lib = Arc::clone(&state.library);
    Ok(Json(
        blocking(move || {
            lib.decide_pair(&body)?;
            lib.duplicate_stats()
        })
        .await?,
    ))
}

/// Raise a notice: a toast in every open app, through the event stream.
/// Plugins and agents style it with the notice markup.
pub async fn notices_post(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::NoticeBody>,
) -> ApiResult<Json<hyrust_api_types::NoticeInfo>> {
    caller.require(Permission::ManagePopups)?;
    let title = body.title.trim();
    if title.is_empty() {
        return Err(ApiError::bad_request("a notice needs a title"));
    }
    if title.len() > 300 || body.body.as_deref().is_some_and(|b| b.len() > 4000) {
        return Err(ApiError::bad_request("a notice is a title of up to 300 characters and a body of up to 4000"));
    }
    let notice = hyrust_api_types::NoticeInfo {
        id: 0,
        kind: body.kind,
        title: title.to_string(),
        body: body.body.map(|b| b.trim().to_string()).filter(|b| !b.is_empty()),
        ttl_ms: body.ttl_ms,
        source: Some(caller.client.clone().unwrap_or_else(|| caller.name.clone())),
        at_ms: 0,
        read: false,
        job: None,
        key: body.id.as_deref().map(str::trim).filter(|s| !s.is_empty() && s.len() <= 100).map(String::from),
    };
    let lib = Arc::clone(&state.library);
    let client = caller.client.clone();
    Ok(Json(blocking(move || lib.add_notice(notice, client.as_deref())).await?))
}

pub async fn notices_get(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<hyrust_api_types::NoticeInfo>>> {
    caller.require(Permission::ManagePopups)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.notices()).await?))
}

pub async fn notices_read(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::NoticesReadBody>,
) -> ApiResult<Json<AffectedResponse>> {
    caller.require(Permission::ManagePopups)?;
    let lib = Arc::clone(&state.library);
    let affected = blocking(move || lib.mark_notices_read(&body.ids, body.all)).await?;
    Ok(Json(AffectedResponse { affected }))
}

pub async fn notice_delete(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u64>) -> ApiResult<Json<DeletedResponse>> {
    caller.require(Permission::ManagePopups)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(DeletedResponse { deleted: blocking(move || lib.delete_notice(id)).await? }))
}

pub async fn notices_clear(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<AffectedResponse>> {
    caller.require(Permission::ManagePopups)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(AffectedResponse { affected: blocking(move || lib.clear_notices()).await? }))
}

/// Settle many pairs by a policy; a dry run only reports.
pub async fn duplicates_batch(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(policy): Json<hyrust_api_types::BatchPolicy>,
) -> ApiResult<Json<hyrust_api_types::BatchResult>> {
    caller.require(Permission::EditFileRelationships)?;
    if policy.delete_other && !policy.dry_run {
        caller.require(Permission::ImportAndDeleteFiles)?;
    }
    if !(0.0..=1.0).contains(&policy.min_confidence) {
        return Err(ApiError::bad_request("min_confidence is between 0 and 1"));
    }
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.batch_decide(&policy, hidden.as_deref())).await?))
}

pub async fn file_relationships(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
) -> ApiResult<Json<hyrust_api_types::FileRelationships>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    if crate::visibility::is_hidden(&hidden, id) {
        return Err(ApiError::not_found(format!("no file {id}")));
    }
    let lib = Arc::clone(&state.library);
    let mut r = blocking(move || lib.relationships(file_id(id))).await?;
    let keep = |v: &mut Vec<u32>| v.retain(|i| !crate::visibility::is_hidden(&hidden, *i));
    keep(&mut r.duplicates);
    keep(&mut r.alternates);
    keep(&mut r.false_positives);
    keep(&mut r.potentials);
    Ok(Json(r))
}

fn parse_tags(raw: &[String]) -> ApiResult<Vec<Tag>> {
    raw.iter()
        .map(|t| Tag::parse(t).map_err(|e| ApiError::bad_request(e.to_string())))
        .collect()
}

pub async fn file_tags(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
    Json(body): Json<TagEditBody>,
) -> ApiResult<Json<TagEditResponse>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    if crate::visibility::is_hidden(&hidden, id) {
        return Err(ApiError::not_found(format!("no file {id}")));
    }
    let edit = TagEdit {
        add: parse_tags(&body.add)?,
        remove: parse_tags(&body.remove)?,
    };
    let lib = Arc::clone(&state.library);
    let actor = caller.tag_actor(body.source.as_deref());
    let (view, prefix) = (caller.view.clone(), caller.key_prefix.clone());
    let (changes, kept) = blocking(move || {
        let kept = lib.taggable(&[file_id(id)], view.level, prefix.as_deref())?;
        if kept.skipped > 0 {
            return Ok((0, kept));
        }
        let service = lib.tag_service_for_write(body.service.as_deref())?;
        Ok((lib.edit_tags_many_as(&[file_id(id)], service, &edit, actor.as_deref())?, kept))
    })
    .await?;
    if kept.skipped > 0 {
        return Err(ApiError::forbidden(format!(
            "the tagging rule \"{}\" keeps this key from tagging file {id}",
            kept.rules.join("\", \"")
        )));
    }
    Ok(Json(TagEditResponse { changes, skipped: 0, skipped_by: Vec::new() }))
}

/// A file the caller may edit: it exists and no content rule hides it.
async fn editable_file(state: &SharedState, caller: &Caller, id: u32) -> ApiResult<FileId> {
    let hidden = crate::visibility::hidden(state, caller).await?;
    if crate::visibility::is_hidden(&hidden, id) {
        return Err(ApiError::not_found(format!("no file {id}")));
    }
    let lib = Arc::clone(&state.library);
    let exists = blocking(move || Ok(lib.summaries(&[id])?.len() == 1)).await?;
    if !exists {
        return Err(ApiError::not_found(format!("no file {id}")));
    }
    Ok(file_id(id))
}

/// Replace a file's notes; answers the file's detail.
pub async fn file_notes_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
    Json(body): Json<hyrust_api_types::NotesBody>,
) -> ApiResult<Json<FileDetail>> {
    caller.require(Permission::EditFileNotes)?;
    let file = editable_file(&state, &caller, id).await?;
    let notes: Vec<(String, String)> = body
        .notes
        .iter()
        .map(|n| (n.name.trim().to_string(), n.text.trim_end().to_string()))
        .filter(|(n, t)| !n.is_empty() && !t.is_empty())
        .collect();
    let lib = Arc::clone(&state.library);
    let detail = blocking(move || {
        lib.set_notes(file, &notes)?;
        lib.detail(file)
    })
    .await?;
    detail.map(Json).ok_or_else(|| ApiError::not_found(format!("no file {id}")))
}

/// Attach and forget urls; answers the file's detail.
pub async fn file_urls_edit(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
    Json(body): Json<hyrust_api_types::UrlsEditBody>,
) -> ApiResult<Json<FileDetail>> {
    caller.require(Permission::ImportAndEditUrls)?;
    let file = editable_file(&state, &caller, id).await?;
    for u in body.add.iter() {
        if !(u.starts_with("http://") || u.starts_with("https://")) {
            return Err(ApiError::bad_request(format!("{u:?} is not an http url")));
        }
    }
    let lib = Arc::clone(&state.library);
    let detail = blocking(move || {
        lib.edit_urls(file, &body.add, &body.remove)?;
        lib.detail(file)
    })
    .await?;
    detail.map(Json).ok_or_else(|| ApiError::not_found(format!("no file {id}")))
}

/// Set or clear a rating; answers the file's detail.
pub async fn file_rating_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
    Json(body): Json<hyrust_api_types::RatingBody>,
) -> ApiResult<Json<FileDetail>> {
    caller.require(Permission::EditFileRatings)?;
    let file = editable_file(&state, &caller, id).await?;
    let lib = Arc::clone(&state.library);
    let detail = blocking(move || {
        let service = lib.resolve_service(&body.service)?.id;
        lib.set_rating(file, service, body.value)?;
        lib.detail(file)
    })
    .await?;
    detail.map(Json).ok_or_else(|| ApiError::not_found(format!("no file {id}")))
}

fn visible_ids(body_ids: &[u32], hidden: Option<&roaring::RoaringBitmap>) -> Vec<FileId> {
    body_ids
        .iter()
        .copied()
        .filter(|id| !hidden.is_some_and(|h| h.contains(*id)))
        .map(FileId::new)
        .collect()
}

pub async fn files_archive(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<IdsBody>,
) -> ApiResult<Json<AffectedResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let ids = visible_ids(&body.ids, hidden.as_deref());
    let n = ids.len() as u64;
    blocking(move || lib.set_inbox(&ids, false)).await?;
    Ok(Json(AffectedResponse { affected: n }))
}

pub async fn files_inbox(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<IdsBody>,
) -> ApiResult<Json<AffectedResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let ids = visible_ids(&body.ids, hidden.as_deref());
    let n = ids.len() as u64;
    blocking(move || lib.set_inbox(&ids, true)).await?;
    Ok(Json(AffectedResponse { affected: n }))
}

/// Stream mode's blur and hide lists, matched in one go (see
/// `hyrust_library::tag_lines`). Files hidden from the caller are left out.
pub async fn files_match(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(req): Json<hyrust_api_types::MatchRequest>,
) -> ApiResult<Json<hyrust_api_types::MatchResponse>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    if req.lines.len() > 500 {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "at most 500 lines"));
    }
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let ids = blocking(move || {
        let mut found = lib.match_lines(&req.lines)?;
        if let Some(h) = hidden.as_deref() {
            found -= h;
        }
        Ok(found.into_iter().collect())
    })
    .await?;
    Ok(Json(hyrust_api_types::MatchResponse { ids }))
}

pub async fn files_trash(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<IdsBody>,
) -> ApiResult<Json<AffectedResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let ids = visible_ids(&body.ids, hidden.as_deref());
    let affected = blocking(move || lib.trash(&ids, body.reason.as_deref())).await?;
    Ok(Json(AffectedResponse { affected }))
}

pub async fn files_restore(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<IdsBody>,
) -> ApiResult<Json<AffectedResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let ids = visible_ids(&body.ids, hidden.as_deref());
    let affected = blocking(move || lib.restore(&ids)).await?;
    Ok(Json(AffectedResponse { affected }))
}

/// Remove files as if they were never imported (any domain, no deletion
/// record kept, bytes removed). For cleaning up after a test run.
pub async fn files_discard(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<IdsBody>,
) -> ApiResult<Json<PurgeReport>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    if !body.confirm {
        return Err(ApiError::bad_request(
            "discard deletes files from disk; set \"confirm\": true",
        ));
    }
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let ids = visible_ids(&body.ids, hidden.as_deref());
    Ok(Json(blocking(move || lib.discard(&ids)).await?))
}

pub async fn files_purge(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<IdsBody>,
) -> ApiResult<Json<PurgeReport>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    if !body.confirm {
        return Err(ApiError::bad_request(
            "purge deletes files from disk; set \"confirm\": true",
        ));
    }
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let ids = visible_ids(&body.ids, hidden.as_deref());
    Ok(Json(blocking(move || lib.purge(&ids)).await?))
}

/// Download files deleted for good again, from the urls kept for each.
pub async fn files_download_again(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<IdsBody>,
) -> ApiResult<Json<hyrust_api_types::DownloadAgain>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let ids = visible_ids(&body.ids, hidden.as_deref());
    let (items, without_link, still_here) = blocking(move || {
        let (mut items, mut without_link, mut still_here) = (Vec::new(), 0, 0);
        for id in ids {
            if !lib.is_deleted_for_good(id)? {
                still_here += 1;
            } else if lib.recover_target(id)?.is_none_or(|(.., urls)| urls.is_empty()) {
                without_link += 1;
            } else {
                items.push(format!("again:{}", id.raw()));
            }
        }
        Ok((items, without_link, still_here))
    })
    .await?;
    let job = if items.is_empty() {
        None
    } else {
        let name = format!("download {} deleted file{} again", items.len(), if items.len() == 1 { "" } else { "s" });
        Some(job_info(&state.jobs.create(hyrust_core::JobKind::RecoverFiles, &name, &ImportJobParams::default(), items).await?))
    };
    Ok(Json(hyrust_api_types::DownloadAgain { job, without_link, still_here }))
}

// Import

/// Whether files deleted for good are let back in, from now on. (`GET
/// /stats` says how it stands.)
pub async fn import_deleted_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::DeletedLetIn>,
) -> ApiResult<Json<hyrust_api_types::DeletedLetIn>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(hyrust_api_types::DeletedLetIn { enabled: blocking(move || lib.set_deleted_let_in(body.enabled)).await? }))
}

fn import_options(
    lib: &hyrust_library::Library,
    tags: &[String],
    tag_service: Option<&str>,
    archived: bool,
    allow_deleted: bool,
) -> hyrust_library::Result<ImportOptions> {
    let mut opts = ImportOptions {
        archived,
        allow_deleted: allow_deleted || lib.deleted_let_in()?,
        ..Default::default()
    };
    opts.tags = tags
        .iter()
        .map(|t| Tag::parse(t))
        .collect::<std::result::Result<_, _>>()?;
    if let Some(s) = tag_service {
        opts.tag_service = Some(lib.resolve_service(s)?.id);
    }
    Ok(opts)
}

/// A browser's "send to Hyrust": one image, or a page and its images.
pub async fn import_web(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::WebSendBody>,
) -> ApiResult<Json<hyrust_api_types::WebSendResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let params = ImportJobParams { tags: body.tags.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect(), ..Default::default() };
    let (rec, mode, known) = state.jobs.create_web(&body, &params).await?;
    Ok(Json(hyrust_api_types::WebSendResponse { count: rec.total, job: job_info(&rec), mode: mode.to_string(), known }))
}

/// Which of some addresses Hyrust has a downloader for, so the companion
/// extension follows only the others itself. At most 500.
pub async fn import_web_plan(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::WebPlanBody>,
) -> ApiResult<Json<hyrust_api_types::WebPlanResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    if body.urls.len() > 500 {
        return Err(ApiError::bad_request("at most 500 addresses at a time"));
    }
    let set = state.jobs.downloaders().read().unwrap_or_else(|p| p.into_inner());
    let kinds = body.urls.iter().map(|u| set.kind_of(u).map(str::to_string)).collect();
    Ok(Json(hyrust_api_types::WebPlanResponse { kinds }))
}

/// Import files from paths the daemon can see. Directories are recursed.
pub async fn import_paths(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<ImportBody>,
) -> ApiResult<Json<ImportPathsResponse>> {
    // tags given with an import are part of it (as /import/web and the
    // companion extension's), so "import" is the permission it needs
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    let response = blocking(move || {
        let opts = import_options(
            &lib,
            &body.tags,
            body.tag_service.as_deref(),
            body.archived,
            body.allow_deleted,
        )?;
        let files = hyrust_library::Library::collect_paths(&body.paths)?;
        let mut results = Vec::new();
        let summary = lib.import_paths(&files, &opts, 64, &mut |path, r| {
            results.push(match r {
                Ok(res) => ImportPathResult {
                    path: path.to_path_buf(),
                    result: Some(res.clone()),
                    error: None,
                },
                Err(e) => ImportPathResult {
                    path: path.to_path_buf(),
                    result: None,
                    error: Some(e.to_string()),
                },
            });
        })?;
        Ok(ImportPathsResponse { summary, results })
    })
    .await?;
    Ok(Json(response))
}

/// Import the raw request body as one file.
pub async fn import_upload(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<UploadQuery>,
    body: axum::body::Bytes,
) -> ApiResult<Json<UploadResponse>> {
    // tags given with an import are part of it (as /import/web and the
    // companion extension's), so "import" is the permission it needs
    caller.require(Permission::ImportAndDeleteFiles)?;
    if body.is_empty() {
        return Err(ApiError::bad_request("empty body"));
    }
    let lib = Arc::clone(&state.library);
    let bytes = body.to_vec();
    let response = blocking(move || {
        let opts = import_options(
            &lib,
            &q.tags,
            q.tag_service.as_deref(),
            q.archived,
            q.allow_deleted,
        )?;
        let result = lib.import_bytes(bytes, None, &opts)?;
        // where the browser got it, so it is known by its address
        let urls: Vec<String> = [&q.url, &q.page].into_iter().flatten().map(|u| u.trim().to_string()).filter(|u| u.starts_with("http://") || u.starts_with("https://")).collect();
        if !urls.is_empty() {
            lib.add_file_urls(FileId::new(result.id), &urls)?;
        }
        let file = lib.summary(FileId::new(result.id))?;
        Ok(UploadResponse { result, file })
    })
    .await?;
    Ok(Json(response))
}

// Tags

#[derive(Deserialize)]
pub struct AutocompleteQuery {
    pub prefix: String,
    pub service: Option<String>,
    pub limit: Option<usize>,
    /// Show siblings as their ideal tag, counted as the group.
    #[serde(default)]
    pub display: bool,
}

pub async fn autocomplete(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<AutocompleteQuery>,
) -> ApiResult<Json<Vec<AutocompleteHit>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    let (view, prefix) = (caller.view.clone(), caller.key_prefix.clone());
    let hits = blocking(move || {
        let service = lib.tag_service_for_read(q.service.as_deref())?;
        let hidden_tags = lib.hidden_tags_seen(&view, prefix.as_deref())?;
        let hidden = if hidden_tags.is_empty() { None } else { Some(lib.hidden_files_cached(&hidden_tags)?) };
        lib.autocomplete_visible(service, &q.prefix, q.limit.unwrap_or(20), q.display, &hidden_tags, hidden.as_deref())
    })
    .await?;
    Ok(Json(
        hits.into_iter()
            .map(|h| AutocompleteHit {
                tag: h.tag.to_string(),
                count: h.count,
            })
            .collect(),
    ))
}

/// One tag edit over many files.
pub async fn files_tags(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<TagsBatchBody>,
) -> ApiResult<Json<TagEditResponse>> {
    caller.require(Permission::EditFileTags)?;
    let edit = TagEdit {
        add: parse_tags(&body.add)?,
        remove: parse_tags(&body.remove)?,
    };
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let ids = visible_ids(&body.ids, hidden.as_deref());
    let actor = caller.tag_actor(body.source.as_deref());
    let (view, prefix) = (caller.view.clone(), caller.key_prefix.clone());
    let (changes, kept) = blocking(move || {
        // Files a tagging rule keeps from this caller are left alone; the
        // rest are edited and the answer says how many were skipped.
        let kept = lib.taggable(&ids, view.level, prefix.as_deref())?;
        let service = lib.tag_service_for_write(body.service.as_deref())?;
        Ok((lib.edit_tags_many_as(&kept.allowed, service, &edit, actor.as_deref())?, kept))
    })
    .await?;
    Ok(Json(TagEditResponse { changes, skipped: kept.skipped, skipped_by: kept.rules }))
}

/// Tags of a page or selection, with counts.
pub async fn files_tags_summary(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<TagsSummaryBody>,
) -> ApiResult<Json<Vec<TagCount>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let ids: Vec<FileId> = body.ids.iter().filter(|i| !crate::visibility::is_hidden(&hidden, **i)).map(|i| FileId::new(*i)).collect();
    let entries = blocking(move || {
        let service = lib.tag_service_for_read(body.service.as_deref())?;
        lib.tag_summary(service, &ids, body.limit.unwrap_or(500), body.display)
    })
    .await?;
    Ok(Json(
        entries
            .into_iter()
            .map(|e| TagCount {
                tag: e.tag.to_string(),
                count: e.count,
            })
            .collect(),
    ))
}

// Tag siblings and parents

#[derive(Deserialize)]
pub struct RulesQuery {
    /// Tag service id, key or name. Defaults to "my tags".
    pub service: Option<String>,
}

pub async fn tag_rules_get(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<RulesQuery>,
) -> ApiResult<Json<TagRules>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(
        blocking(move || {
            let service = lib.tag_service_for_write(q.service.as_deref())?;
            lib.tag_rules(service)
        })
        .await?,
    ))
}

pub async fn tag_rules_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<RulesQuery>,
    Json(body): Json<TagRulesBody>,
) -> ApiResult<Json<TagRules>> {
    caller.require(Permission::EditFileTags)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(
        blocking(move || {
            let service = lib.tag_service_for_write(q.service.as_deref())?;
            lib.set_tag_rules(service, &body)
        })
        .await?,
    ))
}

// Access keys and maintenance

pub async fn access_keys_list(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<Vec<AccessKeyInfo>>> {
    caller.require(Permission::ManageDatabase)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.access_keys()).await?))
}

pub async fn access_keys_create(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<CreateKeyBody>,
) -> ApiResult<Json<CreateKeyResponse>> {
    may_hand_out_keys(&caller)?;
    let perms: Vec<Permission> =
        if body.permissions.is_empty() || body.permissions.iter().any(|p| p == "all") {
            Permission::ALL.to_vec()
        } else {
            body.permissions
                .iter()
                .map(|p| {
                    Permission::parse(p)
                        .ok_or_else(|| ApiError::bad_request(format!("unknown permission {p:?}")))
                })
                .collect::<ApiResult<_>>()?
        };
    let lib = Arc::clone(&state.library);
    // what it may see: `sees`, or (older clients) a role's
    let sees = body.sees.clone().unwrap_or_else(|| hyrust_api_types::Sees { level: hyrust_api_types::SeesLevel::of(body.role.unwrap_or_default()), hide: Vec::new() });
    let access_key = blocking(move || {
        let key = lib.create_access_key(&body.name, &perms, sees.level.role())?;
        if !sees.hide.is_empty() {
            lib.set_access_key_sees(&key, &sees)?;
        }
        Ok(key)
    })
    .await?;
    Ok(Json(CreateKeyResponse { access_key }))
}

pub async fn access_keys_set_role(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(key): Path<String>,
    Json(body): Json<hyrust_api_types::SetRoleBody>,
) -> ApiResult<Json<Vec<AccessKeyInfo>>> {
    may_hand_out_keys(&caller)?;
    may_touch_key(&state, &caller, &key).await?;
    let lib = Arc::clone(&state.library);
    let changed = blocking(move || lib.set_access_key_role(&key, body.role)).await?;
    if !changed {
        return Err(ApiError::not_found("no key with that prefix (or the prefix is not unique)"));
    }
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.access_keys()).await?))
}

/// `PUT /access-keys/{key}/sees`: what a key may see.
pub async fn access_keys_set_sees(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(key): Path<String>,
    Json(body): Json<hyrust_api_types::SetSeesBody>,
) -> ApiResult<Json<Vec<AccessKeyInfo>>> {
    may_hand_out_keys(&caller)?;
    may_touch_key(&state, &caller, &key).await?;
    let lib = Arc::clone(&state.library);
    let changed = blocking(move || lib.set_access_key_sees(&key, &body.sees)).await?;
    if !changed {
        return Err(ApiError::not_found("no key with that prefix (or the prefix is not unique)"));
    }
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.access_keys()).await?))
}

/// `DELETE /access-keys/{key}/staff`: a key from before keys were bots,
/// which still stands as staff, becomes a bot like any other.
pub async fn access_keys_make_bot(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(key): Path<String>) -> ApiResult<Json<Vec<AccessKeyInfo>>> {
    may_hand_out_keys(&caller)?;
    may_touch_key(&state, &caller, &key).await?;
    let lib = Arc::clone(&state.library);
    if !blocking(move || lib.make_key_bot(&key)).await? {
        return Err(ApiError::not_found("no key from before with that prefix (or the prefix is not unique)"));
    }
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.access_keys()).await?))
}

pub async fn content_rules_get(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<hyrust_api_types::ContentRules>> {
    caller.require(Permission::ManageDatabase)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.content_rules()).await?))
}

pub async fn content_rules_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::ContentRules>,
) -> ApiResult<Json<hyrust_api_types::ContentRules>> {
    may_change_rules(&caller)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.set_content_rules(body)).await?))
}

pub async fn tagging_rules_get(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<hyrust_api_types::TaggingRules>> {
    caller.require(Permission::ManageDatabase)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.tagging_rules()).await?))
}

pub async fn tagging_rules_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::TaggingRules>,
) -> ApiResult<Json<hyrust_api_types::TaggingRules>> {
    may_change_rules(&caller)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.set_tagging_rules(body)).await?))
}

pub async fn source_tags_get(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<hyrust_api_types::SourceTags>> {
    caller.require(Permission::ManageDatabase)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(hyrust_api_types::SourceTags { enabled: blocking(move || lib.source_tags_on()).await? }))
}

pub async fn source_tags_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::SourceTags>,
) -> ApiResult<Json<hyrust_api_types::SourceTags>> {
    caller.require(Permission::ManageDatabase)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(hyrust_api_types::SourceTags { enabled: blocking(move || lib.set_source_tags_on(body.enabled)).await? }))
}

/// The sites whose files already here lack their `source:` tag, with counts.
pub async fn source_tags_missing(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<hyrust_api_types::SourceTagsMissing>> {
    caller.require(Permission::ManageDatabase)?;
    let sites = state.jobs.source_tags_missing().await?;
    Ok(Json(hyrust_api_types::SourceTagsMissing {
        sites: sites.into_iter().map(|(site, files)| hyrust_api_types::SourceTagSite { site, files: files as u32 }).collect(),
    }))
}

/// Tag the files already here that came from the named sites.
pub async fn source_tags_apply(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::SourceTagsApplyBody>,
) -> ApiResult<Json<hyrust_api_types::SourceTagsApplied>> {
    caller.require(Permission::ManageDatabase)?;
    caller.require(Permission::EditFileTags)?;
    let files = state.jobs.source_tags_apply(body.sites.clone()).await?;
    tracing::info!(files, sites = body.sites.len(), by = %caller.name, "source tags applied to files already in the library");
    Ok(Json(hyrust_api_types::SourceTagsApplied { files: files as u32 }))
}

/// Take model-applied tags off the files from some sites or with some tags.
pub async fn clear_ai_tags(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::ClearAiTagsBody>,
) -> ApiResult<Json<hyrust_api_types::ClearAiTagsResponse>> {
    caller.require(Permission::ManageDatabase)?;
    caller.require(Permission::EditFileTags)?;
    let lib = Arc::clone(&state.library);
    let out = blocking(move || lib.clear_ai_tags(&body.sites, &body.tags, &body.subscriptions, body.service.as_deref(), body.dry_run)).await?;
    if !body.dry_run {
        tracing::info!(files = out.files, tags = out.tags, by = %caller.name, "AI tags cleared");
    }
    Ok(Json(out))
}

/// The tagging rules that hold the caller: what it must leave untagged.
pub async fn tagging_rules_mine(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<hyrust_api_types::TaggingRules>> {
    caller.require(Permission::EditFileTags)?;
    let lib = Arc::clone(&state.library);
    let (view, prefix) = (caller.view.clone(), caller.key_prefix.clone());
    Ok(Json(hyrust_api_types::TaggingRules { rules: blocking(move || lib.tagging_rules_for(view.level, prefix.as_deref())).await? }))
}

/// Whether the caller may touch a key that acts as an account: only that
/// account itself and the owner may (an admin must not get, change or
/// end the owner's key). Keys of their own are anyone's with the
/// permission to manage them.
async fn may_touch_key(state: &SharedState, caller: &Caller, key: &str) -> Result<(), ApiError> {
    let (lib, k) = (Arc::clone(&state.library), key.to_string());
    let account = blocking(move || lib.access_key_account(&k)).await?;
    match account {
        Some(id) if caller.role != hyrust_core::Role::Owner && caller.user_id != Some(id) => Err(ApiError::forbidden("that key acts as an account: only that account and the owner may touch it")),
        _ => Ok(()),
    }
}

/// Copying or regenerating a key hands over the key itself: that needs an
/// admin or the owner, never a bot.
/// Content and tagging rules restrict what keys and accounts see and may
/// tag, so only an admin or the owner may change them: a bot key with
/// "manage database" could otherwise lift its own restrictions.
fn may_change_rules(caller: &Caller) -> Result<(), ApiError> {
    caller.require(Permission::ManageDatabase)?;
    if caller.role.at_least(hyrust_core::Role::Admin) {
        Ok(())
    } else {
        Err(ApiError::forbidden("changing the content or tagging rules needs an admin or the owner"))
    }
}

fn may_hand_out_keys(caller: &Caller) -> Result<(), ApiError> {
    caller.require(Permission::ManageDatabase)?;
    if caller.role.at_least(hyrust_core::Role::Admin) {
        Ok(())
    } else {
        Err(ApiError::forbidden("copying or regenerating a key needs an admin or the owner"))
    }
}

/// `GET /access-keys/{key}/reveal`: the whole key, to copy again.
pub async fn access_keys_reveal(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(key): Path<String>) -> ApiResult<Json<CreateKeyResponse>> {
    may_hand_out_keys(&caller)?;
    may_touch_key(&state, &caller, &key).await?;
    let lib = Arc::clone(&state.library);
    let found = blocking(move || lib.reveal_access_key(&key)).await?;
    found.map(|access_key| Json(CreateKeyResponse { access_key })).ok_or_else(|| ApiError::not_found("no key with that prefix (or the prefix is not unique)"))
}

/// `POST /access-keys/{key}/regenerate`: a new key in place of the old,
/// which stops working; shown once.
pub async fn access_keys_regenerate(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(key): Path<String>) -> ApiResult<Json<CreateKeyResponse>> {
    may_hand_out_keys(&caller)?;
    may_touch_key(&state, &caller, &key).await?;
    let lib = Arc::clone(&state.library);
    let made = blocking(move || lib.regenerate_access_key(&key)).await?;
    made.map(|access_key| Json(CreateKeyResponse { access_key })).ok_or_else(|| ApiError::not_found("no key with that prefix (or the prefix is not unique)"))
}

/// `POST /access-keys/companion`: the companion extension's key made
/// anew (the old one, if any, keeps working until revoked); shown once.
pub async fn access_keys_companion(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<CreateKeyResponse>> {
    may_hand_out_keys(&caller)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(CreateKeyResponse { access_key: blocking(move || lib.make_companion_key()).await? }))
}

/// `PUT /access-keys/{key}/permissions`: what a key may do.
pub async fn access_keys_set_permissions(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(key): Path<String>,
    Json(body): Json<SetPermissionsBody>,
) -> ApiResult<Json<Vec<AccessKeyInfo>>> {
    may_hand_out_keys(&caller)?;
    may_touch_key(&state, &caller, &key).await?;
    let lib = Arc::clone(&state.library);
    if !blocking(move || lib.set_access_key_permissions(&key, &body.permissions)).await? {
        return Err(ApiError::not_found("no key with that prefix (or the prefix is not unique)"));
    }
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.access_keys()).await?))
}

pub async fn access_keys_revoke(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(key): Path<String>,
) -> ApiResult<Json<RevokeResponse>> {
    may_hand_out_keys(&caller)?;
    may_touch_key(&state, &caller, &key).await?;
    let lib = Arc::clone(&state.library);
    let revoked = blocking(move || lib.revoke_access_key(&key)).await?;
    Ok(Json(RevokeResponse { revoked }))
}

/// Revoke the access key this request was made with: what an app does
/// when its user signs out and wants the key gone from the server too,
/// not only from the app. Any key may give itself up, whatever it is
/// allowed; the key travels in the request's own header, never in the
/// address. A session is not a key: that is `/auth/logout`.
pub async fn access_keys_revoke_own(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: axum::extract::Request) -> ApiResult<Json<RevokeResponse>> {
    if caller.key_prefix.is_none() {
        return Err(ApiError::forbidden("this is for a caller with an access key; a session signs out"));
    }
    let key = crate::auth::credential(&req).ok_or_else(|| ApiError::forbidden("no access key came with this request"))?;
    let lib = Arc::clone(&state.library);
    let revoked = blocking(move || lib.revoke_access_key(&key)).await?;
    Ok(Json(RevokeResponse { revoked }))
}

pub async fn rebuild_index(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<RebuildResponse>> {
    caller.require(Permission::ManageDatabase)?;
    let lib = Arc::clone(&state.library);
    let r = blocking(move || lib.rebuild_index()).await?;
    Ok(Json(RebuildResponse {
        events_replayed: r.events_replayed,
        tag_bitmaps: r.tag_bitmaps_written,
        deleted_tag_bitmaps: r.deleted_tag_bitmaps_written,
        file_tag_lists: r.file_tag_lists_written,
        domain_bitmaps: r.domain_bitmaps_written,
        files_indexed: r.files_indexed,
        elapsed_ms: r.elapsed_ms as u64,
    }))
}

// Background jobs

pub(crate) fn job_info(j: &hyrust_core::JobRecord) -> JobInfo {
    JobInfo::from(j)
}

impl From<hyrust_jobs::JobsError> for ApiError {
    fn from(e: hyrust_jobs::JobsError) -> Self {
        use hyrust_jobs::JobsError as E;
        match e {
            E::Library(l) => ApiError::from(l),
            E::WrongState(..) => ApiError::new(StatusCode::CONFLICT, e.to_string()),
            E::Params(_) => ApiError::bad_request(e.to_string()),
            // the route's VPN or proxy is down: nothing wrong with what was asked
            E::Route { .. } => ApiError::new(StatusCode::BAD_GATEWAY, e.to_string()),
            E::Join(_) => ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        }
    }
}

pub async fn jobs_list(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<Vec<JobInfo>>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    let jobs = blocking(move || lib.jobs()).await?;
    Ok(Json(jobs.iter().map(job_info).collect()))
}

pub async fn jobs_create(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<CreateJobBody>,
) -> ApiResult<Json<JobInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let sources: Vec<String> = match body.kind {
        hyrust_core::JobKind::Subscription => {
            return Err(ApiError::bad_request(
                "subscription checks are queued by the scheduler; create a subscription instead",
            ));
        }
        hyrust_core::JobKind::Gallery => {
            if body.params.gug.as_deref().unwrap_or("").trim().is_empty() {
                return Err(ApiError::bad_request("gallery jobs need a gug"));
            }
            if body.params.query.as_deref().unwrap_or("").trim().is_empty() {
                return Err(ApiError::bad_request("gallery jobs need a query"));
            }
            Vec::new()
        }
        hyrust_core::JobKind::ImportUrls => {
            let mut urls: Vec<String> = body
                .urls
                .iter()
                .map(|u| u.trim().to_string())
                .filter(|u| !u.is_empty())
                .collect();
            urls.dedup();
            if urls.is_empty() {
                return Err(ApiError::bad_request("no urls"));
            }
            if let Some(bad) = urls.iter().find(|u| hyrust_net::host_of(u).is_none()) {
                return Err(ApiError::bad_request(format!("not a url: {bad}")));
            }
            urls
        }
        hyrust_core::JobKind::RecoverFiles => {
            return Err(ApiError::bad_request("file recovery is started with POST /recover/missing"));
        }
        hyrust_core::JobKind::ImportPaths => {
            if body.paths.is_empty() {
                return Err(ApiError::bad_request("no paths"));
            }
            let paths = body.paths.clone();
            let files =
                blocking(move || hyrust_library::Library::collect_paths(&paths)).await?;
            if files.is_empty() {
                return Err(ApiError::bad_request("no files under those paths"));
            }
            files
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        }
    };
    let name = body
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| match body.kind {
            hyrust_core::JobKind::ImportUrls => sources
                .first()
                .and_then(|u| hyrust_net::host_of(u))
                .map(|h| format!("urls from {h}"))
                .unwrap_or_else(|| "urls".into()),
            hyrust_core::JobKind::ImportPaths => "paths".into(),
            hyrust_core::JobKind::Subscription => "subscription".into(),
            hyrust_core::JobKind::RecoverFiles => "file recovery".into(),
            hyrust_core::JobKind::Gallery => format!(
                "{}: {}",
                body.params.gug.clone().unwrap_or_default(),
                body.params.query.clone().unwrap_or_default().trim()
            ),
        });
    let rec = state
        .jobs
        .create(body.kind, &name, &body.params, sources)
        .await?;
    Ok(Json(job_info(&rec)))
}

pub async fn job_get(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<JobInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    let job = blocking(move || lib.job(id)).await?;
    Ok(Json(job_info(&job)))
}

#[derive(Deserialize)]
pub struct JobItemsQuery {
    pub offset: Option<u32>,
    pub limit: Option<usize>,
    /// Only items with this status.
    pub status: Option<hyrust_core::JobItemStatus>,
}

pub async fn job_items(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<JobItemsQuery>,
) -> ApiResult<Json<JobItemsResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    let offset = q.offset.unwrap_or(0);
    let limit = q.limit.unwrap_or(200).clamp(1, 5000);
    let (items, total) = blocking(move || {
        let job = lib.job(id)?;
        let rows = match q.status {
            None => lib.job_items(id, offset, limit)?,
            Some(st) => lib
                .job_items(id, 0, job.total as usize)?
                .into_iter()
                .filter(|(_, it)| it.status == st)
                .skip(offset as usize)
                .take(limit)
                .collect(),
        };
        Ok((rows, job.total))
    })
    .await?;
    Ok(Json(JobItemsResponse {
        items: items
            .into_iter()
            .map(|(index, it)| JobItemInfo {
                index,
                source: it.source,
                status: it.status,
                note: it.note,
                file_id: it.file_id,
                attempts: it.attempts,
                updated_ms: it.updated_ms,
            })
            .collect(),
        total,
    }))
}

#[derive(Deserialize)]
pub struct JobLogQuery {
    pub after: Option<u32>,
    pub limit: Option<usize>,
}

pub async fn job_log(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<JobLogQuery>,
) -> ApiResult<Json<Vec<JobLogLineInfo>>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    let after = q.after.unwrap_or(0);
    let limit = q.limit.unwrap_or(500).clamp(1, 5000);
    let lines = blocking(move || {
        lib.job(id)?;
        lib.job_log(id, after, limit)
    })
    .await?;
    Ok(Json(
        lines
            .into_iter()
            .map(|(seq, l)| JobLogLineInfo {
                seq,
                time_ms: l.time_ms,
                level: l.level,
                text: l.text,
            })
            .collect(),
    ))
}

pub async fn job_pause(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<JobInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    Ok(Json(job_info(&state.jobs.pause(id).await?)))
}

pub async fn job_resume(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<JobInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    Ok(Json(job_info(&state.jobs.resume(id).await?)))
}

pub async fn job_cancel(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<JobInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    Ok(Json(job_info(&state.jobs.cancel(id).await?)))
}

pub async fn job_delete(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<DeletedResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    Ok(Json(DeletedResponse {
        deleted: state.jobs.delete(id).await?,
    }))
}

// Downloader definitions

fn downloaders_info(set: &hyrust_downloader::DownloaderSet) -> DownloadersInfo {
    let s = set.summary();
    DownloadersInfo {
        url_classes: s.url_classes as u32,
        parsers: s.parsers as u32,
        gugs: s
            .gugs
            .into_iter()
            .map(|g| GugInfo {
                key: g.key,
                name: g.name,
                initial_search_text: g.initial_search_text,
                example_search_text: g.example_search_text,
                example_url: g.example_url,
                functional: g.functional,
            })
            .collect(),
    }
}

pub async fn downloaders(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<DownloadersInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let set = state
        .jobs
        .downloaders()
        .read()
        .expect("downloader lock poisoned");
    Ok(Json(downloaders_info(&set)))
}

/// Import Hydrus downloader objects (JSON text) and keep them for future
/// starts.
pub async fn downloaders_import(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<ImportDownloadersBody>,
) -> ApiResult<Json<ImportDownloadersResponse>> {
    caller.require(Permission::ManageDatabase)?;
    let value: serde_json::Value = serde_json::from_str(&body.json)
        .map_err(|e| ApiError::bad_request(format!("not json: {e}")))?;
    // Validate on a copy before touching the live set or the store.
    let imported = {
        let mut trial = state
            .jobs
            .downloaders()
            .read()
            .expect("downloader lock poisoned")
            .clone();
        trial
            .import_hydrus_json(&value)
            .map_err(|e| ApiError::bad_request(e.to_string()))?
    };
    let lib = Arc::clone(&state.library);
    let json = body.json.clone();
    blocking(move || lib.add_downloader_import(&json)).await?;
    let info = {
        let mut set = state
            .jobs
            .downloaders()
            .write()
            .expect("downloader lock poisoned");
        set.import_hydrus_json(&value)
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        downloaders_info(&set)
    };
    Ok(Json(ImportDownloadersResponse {
        imported: imported as u32,
        downloaders: info,
    }))
}

// Subscriptions

pub async fn subscriptions_list(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<Vec<SubscriptionInfo>>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.subscriptions()).await?))
}

pub async fn subscriptions_create(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<SubscriptionBody>,
) -> ApiResult<Json<SubscriptionInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    {
        let set = state
            .jobs
            .downloaders()
            .read()
            .expect("downloader lock poisoned");
        if set.gug_by_name(body.gug.trim()).is_none() {
            return Err(ApiError::bad_request(format!(
                "no gallery url generator named {:?}",
                body.gug.trim()
            )));
        }
    }
    let lib = Arc::clone(&state.library);
    let info = blocking(move || lib.create_subscription(&body)).await?;
    state.jobs.wake();
    Ok(Json(info))
}

pub async fn subscription_get(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<SubscriptionInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.subscription(id)).await?))
}

pub async fn subscription_update(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Json(body): Json<SubscriptionBody>,
) -> ApiResult<Json<SubscriptionInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    {
        let set = state
            .jobs
            .downloaders()
            .read()
            .expect("downloader lock poisoned");
        if set.gug_by_name(body.gug.trim()).is_none() {
            return Err(ApiError::bad_request(format!(
                "no gallery url generator named {:?}",
                body.gug.trim()
            )));
        }
    }
    let lib = Arc::clone(&state.library);
    let info = blocking(move || lib.update_subscription(id, &body)).await?;
    state.jobs.wake();
    Ok(Json(info))
}

pub async fn subscription_delete(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<DeletedResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(DeletedResponse {
        deleted: blocking(move || lib.delete_subscription(id)).await?,
    }))
}

#[derive(Deserialize)]
pub struct RunQuery {
    /// Check only this query (its index), reviving it if dead.
    pub query: Option<u32>,
}

pub async fn subscription_run(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<RunQuery>,
) -> ApiResult<Json<SubscriptionInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    Ok(Json(state.jobs.run_subscription_now(id, q.query).await?))
}

#[derive(Deserialize)]
pub struct ClearFailuresQuery {
    /// The one failed check to clear, by when it started; none: all.
    pub started_ms: Option<u64>,
}

/// Clear failed checks from "needs attention".
pub async fn subscription_clear_failures(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<ClearFailuresQuery>,
) -> ApiResult<Json<SubscriptionInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.clear_subscription_failures(id, q.started_ms)).await?))
}

pub async fn subscription_pause(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<SubscriptionInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    let info = blocking(move || lib.set_subscription_paused(id, true)).await?;
    // its running check pauses on the scheduler's next pass
    state.jobs.wake();
    Ok(Json(info))
}

pub async fn subscription_resume(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<SubscriptionInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    let info = blocking(move || lib.set_subscription_paused(id, false)).await?;
    state.jobs.wake();
    Ok(Json(info))
}

/// The subscriptions "pause all" paused that are still paused.
pub async fn subscriptions_paused_together(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<serde_json::Value>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    let ids = blocking(move || lib.subscriptions_paused_together()).await?;
    Ok(Json(serde_json::json!({ "ids": ids })))
}

/// Pause every running subscription, remembering which they were.
pub async fn subscriptions_pause_all(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<serde_json::Value>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    let ids = blocking(move || lib.pause_all_subscriptions()).await?;
    state.jobs.wake();
    Ok(Json(serde_json::json!({ "ids": ids })))
}

/// Resume those "pause all" paused, leaving alone any changed by hand since.
pub async fn subscriptions_resume_all(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<serde_json::Value>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    let resumed = blocking(move || lib.resume_all_subscriptions()).await?;
    state.jobs.wake();
    Ok(Json(serde_json::json!({ "resumed": resumed })))
}

// Activity

#[derive(Deserialize)]
pub struct ActivityQuery {
    pub days: Option<u32>,
}

pub async fn activity(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<ActivityQuery>,
) -> ApiResult<Json<LibraryActivity>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    let days = q.days.unwrap_or(365);
    // games and stories count as the caller may see them
    let hidden = crate::nexus::hidden(&state, &caller).await?;
    Ok(Json(blocking(move || lib.activity(days).and_then(|a| lib.with_content(a, &hidden))).await?))
}

// Events: every change the library commits, as server-sent events. The
// browser's EventSource cannot set headers, so the key goes in the query
// string. A client that falls too far behind gets a `resync` event and
// should refetch what it shows.

pub async fn events(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<
    axum::response::sse::Sse<
        impl futures_util::Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>>,
    >,
> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    Ok(event_stream(state, caller, EventView::All))
}

/// Which events a stream carries.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventView {
    /// Everything (the management app).
    All,
    /// A booru's view: only which visible files were added, changed or
    /// purged; changes that can alter what a visitor sees as a whole (content
    /// rules, tag siblings and parents, a rebuilt index, accounts) become a
    /// bare `resync`, and nothing else (pages, jobs, notices, ...) is sent.
    Booru,
}

pub(crate) fn event_stream(
    state: SharedState,
    caller: Caller,
    view: EventView,
) -> axum::response::sse::Sse<impl futures_util::Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>>> {
    use axum::response::sse::{Event, KeepAlive, Sse};
    let rx = state.library.subscribe();
    let hello = Event::default()
        .event("hello")
        .data(format!("{{\"seq\":{}}}", state.library.event_seq()));
    let lib = Arc::clone(&state.library);
    let (sees, prefix) = (caller.view.clone(), caller.key_prefix.clone());
    let can_notices = caller.permissions.contains(&Permission::ManagePopups);
    let guard = crate::metrics::StreamGuard::new(Arc::clone(&state.metrics));
    let live = futures_util::stream::unfold((rx, lib, sees, prefix, guard), move |(mut rx, lib, sees, prefix, guard)| async move {
        loop {
            match rx.recv().await {
                Ok(mut ev) => {
                    if !can_notices && matches!(ev.change, Change::Notice { .. } | Change::NoticesChanged) {
                        continue;
                    }
                    if view == EventView::Booru {
                        match &ev.change {
                            Change::FilesAdded { .. } | Change::FilesChanged { .. } | Change::FilesPurged { .. } => {}
                            // games and stories are posts too: what changed is read again
                            Change::ContentRulesChanged
                            | Change::TagRulesChanged { .. }
                            | Change::IndexRebuilt
                            | Change::AccountsChanged
                            | Change::GamesChanged { .. }
                            | Change::StoriesChanged { .. } => {
                                return Some((Ok(Event::default().event("resync").data("{}")), (rx, lib, sees, prefix, guard)));
                            }
                            _ => continue,
                        }
                    }
                    // Files this caller must not see are cut from the event;
                    // an event left with nothing is not sent at all.
                    let ids = match &ev.change {
                        Change::FilesAdded { ids } | Change::FilesChanged { ids, .. } | Change::FilesPurged { ids } => Some(ids.clone()),
                        _ => None,
                    };
                    if let Some(ids) = ids {
                        let l = Arc::clone(&lib);
                        let p = prefix.clone();
                        let v = sees.clone();
                        let visible = tokio::task::spawn_blocking(move || l.visible_subset_seen(&ids, &v, p.as_deref()))
                            .await
                            .map_err(|e| e.to_string())
                            .and_then(|r| r.map_err(|e| e.to_string()));
                        let visible = match visible {
                            Ok(v) => v,
                            Err(e) => {
                                tracing::warn!(error = %e, "event visibility check failed; event dropped");
                                continue;
                            }
                        };
                        if visible.is_empty() {
                            continue;
                        }
                        match &mut ev.change {
                            Change::FilesAdded { ids } | Change::FilesChanged { ids, .. } | Change::FilesPurged { ids } => *ids = visible,
                            _ => {}
                        }
                    }
                    let name = match &ev.change {
                        Change::FilesAdded { .. } => "files_added",
                        Change::FilesChanged { .. } => "files_changed",
                        Change::FilesPurged { .. } => "files_purged",
                        Change::PageChanged { .. } => "page_changed",
                        Change::PageDeleted { .. } => "page_deleted",
                        Change::JobChanged { .. } => "job_changed",
                        Change::SubscriptionChanged { .. } => "subscription_changed",
                        Change::NetworkChanged => "network_changed",
                        Change::ImportsChanged => "imports_changed",
                        Change::ContentRulesChanged => "content_rules_changed",
                        Change::AccountsChanged => "accounts_changed",
                        Change::RequestsChanged => "requests_changed",
                        Change::ReportsChanged => "reports_changed",
                        Change::AuditChanged => "audit_changed",
                        Change::DuplicatesChanged => "duplicates_changed",
            Change::TagRulesChanged { .. } => "tag_rules_changed",
                        Change::IndexRebuilt => "index_rebuilt",
                        Change::Notice { .. } => "notice",
                        Change::NoticesChanged => "notices_changed",
                        Change::GamesChanged { .. } => "games_changed",
                        Change::NexusTasksChanged => "nexus_tasks_changed",
                        Change::StoriesChanged { .. } => "stories_changed",
                    };
                    let data = serde_json::to_string(&ev).unwrap_or_else(|_| "{}".into());
                    return Some((Ok(Event::default().event(name).id(ev.seq.to_string()).data(data)), (rx, lib, sees, prefix, guard)));
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    return Some((
                        Ok(Event::default().event("resync").data(format!("{{\"missed\":{n}}}"))),
                        (rx, lib, sees, prefix, guard),
                    ));
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    let stream = futures_util::StreamExt::chain(futures_util::stream::once(async { Ok(hello) }), live);
    Sse::new(stream).keep_alive(KeepAlive::default())
}

// Pages

#[derive(Deserialize)]
pub struct ClientQuery {
    /// Who is writing; echoed in the change event so that client can skip it.
    pub client: Option<String>,
}

pub async fn pages_list(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<Vec<PageInfo>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.pages()).await?))
}

pub async fn page_get(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> ApiResult<Json<PageInfo>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.page(&id)).await?))
}

pub async fn page_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
    Query(q): Query<ClientQuery>,
    Json(body): Json<PageBody>,
) -> ApiResult<Json<PageInfo>> {
    caller.require(Permission::ManagePages)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(
        blocking(move || lib.put_page(&id, &body, q.client.as_deref())).await?,
    ))
}

pub async fn page_delete(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
    Query(q): Query<ClientQuery>,
) -> ApiResult<Json<DeletedResponse>> {
    caller.require(Permission::ManagePages)?;
    let lib = Arc::clone(&state.library);
    let deleted = blocking(move || lib.delete_page(&id, q.client.as_deref())).await?;
    Ok(Json(DeletedResponse { deleted }))
}

#[derive(Deserialize)]
pub struct PageFilesQuery {
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

pub async fn page_files(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
    Query(q): Query<PageFilesQuery>,
) -> ApiResult<Json<PageFilesResponse>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let (offset, limit) = (q.offset.unwrap_or(0), q.limit.unwrap_or(256));
    Ok(Json(
        blocking(move || lib.page_files(&id, offset, limit, hidden.as_deref())).await?,
    ))
}

// Arranging

pub async fn files_arrange(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<ArrangeBody>,
) -> ApiResult<Json<ArrangeResponse>> {
    caller.require(Permission::EditFileTimes)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    if crate::visibility::is_hidden(&hidden, body.anchor) {
        return Err(ApiError::not_found(format!("no file {}", body.anchor)));
    }
    let lib = Arc::clone(&state.library);
    let ids = visible_ids(&body.ids, hidden.as_deref());
    let changed = blocking(move || lib.arrange_files(&ids, FileId::new(body.anchor), body.place)).await?;
    Ok(Json(ArrangeResponse {
        times: changed
            .into_iter()
            .map(|(id, import_time_ms)| FileTime {
                id: id.raw(),
                import_time_ms,
            })
            .collect(),
    }))
}

// Network: routes, cookies, headers and the challenge solver. Stored in the
// library; every change is re-applied to the daemon's fetcher at once.

fn masked(mut c: DomainCookie) -> DomainCookie {
    let n = c.value.chars().count();
    c.value = if n <= 4 {
        "•".repeat(n)
    } else {
        format!("{}…{}", c.value.chars().take(2).collect::<String>(), "•".repeat(6))
    };
    c
}

pub(crate) async fn reapply_network(state: &SharedState) -> ApiResult<()> {
    let lib = Arc::clone(&state.library);
    let (settings, cookies) = blocking(move || Ok((lib.network_settings()?, lib.cookies()?))).await?;
    state
        .jobs
        .fetcher()
        .apply(&settings, &cookies)
        .map_err(|e| ApiError::bad_request(e.to_string()))
}

pub async fn network_get(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<NetworkInfo>> {
    caller.require(Permission::ManageCookiesAndHeaders)?;
    let lib = Arc::clone(&state.library);
    let (settings, cookies) = blocking(move || Ok((lib.network_settings()?, lib.cookies()?))).await?;
    let cfg = state.jobs.fetcher().config();
    let mut solved_hosts: Vec<SolvedHost> = state
        .jobs
        .fetcher()
        .solved_hosts()
        .into_iter()
        .map(|(host, age_secs)| SolvedHost { host, age_secs })
        .collect();
    solved_hosts.sort_by(|a, b| a.host.cmp(&b.host));
    Ok(Json(NetworkInfo {
        settings,
        cookies: cookies.into_iter().map(masked).collect(),
        config_proxy: cfg.proxy.clone().filter(|p| !p.trim().is_empty()),
        user_agent: cfg.user_agent.clone(),
        solved_hosts,
        builtin_limits: hyrust_net::builtin_limits(),
        default_limit: DomainLimit {
            domain: String::new(),
            min_delay_ms: cfg.per_domain_min_delay_ms,
            concurrency: cfg.per_domain_concurrency as u32,
            bytes_per_day: Some(cfg.per_domain_bytes_per_day),
            requests_per_5min: Some(cfg.per_domain_requests_per_5min),
            requests_per_hour: Some(cfg.per_domain_requests_per_hour),
            requests_per_day: Some(cfg.per_domain_requests_per_day),
        },
        global_bytes_per_day: cfg.global_bytes_per_day,
        subscription_requests_per_day: cfg.subscription_requests_per_day,
        subscription_bytes_per_day: cfg.subscription_bytes_per_day,
        usage: state.jobs.fetcher().bandwidth_usage(),
    }))
}

pub async fn network_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<NetworkSettings>,
) -> ApiResult<Json<NetworkSettings>> {
    caller.require(Permission::ManageCookiesAndHeaders)?;
    let lib = Arc::clone(&state.library);
    let settings = blocking(move || lib.set_network_settings(body)).await?;
    reapply_network(&state).await?;
    Ok(Json(settings))
}

/// Add cookies, from the interface or the companion extension. Values are
/// never returned; the answer is the masked listing.
pub async fn cookies_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<CookiesBody>,
) -> ApiResult<Json<Vec<DomainCookie>>> {
    caller.require(Permission::ManageCookiesAndHeaders)?;
    if body.cookies.is_empty() && !body.replace_domains {
        return Err(ApiError::bad_request("no cookies given"));
    }
    let lib = Arc::clone(&state.library);
    let all = blocking(move || lib.put_cookies(&body.cookies, body.replace_domains)).await?;
    reapply_network(&state).await?;
    Ok(Json(all.into_iter().map(masked).collect()))
}

#[derive(Deserialize)]
pub struct CookieDeleteQuery {
    pub name: Option<String>,
}

pub async fn cookies_delete(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(domain): Path<String>,
    Query(q): Query<CookieDeleteQuery>,
) -> ApiResult<Json<AffectedResponse>> {
    caller.require(Permission::ManageCookiesAndHeaders)?;
    let lib = Arc::clone(&state.library);
    let removed = blocking(move || lib.delete_cookies(&domain, q.name.as_deref())).await?;
    if removed > 0 {
        reapply_network(&state).await?;
    }
    Ok(Json(AffectedResponse { affected: removed as u64 }))
}

/// What the world sees from a route: ask a geolocation service through it.
/// `base` tests the base client (direct or the `hyrust.toml` proxy).
pub async fn route_test(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
) -> ApiResult<Json<RouteTest>> {
    caller.require(Permission::ManageCookiesAndHeaders)?;
    let fetcher = Arc::clone(state.jobs.fetcher());
    let started = std::time::Instant::now();
    let res = fetcher.whereami(if name == "base" { None } else { Some(&name) }).await;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let mut out = RouteTest { route: name.clone(), elapsed_ms, ..Default::default() };
    match res {
        Ok(exit) => {
            out.ok = true;
            out.ip = Some(exit.ip);
            out.country = Some(exit.country);
            out.city = Some(exit.city);
            // Say so when the exit is not where the route must be.
            if name != "base" {
                let lib = Arc::clone(&state.library);
                let settings = blocking(move || lib.network_settings()).await?;
                if let Some(r) = settings.routes.iter().find(|r| r.name.eq_ignore_ascii_case(&name))
                    && !r.expect_country.trim().is_empty()
                    && !out.country.as_deref().unwrap_or("").eq_ignore_ascii_case(r.expect_country.trim())
                {
                    out.ok = false;
                    out.error = Some(format!(
                        "exits in {}, expected {}",
                        out.country.as_deref().unwrap_or("?"),
                        r.expect_country.trim().to_ascii_uppercase()
                    ));
                }
            }
        }
        Err(e) => out.error = Some(e.to_string()),
    }
    Ok(Json(out))
}

/// FlareSolverr answers its root with its version when it is up.
pub async fn solver_test(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<SolverTest>> {
    caller.require(Permission::ManageCookiesAndHeaders)?;
    let lib = Arc::clone(&state.library);
    let settings = blocking(move || lib.network_settings()).await?;
    let base = settings.flaresolverr_url.trim().trim_end_matches('/').to_string();
    if base.is_empty() {
        return Ok(Json(SolverTest { error: Some("no FlareSolverr url is set".into()), ..Default::default() }));
    }
    let started = std::time::Instant::now();
    let res = state.jobs.fetcher().get_base(&format!("{base}/")).await;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let mut out = SolverTest { elapsed_ms, ..Default::default() };
    match res {
        Ok(f) => match serde_json::from_slice::<serde_json::Value>(&f.bytes) {
            Ok(v) => {
                out.ok = true;
                out.version = v["version"].as_str().map(str::to_string);
            }
            Err(e) => out.error = Some(format!("unexpected answer: {e}")),
        },
        Err(e) => out.error = Some(e.to_string()),
    }
    Ok(Json(out))
}

// ---- fingerprint maps (see hyrust_library::fingerprints) ----

/// Every fingerprint map, newest first.
pub async fn fingerprints_list(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<FingerprintInfo>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.fingerprint_maps()).await?))
}

/// Make a map from a search (replacing one of the same name). Building
/// one writes to the library, so it takes the import permission.
pub async fn fingerprints_create(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<FingerprintBody>,
) -> ApiResult<Json<FingerprintInfo>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.fingerprint_create(&body, hidden.as_deref())).await?))
}

/// A map by its number or its name.
async fn fingerprint_id(state: &SharedState, key: String) -> ApiResult<u64> {
    let lib = Arc::clone(&state.library);
    Ok(blocking(move || lib.fingerprint_find(&key)).await?)
}

pub async fn fingerprint_get(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(key): Path<String>) -> ApiResult<Json<FingerprintInfo>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let id = fingerprint_id(&state, key).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.fingerprint_map(id)).await?))
}

pub async fn fingerprint_delete(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(key): Path<String>) -> ApiResult<StatusCode> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let id = fingerprint_id(&state, key).await?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.fingerprint_delete(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
pub struct FingerprintNextQuery {
    pub limit: Option<usize>,
}

/// The pictures to do next; asking moves the map on when a pass is done.
pub async fn fingerprint_next(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(key): Path<String>,
    Query(q): Query<FingerprintNextQuery>,
) -> ApiResult<Json<FingerprintNext>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    caller.require(Permission::ImportAndDeleteFiles)?;
    let id = fingerprint_id(&state, key).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.fingerprint_next(id, q.limit.unwrap_or(32))).await?))
}

pub async fn fingerprint_scores(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(key): Path<String>,
    Json(body): Json<FingerprintScores>,
) -> ApiResult<Json<FingerprintInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let id = fingerprint_id(&state, key).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.fingerprint_scores(id, &body)).await?))
}

#[derive(Deserialize)]
pub struct FingerprintDetailQuery {
    pub tokens: u32,
    pub width: u32,
}

/// One picture's detailed vector, as little-endian 16-bit floats.
pub async fn fingerprint_detail(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path((key, file)): Path<(String, u32)>,
    Query(q): Query<FingerprintDetailQuery>,
    body: axum::body::Bytes,
) -> ApiResult<Json<FingerprintInfo>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let id = fingerprint_id(&state, key).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.fingerprint_detail(id, file, q.tokens, q.width, &body)).await?))
}

pub async fn fingerprint_tags(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(key): Path<String>) -> ApiResult<Json<Vec<FingerprintTag>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let id = fingerprint_id(&state, key).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.fingerprint_tags(id)).await?))
}

#[derive(Deserialize)]
pub struct FingerprintEmbedQuery {
    /// Tags, comma separated: their fingerprints are averaged.
    pub tags: String,
    #[serde(default = "tier_all")]
    pub tier: String,
    /// `pooled` (the small vector) or `detailed`.
    #[serde(default = "kind_pooled")]
    pub kind: String,
    /// Give each token its members' average length (see the library).
    #[serde(default)]
    pub rescale: bool,
}

fn tier_all() -> String {
    "all".into()
}

fn kind_pooled() -> String {
    "pooled".into()
}

/// Some tags' fingerprint at a tier: the 16-bit floats, with the shape in
/// `x-shape` and which tensors were used and which tags were not in the
/// map in `x-used` and `x-missing` (percent-encoded, comma separated).
pub async fn fingerprint_embed(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(key): Path<String>,
    Query(q): Query<FingerprintEmbedQuery>,
) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let detailed = match q.kind.as_str() {
        "pooled" => false,
        "detailed" => true,
        other => return Err(ApiError::bad_request(format!("no kind {other:?}: pooled or detailed"))),
    };
    let id = fingerprint_id(&state, key).await?;
    let tags: Vec<String> = q.tags.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
    let lib = Arc::clone(&state.library);
    let e = blocking(move || lib.fingerprint_embed(id, &tags, &q.tier, detailed, q.rescale)).await?;
    embed_response(e)
}

/// An averaged fingerprint as raw 16-bit floats, described in headers.
fn embed_response(e: hyrust_library::fingerprints::Embed) -> ApiResult<Response> {
    let list = |v: &[String]| v.iter().map(|s| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>()).collect::<Vec<_>>().join(",");
    let shape = e.shape.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    let mut res = (StatusCode::OK, [(header::CONTENT_TYPE, "application/octet-stream")], e.data).into_response();
    let h = res.headers_mut();
    for (name, value) in [("x-shape", shape), ("x-dtype", "F16".to_string()), ("x-used", list(&e.used)), ("x-missing", list(&e.missing))] {
        if let Ok(v) = axum::http::HeaderValue::from_str(&value) {
            h.insert(name, v);
        }
    }
    Ok(res)
}

/// The encoder's detailed vectors of a blank picture, from the builder.
pub async fn fingerprint_uncond_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(key): Path<String>,
    Query(q): Query<FingerprintDetailQuery>,
    body: axum::body::Bytes,
) -> ApiResult<StatusCode> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let id = fingerprint_id(&state, key).await?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.fingerprint_uncond_put(id, q.tokens, q.width, &body)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The negative side for a map's fingerprints, as `embed` gives them.
pub async fn fingerprint_uncond(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(key): Path<String>,
    Query(q): Query<FingerprintFileQuery>,
) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let detailed = match q.kind.as_str() {
        "pooled" => false,
        "detailed" => true,
        other => return Err(ApiError::bad_request(format!("no kind {other:?}: pooled or detailed"))),
    };
    let id = fingerprint_id(&state, key).await?;
    let lib = Arc::clone(&state.library);
    let e = blocking(move || lib.fingerprint_uncond(id, detailed)).await?;
    embed_response(e)
}

#[derive(Deserialize)]
pub struct FingerprintFileQuery {
    #[serde(default = "kind_pooled")]
    pub kind: String,
}

/// A map's finished `pooled` or `detailed` safetensors file.
pub async fn fingerprint_download(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(key): Path<String>,
    Query(q): Query<FingerprintFileQuery>,
    req: Request,
) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let id = fingerprint_id(&state, key).await?;
    let lib = Arc::clone(&state.library);
    let path = blocking(move || lib.fingerprint_file(id, &q.kind)).await?;
    let mut res = ServeFile::new(path)
        .oneshot(req)
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/octet-stream"));
    Ok(res)
}
