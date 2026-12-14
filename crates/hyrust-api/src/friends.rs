//! Friends, and the game library as others see it (see
//! `hyrust_library::friends` and `hyrust_library::nexus_share`). On the
//! booru, and on the management API under `/api/v1/hybooru`:
//!
//! * `GET /api/friends`: one's friends and the requests waiting
//! * `POST /api/friends/{user}`: ask them (or accept their request);
//!   `DELETE` unfriends, declines or withdraws
//! * `GET /api/people?like=`: approved accounts by name, to find someone
//! * `GET /api/games/access`: what of the game library the caller sees
//! * `POST /api/games/search` (a `GameSearch`), `GET /api/games/{id}`,
//!   `GET /api/games/images/{name}`: the games, as the owner shares them
//!
//! And on the management API, for the owner's app:
//!
//! * `GET`/`PUT /nexus/sharing`: who sees what (admin keys and up)
//! * `GET /nexus/people?like=`: accounts to name in those lists
//! * `POST /nexus/games/take` (a `SharedGame`): keep a game from someone
//!   else's library in this one
//! * `POST /nexus/games/have` (pages): which of them a game here has

use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Extension, Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum_extra::extract::Query;
use hyrust_api_types::{FriendsInfo, GameSearch, GamesAccess, NexusSharing, Person, SharedGame, SharedGameList, TakenGame};
use hyrust_core::{Permission, Role};
use hyrust_library::nexus_share::Viewer;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::handlers::ClientQuery;
use crate::{ApiError, ApiResult, Caller, SharedState, blocking};

pub fn router() -> axum::Router<SharedState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/api/friends", get(list))
        .route("/api/friends/{user}", post(befriend).delete(unfriend))
        .route("/api/people", get(people))
        .route("/api/games/access", get(access))
        .route("/api/games/search", post(search))
        .route("/api/games/{id}", get(game))
        .route("/api/games/images/{name}", get(image))
}

/// An account that has been let in: user or above.
fn member(c: &Caller) -> Result<u32, ApiError> {
    let id = c.user_id.ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "sign in with an account for this"))?;
    if !c.role.at_least(Role::User) {
        return Err(ApiError::forbidden("your account is waiting to be approved; this opens up once it is"));
    }
    Ok(id)
}

fn viewer(c: &Caller) -> Viewer {
    Viewer { user_id: c.user_id, role: c.role, owner: c.local || c.role == Role::Owner }
}

async fn list(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<FriendsInfo>> {
    let me = member(&caller)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.friends_info(me)).await?))
}

async fn befriend(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(other): Path<u32>) -> ApiResult<Json<Value>> {
    let me = member(&caller)?;
    let lib = Arc::clone(&state.library);
    let came = blocking(move || lib.befriend(me, other)).await?;
    Ok(Json(json!({ "friends": came == hyrust_library::friends::Asked::Friends })))
}

async fn unfriend(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(other): Path<u32>) -> ApiResult<StatusCode> {
    let me = member(&caller)?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.unfriend(me, other)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct Like {
    #[serde(default)]
    like: String,
    limit: Option<usize>,
}

async fn people(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<Like>) -> ApiResult<Json<Vec<Person>>> {
    member(&caller)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.people(&q.like, q.limit.unwrap_or(20))).await?))
}

async fn access(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<GamesAccess>> {
    let lib = Arc::clone(&state.library);
    let v = viewer(&caller);
    Ok(Json(blocking(move || lib.games_access(&v)).await?))
}

async fn search(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<GameSearch>) -> ApiResult<Json<SharedGameList>> {
    let hidden = crate::nexus::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let v = viewer(&caller);
    Ok(Json(blocking(move || lib.shared_games(&v, &body, &hidden)).await?))
}

async fn game(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u64>) -> ApiResult<Json<SharedGame>> {
    let hidden = crate::nexus::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let v = viewer(&caller);
    Ok(Json(blocking(move || lib.shared_game(&v, id, &hidden)).await?))
}

async fn image(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(name): Path<String>) -> ApiResult<Response> {
    let hidden = crate::nexus::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let v = viewer(&caller);
    let wanted = name.clone();
    let (bytes, mime) = blocking(move || lib.shared_game_image(&v, &wanted, &hidden)).await.map_err(|e| {
        if e.status == StatusCode::FORBIDDEN { e } else { ApiError::not_found(format!("no picture {name}")) }
    })?;
    Ok(([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "private, max-age=31536000, immutable".to_string())], Body::from(bytes)).into_response())
}

/// The owner's settings: admin keys and up.
fn owner_side(c: &Caller) -> Result<(), ApiError> {
    if c.local || c.role.at_least(Role::Admin) {
        Ok(())
    } else {
        Err(ApiError::forbidden("who sees the game library is the owner's to say (an admin key or above)"))
    }
}

pub async fn get_sharing(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<NexusSharing>> {
    owner_side(&caller)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.nexus_sharing()).await?))
}

pub async fn put_sharing(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<NexusSharing>) -> ApiResult<Json<NexusSharing>> {
    owner_side(&caller)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.set_nexus_sharing(body)).await?))
}

pub async fn owner_people(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<Like>) -> ApiResult<Json<Vec<Person>>> {
    owner_side(&caller)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.people(&q.like, q.limit.unwrap_or(20))).await?))
}

pub async fn take(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Query(q): Query<ClientQuery>, Json(body): Json<SharedGame>) -> ApiResult<Json<TakenGame>> {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.take_game(&body, q.client.as_deref())).await?))
}

pub async fn have(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(urls): Json<Vec<String>>) -> ApiResult<Json<Vec<String>>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    if urls.len() > 20_000 {
        return Err(ApiError::bad_request("ask about 20,000 pages at most at once"));
    }
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.games_having(&urls)).await?))
}
