//! Vellum, the stories app, over the API (`/vellum/...`).
//!
//! Stories use the files' permissions, as Nexus's games do: "Can view
//! files" reads them, "Can edit tags" edits them (tags, marks, reader
//! looks, where you are), "Can import and delete files" saves and removes
//! them (the companion extension's key needs it), "Can run maintenance"
//! imports from old Vellum (it reads a path on the server). The content
//! rules and a key's "which files" hide stories by their tags exactly as
//! they hide files.

use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Extension, Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum_extra::extract::Query;
use hyrust_api_types::{
    ChapterText, DeletedResponse, GameTag, ReaderLook, Story, StoryAuthor, StoryBody, StoryCard, StoryExists, StoryList, StoryMergeBody, StorySave, StorySaved, StorySearch,
    StoryTagRename, StoryToRead, VellumImport, VellumImportBody,
};
use hyrust_core::Permission;
use serde::{Deserialize, Serialize};

use crate::handlers::ClientQuery;
use crate::nexus::hidden;
use crate::{ApiError, ApiResult, Caller, SharedState, blocking};

pub async fn search(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<StorySearch>) -> ApiResult<Json<StoryList>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.search_stories(&body, &hidden)).await?))
}

#[derive(Deserialize)]
pub struct TagsQuery {
    #[serde(default)]
    like: String,
    limit: Option<usize>,
}

pub async fn tags(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<TagsQuery>) -> ApiResult<Json<Vec<GameTag>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.story_tags(&q.like, &hidden, q.limit.unwrap_or(30))).await?))
}

pub async fn authors(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<StoryAuthor>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.story_authors(&hidden)).await?))
}

/// `GET /vellum/authors/<name>/avatar`: their kept picture; one never
/// kept is not fetched from the web here (a 404).
pub async fn avatar(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(name): Path<String>) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    let wanted = name.clone();
    let found = blocking(move || lib.author_avatar(&wanted)).await?;
    let (bytes, mime) = found.ok_or_else(|| ApiError::not_found(format!("no picture of {name}")))?;
    Ok(([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "private, max-age=86400".to_string())], Body::from(bytes)).into_response())
}

pub async fn get_story(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u64>) -> ApiResult<Json<StoryToRead>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.story_to_read(id, &hidden)).await?))
}

pub async fn chapter(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path((id, chapter)): Path<(u64, u64)>) -> ApiResult<Json<ChapterText>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.chapter_text(id, chapter, &hidden)).await?))
}

#[derive(Deserialize)]
pub struct LimitQuery {
    limit: Option<usize>,
}

pub async fn similar(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u64>, Query(q): Query<LimitQuery>) -> ApiResult<Json<Vec<StoryCard>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.similar_stories(id, &hidden, q.limit.unwrap_or(10))).await?))
}

/// `POST /vellum/save`: a story page read by the companion extension.
pub async fn save(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<ClientQuery>, Json(body): Json<StorySave>) -> ApiResult<Json<StorySaved>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.save_story(&body, q.client.as_deref())).await?))
}

#[derive(Deserialize)]
pub struct ExistsQuery {
    url: String,
    #[serde(default)]
    ckey: String,
}

/// `GET /vellum/exists?url=&ckey=`: the extension's button.
pub async fn exists(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<ExistsQuery>) -> ApiResult<Json<StoryExists>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.story_exists(&q.url, &q.ckey, &hidden)).await?))
}

pub async fn edit_story(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<ClientQuery>,
    Json(body): Json<StoryBody>,
) -> ApiResult<Json<Story>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.edit_story(id, &body, &hidden, q.client.as_deref())).await?))
}

pub async fn delete_story(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u64>, Query(q): Query<ClientQuery>) -> ApiResult<Json<DeletedResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let deleted = blocking(move || lib.delete_story(id, &hidden, q.client.as_deref())).await?;
    Ok(Json(DeletedResponse { deleted }))
}

pub async fn delete_chapter(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path((id, chapter)): Path<(u64, u64)>,
    Query(q): Query<ClientQuery>,
) -> ApiResult<Json<Story>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.delete_story_chapter(id, chapter, &hidden, q.client.as_deref())).await?))
}

/// `PUT /vellum/stories/<id>/file`: the story's text replaced by a file's.
#[derive(Deserialize, Serialize)]
pub struct StoryFileBody {
    pub file_b64: String,
    #[serde(default)]
    pub file_mime: String,
    #[serde(default)]
    pub file_name: String,
}

pub async fn import_file(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<ClientQuery>,
    Json(body): Json<StoryFileBody>,
) -> ApiResult<Json<Story>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(
        blocking(move || {
            let bytes = hyrust_library::vellum::decode_file(&body.file_b64)?;
            lib.import_story_file(id, &bytes, &body.file_mime, &body.file_name, &hidden, q.client.as_deref())
        })
        .await?,
    ))
}

pub async fn merge(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<ClientQuery>, Json(body): Json<StoryMergeBody>) -> ApiResult<Json<Story>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.merge_stories(body.into, body.from, &hidden, q.client.as_deref())).await?))
}

#[derive(Deserialize, Serialize)]
pub struct SeriesOrderBody {
    pub series: String,
    pub order: Vec<u64>,
}

pub async fn series_order(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<ClientQuery>, Json(body): Json<SeriesOrderBody>) -> ApiResult<Json<serde_json::Value>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.move_in_series(&body.series, &body.order, &hidden, q.client.as_deref())).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Serialize)]
pub struct Changed {
    pub stories: u64,
}

pub async fn rename_tag(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<ClientQuery>, Json(body): Json<StoryTagRename>) -> ApiResult<Json<Changed>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let stories = blocking(move || lib.rename_story_tag(&body.from, &body.to, &hidden, q.client.as_deref())).await?;
    Ok(Json(Changed { stories }))
}

#[derive(Deserialize, Serialize)]
pub struct TagBody {
    pub tag: String,
}

pub async fn remove_tag(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<ClientQuery>, Json(body): Json<TagBody>) -> ApiResult<Json<Changed>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let stories = blocking(move || lib.remove_story_tag(&body.tag, &hidden, q.client.as_deref())).await?;
    Ok(Json(Changed { stories }))
}

pub async fn get_look(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<ReaderLook>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || Ok(lib.vellum_settings()?.look)).await?))
}

pub async fn put_look(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<ClientQuery>, Json(body): Json<ReaderLook>) -> ApiResult<Json<ReaderLook>> {
    caller.require(Permission::EditFileTags)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.set_reader_look(&body, q.client.as_deref())).await?))
}

pub async fn put_author_look(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
    Query(q): Query<ClientQuery>,
    Json(body): Json<ReaderLook>,
) -> ApiResult<Json<ReaderLook>> {
    caller.require(Permission::EditFileTags)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.set_author_look(&name, &body, q.client.as_deref())).await?))
}

pub async fn clear_looks(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<ClientQuery>) -> ApiResult<Json<Changed>> {
    caller.require(Permission::EditFileTags)?;
    let lib = Arc::clone(&state.library);
    let stories = blocking(move || lib.clear_reader_looks(q.client.as_deref())).await?;
    Ok(Json(Changed { stories }))
}

pub async fn import_vellum(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<ClientQuery>, Json(body): Json<VellumImportBody>) -> ApiResult<Json<VellumImport>> {
    caller.require(Permission::ManageDatabase)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.import_vellum(&body, q.client.as_deref())).await?))
}
