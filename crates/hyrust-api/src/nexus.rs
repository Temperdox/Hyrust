//! Nexus, the game library, over the API (`/nexus/...`).
//!
//! Games use the files' permissions, so a key's switches mean the same
//! for both: "Can view files" sees games, "Can edit tags" edits them,
//! "Can import and delete files" adds and removes them, "Can run
//! maintenance" imports from GameVault (it reads a path on the server).
//! The content rules and a key's "which files" hide games by their tags
//! exactly as they hide files.

use std::sync::Arc;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Extension, Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::Query;
use hyrust_api_types::{
    DeletedResponse, Game, GameArchive, GameBody, GameFromUrl, GameFromUrlBody, GamePictureBody, GameFolderFile, GameInstallBody, GameList, GamePlayedBody, GameSearch, GameTag,
    GameVaultImport, GameVaultImportBody, NexusCheckBody, NexusDownloadBody, NexusSettings, NexusTask, NexusTasks,
};
use hyrust_core::Permission;
use serde::Deserialize;

use crate::handlers::ClientQuery;
use crate::{ApiError, ApiResult, Caller, SharedState, blocking};

/// The tags whose games this caller must not see: the content rules for
/// its role, and its key's "which files".
pub(crate) async fn hidden(state: &SharedState, caller: &Caller) -> Result<Vec<String>, ApiError> {
    let lib = Arc::clone(&state.library);
    let view = caller.view.clone();
    let prefix = caller.key_prefix.clone();
    blocking(move || lib.hidden_tags_seen(&view, prefix.as_deref())).await
}

pub async fn search(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<GameSearch>,
) -> ApiResult<Json<GameList>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.search_games(&body, &hidden)).await?))
}

#[derive(Deserialize)]
pub struct TagsQuery {
    #[serde(default)]
    like: String,
    limit: Option<usize>,
}

pub async fn tags(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<TagsQuery>,
) -> ApiResult<Json<Vec<GameTag>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.game_tags(&q.like, &hidden, q.limit.unwrap_or(30))).await?))
}

/// `GET /nexus/collections`: the collections and how many games each has
/// among those the caller sees; ones with no game only for who can edit.
pub async fn collections(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<hyrust_api_types::GameCollection>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    collections_for(&state, &caller).await
}

async fn collections_for(state: &SharedState, caller: &Caller) -> ApiResult<Json<Vec<hyrust_api_types::GameCollection>>> {
    let hidden = hidden(state, caller).await?;
    let empty_too = caller.require(Permission::EditFileTags).is_ok();
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.game_collections(&hidden, empty_too)).await?))
}

/// `POST /nexus/collections`: make a collection. Answers with them all.
pub async fn create_collection(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::GameCollectionBody>,
) -> ApiResult<Json<Vec<hyrust_api_types::GameCollection>>> {
    caller.require(Permission::EditFileTags)?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.create_game_collection(&body.name)).await?;
    collections_for(&state, &caller).await
}

/// `POST /nexus/collections/remove`: delete a collection; its games stay.
/// Not for a caller some games are hidden from, who cannot see all of it.
pub async fn remove_collection(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::GameCollectionBody>,
) -> ApiResult<Json<Vec<hyrust_api_types::GameCollection>>> {
    caller.require(Permission::EditFileTags)?;
    if !hidden(&state, &caller).await?.is_empty() {
        return Err(ApiError::forbidden("deleting a collection needs a key that sees every game"));
    }
    let lib = Arc::clone(&state.library);
    blocking(move || lib.delete_game_collection(&body.name)).await?;
    collections_for(&state, &caller).await
}

/// `POST /nexus/collections/games`: put games in a collection or take
/// them out. Answers with the collections.
pub async fn collect_games(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::GameCollectionGames>,
) -> ApiResult<Json<Vec<hyrust_api_types::GameCollection>>> {
    caller.require(Permission::EditFileTags)?;
    if body.ids.len() > 5_000 {
        return Err(ApiError::bad_request("5,000 games at most at once"));
    }
    let hidden_from = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.collect_games(&body.name, &body.ids, body.add, &hidden_from)).await?;
    collections_for(&state, &caller).await
}

pub async fn get_game(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<Game>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.game(id, &hidden)).await?))
}

/// `GET /nexus/games/<id>/place`: where its files are, and whether they
/// are there.
pub async fn game_place(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<hyrust_api_types::GameFolder>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let (mut place, folder) = blocking(move || {
        let game = lib.game(id, &hidden)?;
        Ok((lib.game_folder_state(&game)?, game.folder))
    })
    .await?;
    if caller.require(Permission::ManageDatabase).is_err() {
        place.library = "the game library".into();
        place.path = if place.assigned { folder } else { place.library.clone() };
    }
    Ok(Json(place))
}

pub async fn add_game(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<ClientQuery>,
    Json(body): Json<GameBody>,
) -> ApiResult<Json<Game>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.add_game(&body, q.client.as_deref())).await?))
}

/// `POST /nexus/games/from-url`: a game added from its page, which is then
/// read (its title, pictures, tags and downloads). A page already here
/// gives that game back, and nothing is added.
pub async fn add_game_from_url(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<ClientQuery>,
    Json(body): Json<GameFromUrlBody>,
) -> ApiResult<Json<GameFromUrl>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    let url = body.url.clone();
    let again = body.again;
    let (game, existed) = blocking(move || lib.add_game_from_url(&url, again, q.client.as_deref())).await?;
    let task = if existed { None } else { state.nexus.queue_check_with(vec![game.id], false).await.ok() };
    Ok(Json(GameFromUrl { game, existed, task }))
}

pub async fn edit_game(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<ClientQuery>,
    Json(body): Json<GameBody>,
) -> ApiResult<Json<Game>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.edit_game(id, &body, &hidden, q.client.as_deref())).await?))
}

pub async fn delete_game(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<DeleteGameQuery>,
) -> ApiResult<Json<DeletedResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let deleted = blocking(move || lib.delete_game(id, q.bad, &hidden, q.client.as_deref())).await?;
    Ok(Json(DeletedResponse { deleted }))
}

/// `DELETE /nexus/games/<id>`: `bad=true` marks it as a bad game, which is
/// then not added again unasked.
#[derive(Debug, Default, serde::Deserialize)]
pub struct DeleteGameQuery {
    pub client: Option<String>,
    #[serde(default)]
    pub bad: bool,
}

/// `PUT /nexus/deleted/<id>`: mark a deleted game as bad, or not.
pub async fn mark_deleted(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Json(body): Json<hyrust_api_types::DeletedGameBody>,
) -> ApiResult<Json<DeletedResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(DeletedResponse { deleted: blocking(move || lib.mark_deleted_game(id, body.bad)).await? }))
}

/// `GET /nexus/deleted`: the games deleted from Nexus, as remembered,
/// the last deleted first.
pub async fn deleted_games(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<hyrust_api_types::DeletedGame>>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.deleted_games()).await?))
}

/// `DELETE /nexus/deleted/<id>`: forget that the game was deleted. None of
/// it comes back; it can be added again as any other.
pub async fn forget_deleted(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u64>) -> ApiResult<Json<DeletedResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(DeletedResponse { deleted: blocking(move || lib.forget_deleted_game(id)).await? }))
}

/// `POST /nexus/deleted/have`: which of these pages are a game you
/// deleted as bad (as `POST /nexus/games/have` says which are a game here).
pub async fn deleted_have(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(urls): Json<Vec<String>>) -> ApiResult<Json<Vec<String>>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    if urls.len() > 20_000 {
        return Err(ApiError::bad_request("ask about 20,000 pages at most at once"));
    }
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.deleted_among(&urls)).await?))
}

/// `PUT /nexus/games/<id>/cover`: the picture's bytes as the body.
pub async fn put_cover(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<ClientQuery>,
    bytes: Bytes,
) -> ApiResult<Json<Game>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.set_game_cover(id, &bytes, &hidden, q.client.as_deref())).await?))
}

/// `PUT /nexus/games/<id>/banner`: the picture's bytes as the body; the
/// wide picture across the top of the game's page.
pub async fn put_banner(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<ClientQuery>,
    bytes: Bytes,
) -> ApiResult<Json<Game>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.set_game_picture(id, "banner", &bytes, &hidden, q.client.as_deref())).await?))
}

/// `GET /nexus/games/<id>/pictures`: every picture kept for the game,
/// newest first, by name (fetch one from `/nexus/images/<name>`).
pub async fn pictures(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u64>) -> ApiResult<Json<Vec<String>>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.game_pictures(id, &hidden)).await?))
}

/// `POST /nexus/games/<id>/picture`: the cover or banner set from one of
/// the game's kept pictures, or from a web address fetched here (through
/// the network routes, paced like every other request; needs the
/// import-urls permission too). `screenshot` with a web address adds it
/// to the gallery.
pub async fn set_picture(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<ClientQuery>,
    Json(body): Json<GamePictureBody>,
) -> ApiResult<Json<Game>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let what = body.what.clone();
    let image = body.image.trim().to_string();
    let url = body.url.trim().to_string();
    match (image.is_empty(), url.is_empty()) {
        (false, true) => Ok(Json(blocking(move || lib.use_game_picture(id, &what, &image, &hidden, q.client.as_deref())).await?)),
        (true, false) => {
            caller.require(Permission::ImportAndEditUrls)?;
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return Err(ApiError::bad_request("a picture's address starts with http:// or https://"));
            }
            // a host that wants its own pages as the referrer (F95zone's attachments)
            let referer = url::Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_string)).filter(|h| h.ends_with("f95zone.to")).map(|_| "https://f95zone.to/".to_string());
            let headers: Vec<(String, String)> = referer.map(|r| vec![("Referer".to_string(), r)]).unwrap_or_default();
            let fetched = state
                .jobs
                .fetcher()
                .get_for(None, &url, &headers, &["nexus".to_string()])
                .await
                .map_err(|e| ApiError::bad_request(format!("the picture could not be fetched: {e}")))?;
            if what == "screenshot" {
                return Ok(Json(blocking(move || lib.add_game_screenshot(id, &fetched.bytes, &hidden, q.client.as_deref())).await?));
            }
            Ok(Json(blocking(move || lib.set_game_picture(id, &what, &fetched.bytes, &hidden, q.client.as_deref())).await?))
        }
        _ => Err(ApiError::bad_request("give one of image (a kept picture's name) or url")),
    }
}

/// `PUT /nexus/games/<id>/screenshots`: a picture's bytes, added to the
/// game's gallery.
pub async fn add_screenshot(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<ClientQuery>,
    bytes: Bytes,
) -> ApiResult<Json<Game>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.add_game_screenshot(id, &bytes, &hidden, q.client.as_deref())).await?))
}

/// `DELETE /nexus/games/<id>/screenshots/<name>`: a picture out of the
/// game's gallery.
pub async fn remove_screenshot(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path((id, name)): Path<(u64, String)>,
    Query(q): Query<ClientQuery>,
) -> ApiResult<Json<Game>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.remove_game_screenshot(id, &name, &hidden, q.client.as_deref())).await?))
}

/// `GET /nexus/images/<name>`: a cover, banner or screenshot, if its game is one
/// the caller can see (a picture's name starts with its game's id).
pub async fn image(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let gone = || ApiError::not_found(format!("no picture {name}"));
    let game: u64 = name.split('-').next().and_then(|n| n.parse().ok()).ok_or_else(gone)?;
    let wanted = name.clone();
    let found = blocking(move || {
        lib.game(game, &hidden)?;
        lib.game_image_bytes(&wanted)
    })
    .await;
    let (bytes, mime) = found.map_err(|_| gone())?;
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            // a new picture gets a new name, so a name's bytes never change
            (header::CACHE_CONTROL, "private, max-age=31536000, immutable".to_string()),
        ],
        Body::from(bytes),
    )
        .into_response())
}

pub async fn import_gamevault(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<ClientQuery>,
    Json(body): Json<GameVaultImportBody>,
) -> ApiResult<Json<GameVaultImport>> {
    caller.require(Permission::ManageDatabase)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.import_gamevault(&body, q.client.as_deref())).await?))
}

// ------------------------------------------------------------------ the queue,
// archives, installs (stages 2 to 5)

/// `GET /nexus/settings`: the itch.io key is never sent back.
pub async fn get_settings(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<NexusSettings>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    let mut s = blocking(move || lib.nexus_settings()).await?;
    // where things are on the server is for those who can change it
    if caller.require(Permission::ManageDatabase).is_err() {
        for place in [&mut s.library, &mut s.archives, &mut s.images, &mut s.library_in_use, &mut s.archives_in_use, &mut s.images_in_use, &mut s.ollama] {
            place.clear();
        }
    }
    Ok(Json(s))
}

pub async fn put_settings(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<NexusSettings>,
) -> ApiResult<Json<NexusSettings>> {
    caller.require(Permission::ManageDatabase)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.set_nexus_settings(body)).await?))
}

fn queue_error(e: Box<dyn std::error::Error + Send + Sync>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, e.to_string())
}

/// `POST /nexus/check`: read these games' sites now (all with a site when
/// the list is empty).
pub async fn check(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<NexusCheckBody>,
) -> ApiResult<Json<NexusTask>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    // only games this caller can see
    let lib = Arc::clone(&state.library);
    let wanted = body.games;
    let games = blocking(move || {
        let all = lib.games_all()?;
        let hid = lib.games_hidden_by(&hidden)?;
        Ok(all
            .iter()
            .filter(|g| wanted.is_empty() || wanted.contains(&g.id))
            .filter(|g| !hid.contains(&g.id))
            .filter(|g| !g.sources.is_empty())
            .map(|g| g.id)
            .collect::<Vec<u64>>())
    })
    .await?;
    if games.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "No game here has a source URL. Add a source URL under Edit > Sources first."));
    }
    Ok(Json(state.nexus.queue_check_with(games, body.refetch).await.map_err(queue_error)?))
}

pub async fn tasks(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<NexusTasks>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(NexusTasks { tasks: blocking(move || lib.nexus_tasks()).await? }))
}

/// `POST /nexus/tasks/<id>/<pause|resume|cancel|first>`.
pub async fn control_task(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path((id, what)): Path<(u64, String)>,
) -> ApiResult<Json<Option<NexusTask>>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    Ok(Json(state.nexus.control(id, &what).await.map_err(queue_error)?))
}

/// `DELETE /nexus/tasks/<id>`: a finished task off the list.
pub async fn remove_task(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<DeletedResponse>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let gone = state.nexus.control(id, "remove").await.map_err(queue_error)?.is_none();
    Ok(Json(DeletedResponse { deleted: gone }))
}

/// `POST /nexus/games/<id>/download`: one of a release's links to the NAS.
pub async fn download(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Json(body): Json<NexusDownloadBody>,
) -> ApiResult<Json<NexusTask>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let game = blocking(move || lib.game(id, &hidden)).await?;
    if !body.url.starts_with("https://") && !body.url.starts_with("http://") {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "a download is a web address"));
    }
    Ok(Json(state.nexus.queue_download(&game, &body.version, &body.url).await.map_err(queue_error)?))
}

/// Serve a file on the server, with ranges (so the app can carry on).
async fn send_file(path: std::path::PathBuf, req: axum::extract::Request) -> ApiResult<Response> {
    use tower::ServiceExt;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut res = tower_http::services::ServeFile::new(path)
        .oneshot(req)
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/octet-stream"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, axum::http::HeaderValue::from_static("nosniff"));
    let ascii: String = name.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' { c } else { '_' }).collect();
    if let Ok(v) = axum::http::HeaderValue::from_str(&format!("attachment; filename=\"{ascii}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}

/// `GET /nexus/games/<id>/archives/<name>`: an archive's bytes.
pub async fn get_archive(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path((id, name)): Path<(u64, String)>,
    req: axum::extract::Request,
) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let path = blocking(move || {
        let g = lib.game(id, &hidden)?;
        lib.game_archive(&g, &name)
    })
    .await?;
    send_file(path, req).await
}

#[derive(Deserialize)]
pub struct ArchiveQuery {
    #[serde(default)]
    version: String,
    /// `release` (a download kept as it came), `saves` (the save files
    /// alone, from an uninstall) or `your-copy` (a whole game as it was
    /// left, from apps before 2026-12-16).
    #[serde(default)]
    kind: String,
    name: String,
    /// Where the file came from, when known.
    #[serde(default)]
    from: String,
}

/// `PUT /nexus/games/<id>/archives?name=&version=&kind=`: a file as the
/// body, kept as one of the game's archives. Streamed to disk; its size and
/// SHA-256 are worked out as it comes, and sent back for the app to compare.
pub async fn put_archive(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<ArchiveQuery>,
    body: Body,
) -> ApiResult<Json<Game>> {
    use futures_util::StreamExt;
    use sha2::Digest;
    use tokio::io::AsyncWriteExt;
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let kind = if q.kind.is_empty() { "release".to_string() } else { q.kind.clone() };
    if !matches!(kind.as_str(), "release" | "your-copy" | "saves") {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "an archive is a release, saves or your-copy"));
    }
    let name = hyrust_library::nexus_work::file_name_from(&q.name, "archive.bin");
    let lib = Arc::clone(&state.library);
    let dir = blocking(move || {
        lib.game(id, &hidden)?;
        lib.game_archive_dir(id)
    })
    .await?;
    let io = |e: std::io::Error| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("the archive could not be written: {e}"));
    tokio::fs::create_dir_all(&dir).await.map_err(io)?;
    let incoming = dir.join(format!("incoming-upload-{}-{}.part", hyrust_core::now_ms(), rand::random::<u32>()));
    let mut file = tokio::fs::File::create(&incoming).await.map_err(io)?;
    let mut hash = sha2::Sha256::new();
    let mut size: u64 = 0;
    let mut head: Vec<u8> = Vec::new();
    let mut stream = body.into_data_stream();
    let outcome: Result<(), ApiError> = async {
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, format!("the upload stopped: {e}")))?;
            hash.update(&chunk);
            size += chunk.len() as u64;
            if head.len() < 16 {
                head.extend_from_slice(&chunk[..chunk.len().min(16)]);
            }
            if size > FOLDER_MAX_BYTES {
                return Err(too_large());
            }
            file.write_all(&chunk).await.map_err(io)?;
        }
        file.flush().await.map_err(io)?;
        file.sync_all().await.map_err(io)?;
        Ok(())
    }
    .await;
    drop(file);
    if let Err(e) = outcome {
        let _ = tokio::fs::remove_file(&incoming).await;
        return Err(e);
    }
    if size == 0 {
        let _ = tokio::fs::remove_file(&incoming).await;
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "the upload was empty"));
    }
    // a release is an archive, or one file that is a game by itself
    let packed = [&b"PK\x03\x04"[..], b"7z\xBC\xAF\x27\x1C", b"Rar!\x1A\x07"].iter().any(|m| head.starts_with(m));
    if kind == "release" && !packed && hyrust_core::games::recognise([name.as_str()]).is_none_or(|k| k == hyrust_core::games::GameKind::Packed) {
        let _ = tokio::fs::remove_file(&incoming).await;
        return Err(ApiError::new(StatusCode::BAD_REQUEST, format!("{name}: {}", hyrust_core::games::NOT_A_GAME)));
    }
    // its name: saves and a your-copy replace the last ones, a release gets a free name
    let replaces = kind != "release";
    let final_name = if replaces { name.clone() } else { free_name(&dir, &name) };
    let target = dir.join(&final_name);
    if replaces && target.exists() {
        // the old copy goes once the new one is recorded (add_game_archive)
        let staged = dir.join(format!("{final_name}.new"));
        tokio::fs::rename(&incoming, &staged).await.map_err(io)?;
        let _ = tokio::fs::remove_file(&target).await;
        tokio::fs::rename(&staged, &target).await.map_err(io)?;
    } else {
        tokio::fs::rename(&incoming, &target).await.map_err(io)?;
    }
    let sha256: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let archive = GameArchive { name: final_name, version: q.version, kind, size_bytes: size, sha256, from: q.from, added_ms: hyrust_core::now_ms() };
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.add_game_archive(id, archive)).await?))
}

fn too_large() -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, format!("that is more than {} GB, which no game here is", FOLDER_MAX_BYTES >> 30))
}

fn free_name(dir: &std::path::Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let (stem, ext) = match name.find('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..10_000).map(|n| format!("{stem} ({n}){ext}")).find(|n| !dir.join(n).exists()).unwrap_or_else(|| name.to_string())
}

pub async fn delete_archive(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path((id, name)): Path<(u64, String)>,
) -> ApiResult<Json<Game>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(
        blocking(move || {
            lib.game(id, &hidden)?;
            lib.remove_game_archive(id, &name)
        })
        .await?,
    ))
}

/// `PUT /nexus/games/<id>/install`: the desktop app says where it
/// installed the game, or that it was uninstalled.
pub async fn put_install(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Json(body): Json<GameInstallBody>,
) -> ApiResult<Json<Game>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(
        blocking(move || {
            lib.game(id, &hidden)?;
            lib.set_game_install(id, body.install, body.set_your_version)
        })
        .await?,
    ))
}

pub async fn played(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Json(body): Json<GamePlayedBody>,
) -> ApiResult<Json<Game>> {
    caller.require(Permission::EditFileTags)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(
        blocking(move || {
            lib.game(id, &hidden)?;
            lib.add_game_play(id, body.seconds)
        })
        .await?,
    ))
}

/// The most files listed from or uploaded to one game folder.
const FOLDER_FILES: usize = 200_000;
/// Maximum total bytes accepted in one upload of a game.
const FOLDER_MAX_BYTES: u64 = hyrust_core::games::LARGEST_GAME;
/// Framing magic for single-request multi-file folder uploads (`PUT /nexus/games/{id}/folder`).
const FOLDER_BUNDLE_MAGIC: &[u8; 8] = b"HYRF01\0\0";

#[derive(Deserialize)]
pub struct FolderUploadQuery {
    #[serde(default)]
    version: String,
    #[serde(default = "default_true")]
    replace: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
pub struct FolderFinishBody {
    #[serde(default)]
    version: String,
}

fn safe_folder_rel_path(raw: &str) -> Result<std::path::PathBuf, ApiError> {
    let norm = raw.replace('\\', "/");
    if norm.starts_with('/') || norm.contains([':', '\0']) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "Invalid path in game folder upload."));
    }
    let mut out = std::path::PathBuf::new();
    for part in norm.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(ApiError::new(StatusCode::BAD_REQUEST, "Invalid path in game folder upload.")),
            p => out.push(p),
        }
    }
    if out.as_os_str().is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "Empty file path in game folder upload."));
    }
    Ok(out)
}

fn has_files(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some())
}

fn dir_size_bytes(dir: &std::path::Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                stack.push(e.path());
            } else if kind.is_file() {
                total = total.saturating_add(e.metadata().map(|m| m.len()).unwrap_or(0));
            }
        }
    }
    total
}

fn merge_tree(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let kind = e.file_type()?;
        if kind.is_symlink() {
            continue;
        }
        let src = e.path();
        let dst = to.join(e.file_name());
        if kind.is_dir() {
            merge_tree(&src, &dst)?;
        } else if kind.is_file() {
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if dst.exists() {
                let _ = std::fs::remove_file(&dst);
            }
            if std::fs::rename(&src, &dst).is_err() {
                std::fs::copy(&src, &dst)?;
                let _ = std::fs::remove_file(&src);
            }
        }
    }
    Ok(())
}

/// Buffered reader over an Axum `Body` data stream for parsing framed folder bundles.
struct BodyCursor {
    stream: axum::body::BodyDataStream,
    buf: Bytes,
    pos: usize,
}

impl BodyCursor {
    fn new(body: Body) -> Self {
        Self { stream: body.into_data_stream(), buf: Bytes::new(), pos: 0 }
    }

    async fn fill(&mut self) -> Result<bool, ApiError> {
        use futures_util::StreamExt;
        while self.pos >= self.buf.len() {
            match self.stream.next().await {
                Some(Ok(chunk)) => {
                    if !chunk.is_empty() {
                        self.buf = chunk;
                        self.pos = 0;
                        return Ok(true);
                    }
                }
                Some(Err(e)) => return Err(ApiError::new(StatusCode::BAD_REQUEST, format!("Upload stream interrupted: {e}"))),
                None => return Ok(false),
            }
        }
        Ok(true)
    }

    async fn read_exact(&mut self, mut dst: &mut [u8]) -> Result<(), ApiError> {
        while !dst.is_empty() {
            if !self.fill().await? {
                return Err(ApiError::new(StatusCode::BAD_REQUEST, "Unexpected end of folder upload stream."));
            }
            let avail = &self.buf[self.pos..];
            let take = avail.len().min(dst.len());
            dst[..take].copy_from_slice(&avail[..take]);
            self.pos += take;
            dst = &mut dst[take..];
        }
        Ok(())
    }

    async fn copy_to_file(&mut self, mut remaining: u64, file: &mut tokio::fs::File) -> Result<(), ApiError> {
        use tokio::io::AsyncWriteExt;
        while remaining > 0 {
            if !self.fill().await? {
                return Err(ApiError::new(StatusCode::BAD_REQUEST, "Unexpected end of file in folder upload stream."));
            }
            let avail = &self.buf[self.pos..];
            let take = (avail.len() as u64).min(remaining) as usize;
            file.write_all(&avail[..take]).await.map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("Failed writing game file: {e}")))?;
            self.pos += take;
            remaining -= take as u64;
        }
        Ok(())
    }
}

/// `PUT /nexus/games/<id>/folder`: receive a framed multi-file bundle (`HYRF01\0\0`)
/// and write it into the game's NAS library folder, staging first so interrupted
/// uploads never corrupt existing files.
pub async fn put_folder(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Query(q): Query<FolderUploadQuery>,
    body: Body,
) -> ApiResult<Json<Game>> {
    use tokio::io::AsyncWriteExt;
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let (target_dir, folder_rel, root_dir) = blocking(move || {
        lib.game(id, &hidden)?;
        let root = lib.game_library_root()?;
        let (dir, rel) = lib.ensure_game_library_folder(id)?;
        Ok((dir, rel, root))
    })
    .await?;
    let staging = root_dir.join(".nexus-staging").join(format!("{id}-{}-{}", hyrust_core::now_ms(), rand::random::<u32>()));
    let io = |e: std::io::Error| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not write the game's folder in the game library: {e}"));
    tokio::fs::create_dir_all(&staging).await.map_err(io)?;
    let mut cursor = BodyCursor::new(body);
    let outcome: Result<u64, ApiError> = async {
        let mut magic = [0u8; 8];
        cursor.read_exact(&mut magic).await?;
        if &magic != FOLDER_BUNDLE_MAGIC {
            return Err(ApiError::new(StatusCode::BAD_REQUEST, "Invalid folder bundle header."));
        }
        let mut files = 0usize;
        let mut total = 0u64;
        let mut kind = None;
        loop {
            let mut len_buf = [0u8; 4];
            cursor.read_exact(&mut len_buf).await?;
            let path_len = u32::from_le_bytes(len_buf) as usize;
            if path_len == 0 {
                break;
            }
            if path_len > 4096 {
                return Err(ApiError::new(StatusCode::BAD_REQUEST, "File path in bundle is too long."));
            }
            let mut path_bytes = vec![0u8; path_len];
            cursor.read_exact(&mut path_bytes).await?;
            let rel_str = String::from_utf8(path_bytes).map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Non-UTF-8 file path in bundle."))?;
            let rel = safe_folder_rel_path(&rel_str)?;
            let mut size_buf = [0u8; 8];
            cursor.read_exact(&mut size_buf).await?;
            let file_len = u64::from_le_bytes(size_buf);
            files += 1;
            total = total.saturating_add(file_len);
            kind = [kind, hyrust_core::games::recognise([rel_str.as_str()])].into_iter().flatten().min();
            if total > FOLDER_MAX_BYTES {
                return Err(too_large());
            }
            if files > FOLDER_FILES {
                return Err(ApiError::new(StatusCode::BAD_REQUEST, "Folder upload exceeds size or file count limit."));
            }
            let dest = staging.join(&rel);
            if let Some(parent) = dest.parent() {
                tokio::fs::create_dir_all(parent).await.map_err(io)?;
            }
            let mut f = tokio::fs::File::create(&dest).await.map_err(io)?;
            cursor.copy_to_file(file_len, &mut f).await?;
            f.flush().await.map_err(io)?;
        }
        if files == 0 {
            return Err(ApiError::new(StatusCode::BAD_REQUEST, "No files were uploaded."));
        }
        // files for a game that is there already may be a patch or a mod
        if kind.is_none() && (q.replace || !has_files(&target_dir)) {
            return Err(ApiError::new(StatusCode::BAD_REQUEST, hyrust_core::games::NOT_A_GAME));
        }
        Ok(total)
    }
    .await;
    if let Err(e) = outcome {
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err(e);
    }
    let replace = q.replace;
    let version = q.version;
    let lib = Arc::clone(&state.library);
    let staging_move = staging.clone();
    let res = blocking(move || {
        if replace {
            let backup = root_dir.join(".nexus-staging").join(format!("old-{id}-{}-{}", hyrust_core::now_ms(), rand::random::<u32>()));
            let had_old = target_dir.exists();
            if had_old {
                if let Some(parent) = backup.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                if std::fs::rename(&target_dir, &backup).is_err() {
                    std::fs::remove_dir_all(&target_dir)?;
                }
            }
            if let Some(parent) = target_dir.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if std::fs::rename(&staging_move, &target_dir).is_err() {
                merge_tree(&staging_move, &target_dir)?;
                let _ = std::fs::remove_dir_all(&staging_move);
            }
            if backup.exists() {
                let _ = std::fs::remove_dir_all(&backup);
            }
        } else {
            merge_tree(&staging_move, &target_dir)?;
            let _ = std::fs::remove_dir_all(&staging_move);
        }
        let total_size = dir_size_bytes(&target_dir);
        let ver = (!version.trim().is_empty()).then_some(version.as_str());
        lib.finish_game_folder_upload(id, folder_rel, ver, total_size)
    })
    .await;
    if res.is_err() {
        let _ = tokio::fs::remove_dir_all(&staging).await;
    }
    Ok(Json(res?))
}

/// `PUT /nexus/games/<id>/folder/<path>`: upload one file directly into the game's NAS folder.
pub async fn put_folder_file(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path((id, rel_raw)): Path<(u64, String)>,
    body: Body,
) -> ApiResult<StatusCode> {
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let rel = safe_folder_rel_path(&rel_raw)?;
    let lib = Arc::clone(&state.library);
    let (dir, _) = blocking(move || {
        lib.game(id, &hidden)?;
        lib.ensure_game_library_folder(id)
    })
    .await?;
    let dest = dir.join(&rel);
    let io = |e: std::io::Error| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("Failed writing game file: {e}"));
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(io)?;
    }
    let tmp = dir.join(format!(".upload-{}-{}.part", hyrust_core::now_ms(), rand::random::<u32>()));
    let mut file = tokio::fs::File::create(&tmp).await.map_err(io)?;
    let mut size: u64 = 0;
    let mut stream = body.into_data_stream();
    let outcome: Result<(), ApiError> = async {
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, format!("Upload interrupted: {e}")))?;
            size += chunk.len() as u64;
            if size > FOLDER_MAX_BYTES {
                return Err(too_large());
            }
            file.write_all(&chunk).await.map_err(io)?;
        }
        file.flush().await.map_err(io)?;
        Ok(())
    }
    .await;
    drop(file);
    if let Err(e) = outcome {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    if dest.exists() {
        let _ = tokio::fs::remove_file(&dest).await;
    }
    tokio::fs::rename(&tmp, &dest).await.map_err(io)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /nexus/games/<id>/folder-finish`: recalculate NAS folder size and record it on the game.
pub async fn finish_folder(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
    Json(body): Json<FolderFinishBody>,
) -> ApiResult<Json<Game>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(
        blocking(move || {
            lib.game(id, &hidden)?;
            let (dir, rel) = lib.ensure_game_library_folder(id)?;
            let size = dir_size_bytes(&dir);
            let ver = (!body.version.trim().is_empty()).then_some(body.version.as_str());
            lib.finish_game_folder_upload(id, rel, ver, size)
        })
        .await?,
    ))
}

/// `GET /nexus/games/<id>/folder`: the game's folder in the game library,
/// file by file, for an install that copies it.
pub async fn folder(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<Vec<GameFolderFile>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    Ok(Json(
        blocking(move || {
            let g = lib.game(id, &hidden)?;
            let top = lib.game_library_folder(&g)?;
            let mut out = Vec::new();
            let mut stack = vec![top.clone()];
            while let Some(dir) = stack.pop() {
                let entries = std::fs::read_dir(&dir).map_err(|e| hyrust_library::LibraryError::Invalid(format!("{}: {e}", dir.display())))?;
                for e in entries.flatten() {
                    let Ok(kind) = e.file_type() else { continue };
                    // links are not followed: a folder cannot reach outside itself
                    if kind.is_symlink() {
                        continue;
                    }
                    let path = e.path();
                    if kind.is_dir() {
                        stack.push(path);
                    } else if kind.is_file() {
                        let rel = path.strip_prefix(&top).unwrap_or(&path).components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
                        out.push(GameFolderFile { path: rel, size: e.metadata().map(|m| m.len()).unwrap_or(0) });
                        if out.len() > FOLDER_FILES {
                            return Err(hyrust_library::LibraryError::Invalid(format!("{} has more than {FOLDER_FILES} files", g.title)));
                        }
                    }
                }
            }
            out.sort_by(|a, b| a.path.cmp(&b.path));
            Ok(out)
        })
        .await?,
    ))
}

/// `GET /nexus/games/<id>/folder/<path>`: one file of that folder.
pub async fn folder_file(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path((id, rel)): Path<(u64, String)>,
    req: axum::extract::Request,
) -> ApiResult<Response> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let hidden = hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let path = blocking(move || {
        let g = lib.game(id, &hidden)?;
        let top = lib.game_library_folder(&g)?;
        let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
        if parts.is_empty() || parts.iter().any(|p| *p == ".." || *p == "." || p.contains(['\\', ':'])) {
            return Err(hyrust_library::LibraryError::Invalid("not a file of the game's folder".into()));
        }
        let path = parts.iter().fold(top.clone(), |p, part| p.join(part));
        // no links on the way, and still inside the folder
        let real = std::fs::canonicalize(&path).map_err(|_| hyrust_library::LibraryError::Invalid("no such file in the game's folder".into()))?;
        let real_top = std::fs::canonicalize(&top).map_err(|e| hyrust_library::LibraryError::Invalid(e.to_string()))?;
        if !real.starts_with(&real_top) || !real.is_file() {
            return Err(hyrust_library::LibraryError::Invalid("not a file of the game's folder".into()));
        }
        Ok(real)
    })
    .await?;
    send_file(path, req).await
}
