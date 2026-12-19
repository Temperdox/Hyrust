//! What accounts keep for themselves on the booru (see
//! `hyrust_library::social`), beside the Hybooru-compatible routes:
//!
//! * `GET /api/me` who is asking, their profile, and the posts they have
//!   favourited and voted on (ids), so a front end marks posts without
//!   asking about each
//! * `PATCH /api/me/profile` change the text about oneself, the blacklist
//!   and the followed searches; `PUT`/`DELETE /api/me/avatar` (the picture's
//!   bytes as the body)
//! * `GET /api/users/{id}` someone's public face: name, role, text, public
//!   collections; `GET /api/users/{id}/avatar`
//! * `PUT`/`DELETE /api/post/{id}/favourite`, `PUT /api/post/{id}/vote`
//!   (`{"vote": 1 | -1 | 0}`, answers `{up, down}`)
//! * `GET`/`POST /api/collections`, `GET`/`PATCH`/`DELETE
//!   /api/collections/{id}`, `POST /api/collections/{id}/files`
//!   (`{"add": [ids], "remove": [ids]}`)
//! * `GET`/`POST /api/requests`, `POST /api/requests/{id}/decide`,
//!   `DELETE /api/requests/{id}`: requests that the library subscribe to
//!   something. `GET ?all=true` lists everyone's, for those who decide.
//!
//! Any signed-in account keeps a profile, favourites and private
//! collections. What others see or act on (votes, public collections,
//! requests) needs an approved account: user or above. Nothing shows a
//! caller a file the content rules hide from them.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Extension, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::Query;
use hyrust_api_types::{AuditEntry, NewReport, ReportUser, ReportedPost, ResolveReportsBody, CollectionBody, CollectionInfo, NewSubRequest, ProfilePatch, SubRequestDecision, SubRequestInfo, UserProfile};
use hyrust_core::{Permission, Role};
use hyrust_library::Library;
use roaring::RoaringBitmap;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiError, ApiResult, Caller, SharedState, blocking};

pub fn router() -> axum::Router<SharedState> {
    use axum::routing::{get, post, put};
    axum::Router::new()
        .route("/api/me", get(me))
        .route("/api/me/profile", axum::routing::patch(set_profile))
        .route("/api/me/avatar", put(set_avatar).delete(delete_avatar))
        .route("/api/users/{id}", get(user))
        .route("/api/users/{id}/avatar", get(avatar))
        .route("/api/post/{id}/favourite", put(favourite).delete(unfavourite))
        .route("/api/post/{id}/vote", put(vote))
        .route("/api/me/views", post(views))
        .route("/api/me/name", put(set_name))
        .route("/api/collections", get(collections).post(create_collection))
        .route("/api/collections/{id}", get(collection).patch(update_collection).delete(delete_collection))
        .route("/api/collections/{id}/files", post(collection_files))
        .route("/api/requests", get(requests).post(create_request))
        .route("/api/requests/{id}", axum::routing::delete(delete_request))
        .route("/api/requests/{id}/decide", post(decide_request))
        .route("/api/post/{id}/report", put(report).delete(withdraw_report))
        .route("/api/reports", get(report_users))
        .route("/api/reports/{user}", get(reported_posts))
        .route("/api/reports/{user}/resolve", post(resolve_reports))
        .route("/api/audit", get(audit))
        .route("/api/audit/{id}/undo", post(undo_audit))
        // presence and direct messages: an experiment
        .route("/api/access", get(crate::access::get).put(crate::access::put))
        .route("/api/presence", get(crate::presence::list))
        .route("/api/me/presence", put(crate::presence::set))
        .route("/api/messages", get(crate::presence::conversations))
        .route("/api/messages/{user}", get(crate::presence::thread).post(crate::presence::send))
        // friends, and the game library as others see it
        .merge(crate::friends::router())
}

/// Whose favourites, votes, picture and the rest these are: the caller's
/// account, or, at a Hyrust that takes no sign-in, the one person there is
/// (kept under `LOCAL_USER`). Keys and guests keep nothing.
pub(crate) fn keeper(c: &Caller) -> Option<u32> {
    c.user_id.or(c.local.then_some(hyrust_library::social::LOCAL_USER))
}

/// The account behind this caller: keys and guests have none.
fn signed_in(c: &Caller) -> Result<u32, ApiError> {
    keeper(c).ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "sign in with an account for this"))
}

/// An account that has been let in: user or above.
fn approved(c: &Caller) -> Result<u32, ApiError> {
    let id = signed_in(c)?;
    if !c.role.at_least(Role::User) {
        return Err(ApiError::forbidden("your account is waiting to be approved; this opens up once it is"));
    }
    Ok(id)
}

/// The posts this caller may see: my files, less what the content rules
/// hide from them.
pub(crate) fn visible(lib: &Library, hidden: Option<&RoaringBitmap>) -> hyrust_library::Result<RoaringBitmap> {
    let mut all = lib.search_bitmap(&["system:everything".to_string()], None, None)?;
    // the games and stories are posts too
    all |= lib.booru_item_posts()?;
    if let Some(h) = hidden {
        all -= h;
    }
    Ok(all)
}

async fn me(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Value>> {
    let Some(id) = keeper(&caller) else {
        return Ok(Json(json!({ "user": null })));
    };
    let local = caller.local;
    let lib = Arc::clone(&state.library);
    let actor = crate::accounts::actor(&caller);
    let (name, role) = (caller.name.clone(), caller.role);
    let out = blocking(move || {
        let name = if local { lib.local_name()? } else { name };
        let votes = lib.votes(id)?;
        let may_decide = lib.may_decide_requests(&actor)?;
        let may_review = lib.may_review_reports(&actor)?;
        Ok(json!({
            "may_review_reports": may_review,
            "reported": lib.my_reports(id)?,
            "user": { "id": id, "name": name, "role": role, "local": local },
            "profile": lib.profile(id)?,
            "favourites": lib.favourites(id)?.iter().collect::<Vec<u32>>(),
            "up": votes.up.iter().collect::<Vec<u32>>(),
            "down": votes.down.iter().collect::<Vec<u32>>(),
            "approved": role.at_least(Role::User),
            "has_recovery_code": lib.has_recovery_code(id)?,
            "may_decide_requests": may_decide,
        }))
    })
    .await?;
    Ok(Json(out))
}

async fn set_profile(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(patch): Json<ProfilePatch>,
) -> ApiResult<Json<UserProfile>> {
    let id = signed_in(&caller)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.set_profile(id, patch)).await?))
}

#[derive(Deserialize)]
struct NameBody {
    name: String,
}

/// The local person's name on the booru. An account's name is the one it
/// signs in with, and is not changed here.
async fn set_name(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<NameBody>) -> ApiResult<Json<Value>> {
    if !caller.local {
        return Err(ApiError::forbidden("an account's name is the one it signs in with; only a Hyrust without sign-in names its person here"));
    }
    let lib = Arc::clone(&state.library);
    let name = blocking(move || lib.set_local_name(&body.name)).await?;
    Ok(Json(json!({ "name": name })))
}

async fn set_avatar(State(state): State<SharedState>, Extension(caller): Extension<Caller>, body: Bytes) -> ApiResult<Json<Value>> {
    let id = signed_in(&caller)?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.set_avatar(id, Some(&body))).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_avatar(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Value>> {
    let id = signed_in(&caller)?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.set_avatar(id, None)).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn avatar(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u32>) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    let Some((mime, bytes)) = blocking(move || lib.avatar(id)).await? else {
        return Err(ApiError::not_found("no avatar"));
    };
    let mut res = bytes.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    // An upload is only ever shown as the picture its bytes say it is.
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; sandbox"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(res)
}

/// A collection as a front end lists it: how many of its files this
/// caller may see, and the first of them as a cover.
fn collection_json(lib: &Library, c: &CollectionInfo, visible: &RoaringBitmap, with_files: bool) -> hyrust_library::Result<Value> {
    let files: Vec<u32> = c.files.iter().copied().filter(|f| visible.contains(*f)).collect();
    let cover = match files.first() {
        // a game or a story can be the first as well as a file
        Some(f) => crate::hybooru::posts_json(lib, &[*f])?.into_iter().next(),
        None => None,
    };
    let mut out = json!({
        "id": c.id,
        "owner": c.owner,
        "owner_name": c.owner_name,
        "name": c.name,
        "description": c.description,
        "public": c.public,
        "created_ms": c.created_ms,
        "updated_ms": c.updated_ms,
        "count": files.len(),
        "cover": cover,
    });
    if with_files {
        out["files"] = json!(files);
    }
    Ok(out)
}

async fn user(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u32>) -> ApiResult<Json<Value>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden_booru(&state, &caller).await?;
    let viewer = keeper(&caller);
    let local = caller.local;
    let lib = Arc::clone(&state.library);
    let out = blocking(move || {
        // (name, role, since when): an account's, or the local person's
        let who = match lib.user_info(id)? {
            Some(u) => (u.name, u.role, u.created_ms),
            None if local && id == hyrust_library::social::LOCAL_USER => (lib.local_name()?, Role::Owner, 0),
            None => return Ok(None),
        };
        let profile = lib.profile(id)?;
        let seen = visible(&lib, hidden.as_deref())?;
        let mut collections = Vec::new();
        for c in lib.collections(viewer, Some(id))? {
            collections.push(collection_json(&lib, &c, &seen, false)?);
        }
        Ok(Some(json!({
            "id": id,
            "name": who.0,
            "role": who.1,
            "created_ms": who.2,
            "bio": profile.bio,
            "has_avatar": profile.has_avatar,
            "collections": collections,
            "is_me": viewer == Some(id),
        })))
    })
    .await?;
    out.map(Json).ok_or_else(|| ApiError::not_found(format!("no account {id}")))
}

/// A post this caller may act on: one they can see.
async fn post_seen(state: &SharedState, caller: &Caller, id: u32) -> ApiResult<()> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden_booru(state, caller).await?;
    let lib = Arc::clone(&state.library);
    if blocking(move || Ok(visible(&lib, hidden.as_deref())?.contains(id))).await? {
        Ok(())
    } else {
        Err(ApiError::not_found(format!("no post {id}")))
    }
}

async fn favourite(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u32>) -> ApiResult<Json<Value>> {
    let user = signed_in(&caller)?;
    post_seen(&state, &caller, id).await?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.set_favourite(user, id, true)).await?;
    Ok(Json(json!({ "favourite": true })))
}

#[derive(Deserialize)]
struct ViewsBody {
    #[serde(default)]
    ids: Vec<u32>,
}

/// The posts the account opened since it last said: kept so "surprise me"
/// can put what it has not looked at first. Only posts it may see count.
async fn views(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<ViewsBody>) -> ApiResult<Json<Value>> {
    let user = signed_in(&caller)?;
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden_booru(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let kept = blocking(move || {
        let may = visible(&lib, hidden.as_deref())?;
        let mut ids: Vec<u32> = body.ids.into_iter().filter(|i| may.contains(*i)).take(hyrust_library::social::MAX_VIEWS).collect();
        ids.sort_unstable();
        ids.dedup();
        lib.record_views(user, &ids)?;
        Ok(ids.len())
    })
    .await?;
    Ok(Json(json!({ "recorded": kept })))
}

async fn unfavourite(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u32>) -> ApiResult<Json<Value>> {
    let user = signed_in(&caller)?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.set_favourite(user, id, false)).await?;
    Ok(Json(json!({ "favourite": false })))
}

#[derive(Deserialize)]
struct VoteBody {
    vote: i8,
}

async fn vote(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
    Json(body): Json<VoteBody>,
) -> ApiResult<Json<Value>> {
    let user = approved(&caller)?;
    post_seen(&state, &caller, id).await?;
    let lib = Arc::clone(&state.library);
    let (up, down) = blocking(move || lib.vote(user, id, body.vote)).await?;
    Ok(Json(json!({ "up": up, "down": down, "vote": body.vote })))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CollectionsQuery {
    owner: Option<u32>,
    /// Only the caller's own.
    mine: bool,
}

async fn collections(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<CollectionsQuery>,
) -> ApiResult<Json<Value>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden_booru(&state, &caller).await?;
    let viewer = keeper(&caller);
    let owner = if q.mine { Some(signed_in(&caller)?) } else { q.owner };
    let lib = Arc::clone(&state.library);
    let out = blocking(move || {
        let seen = visible(&lib, hidden.as_deref())?;
        let mut out = Vec::new();
        for c in lib.collections(viewer, owner)? {
            let mut j = collection_json(&lib, &c, &seen, false)?;
            // For "add to collection" menus: which of mine hold which post
            // is asked per collection, so give the ids of the caller's own.
            if viewer == Some(c.owner) {
                j["files"] = json!(c.files.iter().copied().filter(|f| seen.contains(*f)).collect::<Vec<u32>>());
            }
            out.push(j);
        }
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "collections": out })))
}

async fn collection(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u64>) -> ApiResult<Json<Value>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden_booru(&state, &caller).await?;
    let viewer = keeper(&caller);
    let lib = Arc::clone(&state.library);
    let out = blocking(move || {
        let Some(c) = lib.collection(viewer, id)? else { return Ok(None) };
        Ok(Some(collection_json(&lib, &c, &visible(&lib, hidden.as_deref())?, true)?))
    })
    .await?;
    out.map(Json).ok_or_else(|| ApiError::not_found(format!("no collection {id}")))
}

/// Showing a collection to others is for approved accounts.
fn may_publish(caller: &Caller, body: &CollectionBody) -> ApiResult<()> {
    if body.public == Some(true) {
        approved(caller)?;
    }
    Ok(())
}

async fn own_collection_json(state: &SharedState, caller: &Caller, c: CollectionInfo) -> ApiResult<Json<Value>> {
    let hidden = crate::visibility::hidden_booru(state, caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || collection_json(&lib, &c, &visible(&lib, hidden.as_deref())?, true)).await?))
}

async fn create_collection(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<CollectionBody>,
) -> ApiResult<Json<Value>> {
    let user = signed_in(&caller)?;
    may_publish(&caller, &body)?;
    let lib = Arc::clone(&state.library);
    let c = blocking(move || lib.create_collection(user, body)).await?;
    own_collection_json(&state, &caller, c).await
}

async fn update_collection(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Json(body): Json<CollectionBody>,
) -> ApiResult<Json<Value>> {
    let user = signed_in(&caller)?;
    may_publish(&caller, &body)?;
    let lib = Arc::clone(&state.library);
    let c = blocking(move || lib.update_collection(user, id, body)).await?;
    own_collection_json(&state, &caller, c).await
}

async fn delete_collection(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u64>) -> ApiResult<Json<Value>> {
    let user = signed_in(&caller)?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.delete_collection(user, id)).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CollectionFiles {
    add: Vec<u32>,
    remove: Vec<u32>,
}

async fn collection_files(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Json(body): Json<CollectionFiles>,
) -> ApiResult<Json<Value>> {
    let user = signed_in(&caller)?;
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = crate::visibility::hidden_booru(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let c = blocking(move || {
        // Only posts the caller can see go in: an id is not a way to learn
        // whether a hidden file exists.
        let seen = visible(&lib, hidden.as_deref())?;
        let add: Vec<u32> = body.add.into_iter().filter(|f| seen.contains(*f)).collect();
        if !body.remove.is_empty() {
            lib.collection_files(user, id, &body.remove, false)?;
        }
        let c = lib.collection_files(user, id, &add, true)?;
        collection_json(&lib, &c, &seen, true)
    })
    .await?;
    Ok(Json(c))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RequestsQuery {
    all: bool,
}

async fn requests(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<RequestsQuery>,
) -> ApiResult<Json<Vec<SubRequestInfo>>> {
    let lib = Arc::clone(&state.library);
    let actor = crate::accounts::actor(&caller);
    let of = if q.all { None } else { Some(signed_in(&caller)?) };
    let out = blocking(move || {
        if of.is_none() && !lib.may_decide_requests(&actor)? {
            return Err(hyrust_library::LibraryError::Forbidden("you may not see everyone's requests".into()));
        }
        lib.sub_requests(of)
    })
    .await?;
    Ok(Json(out))
}

async fn create_request(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<NewSubRequest>,
) -> ApiResult<Json<SubRequestInfo>> {
    approved(&caller)?;
    let lib = Arc::clone(&state.library);
    let actor = crate::accounts::actor(&caller);
    Ok(Json(blocking(move || lib.request_subscription(&actor, body)).await?))
}

async fn decide_request(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Json(body): Json<SubRequestDecision>,
) -> ApiResult<Json<SubRequestInfo>> {
    let lib = Arc::clone(&state.library);
    let actor = crate::accounts::actor(&caller);
    Ok(Json(blocking(move || lib.decide_request(&actor, id, body)).await?))
}

// Reported posts

/// Report a post: an approved account, of a post it can see.
async fn report(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
    body: Option<Json<NewReport>>,
) -> ApiResult<Json<Value>> {
    let user = approved(&caller)?;
    post_seen(&state, &caller, id).await?;
    let body = body.map(|b| b.0).unwrap_or_default();
    let lib = Arc::clone(&state.library);
    blocking(move || lib.report_post(user, id, &body.reason, &body.tags)).await?;
    Ok(Json(json!({ "reported": true })))
}

async fn withdraw_report(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u32>) -> ApiResult<Json<Value>> {
    let user = signed_in(&caller)?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.withdraw_report(user, id)).await?;
    Ok(Json(json!({ "reported": false })))
}

async fn report_users(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<ReportUser>>> {
    let lib = Arc::clone(&state.library);
    let actor = crate::accounts::actor(&caller);
    Ok(Json(blocking(move || lib.report_users(&actor)).await?))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ReportedQuery {
    /// Tags, as the booru's search takes them: narrows the reported posts.
    q: String,
}

async fn reported_posts(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(user): Path<u32>,
    Query(q): Query<ReportedQuery>,
) -> ApiResult<Json<Vec<ReportedPost>>> {
    let lib = Arc::clone(&state.library);
    let actor = crate::accounts::actor(&caller);
    let (terms, _, _) = crate::hybooru::translate(&q.q);
    Ok(Json(
        blocking(move || {
            // A search that cannot be read finds nothing, as in the booru.
            let within = if terms.is_empty() { None } else { Some(lib.search_bitmap(&terms, None, None).unwrap_or_default()) };
            lib.reported_posts(&actor, user, within.as_ref())
        })
        .await?,
    ))
}

async fn resolve_reports(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(user): Path<u32>,
    Json(body): Json<ResolveReportsBody>,
) -> ApiResult<Json<Value>> {
    let lib = Arc::clone(&state.library);
    let actor = crate::accounts::actor(&caller);
    let n = blocking(move || lib.resolve_reports(&actor, user, &body.files, body.action, &body.tags)).await?;
    Ok(Json(json!({ "files": n })))
}

async fn audit(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<AuditEntry>>> {
    let lib = Arc::clone(&state.library);
    let actor = crate::accounts::actor(&caller);
    Ok(Json(blocking(move || lib.audit(&actor)).await?))
}

async fn undo_audit(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u64>) -> ApiResult<Json<Value>> {
    let lib = Arc::clone(&state.library);
    let actor = crate::accounts::actor(&caller);
    blocking(move || lib.undo_audit(&actor, id)).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_request(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u64>) -> ApiResult<Json<Value>> {
    let lib = Arc::clone(&state.library);
    let actor = crate::accounts::actor(&caller);
    blocking(move || lib.delete_request(&actor, id)).await?;
    Ok(Json(json!({ "ok": true })))
}
