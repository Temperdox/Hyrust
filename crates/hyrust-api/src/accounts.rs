//! Accounts over the API: signing in, up and out, and managing accounts,
//! invites and the sign-up settings (`hyrust_library::accounts` holds the
//! rules). Signing in returns a session token and also sets it as the
//! `hyrust_session` cookie (HttpOnly, SameSite=Lax, Secure over HTTPS), so
//! the booru and the web app can use either.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Extension, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use hyrust_api_types::{
    AccountSettings, BlockInfo, Blocked, InviteInfo, NewBlock, NewInvite, SignupOutcome, UserInfo,
};
use hyrust_core::Role;
use hyrust_library::accounts::Actor;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiError, ApiResult, Caller, SharedState, blocking};

pub const COOKIE: &str = "hyrust_session";

pub fn router() -> axum::Router<SharedState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/auth/config", get(config))
        .route("/auth/login", post(login))
        .route("/auth/signup", post(signup))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/auth/password", post(change_password))
        .route("/auth/recover", post(recover))
        .route("/auth/recovery-code", post(recovery_code))
        .route("/auth/sessions", get(sessions_list))
        .route("/auth/sessions/end-others", post(sessions_end_others))
        .route("/auth/sessions/{id}", axum::routing::delete(sessions_end))
        .route("/auth/claim-owner", post(claim_owner))
        .route("/accounts/settings", get(settings_get).put(settings_put))
        .route("/users", get(users_list).post(users_create))
        .route("/users/{id}", axum::routing::patch(users_update).delete(users_delete))
        .route("/users/{id}/approve", post(users_approve))
        .route("/users/{id}/reject", post(users_reject))
        .route("/users/{id}/transfer-ownership", post(users_transfer))
        .route("/invites", get(invites_list).post(invites_create))
        .route("/invite-keys", post(invite_key_create))
        .route("/roles", get(roles_list).post(roles_save))
        .route("/roles/{id}", axum::routing::delete(roles_delete))
        .route("/users/{id}/custom-role", axum::routing::put(users_custom_role))
        .route("/users/{id}/roles", axum::routing::put(users_roles))
        .route("/roles/order", axum::routing::put(roles_order))
        .route("/invites/{code}", axum::routing::delete(invites_revoke))
        .route("/blocks", get(blocks_list).post(blocks_create))
        .route("/blocks/{id}", axum::routing::delete(blocks_lift))
        .route("/users/{id}/addresses", get(user_addresses))
}

/// The account routes the booru serves on its own port: signing in, up
/// and out, who one is, and one's own password. Managing accounts stays on
/// the management API.
pub fn public_router() -> axum::Router<SharedState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/auth/config", get(config))
        .route("/auth/login", post(login))
        .route("/auth/signup", post(signup))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/auth/password", post(change_password))
        .route("/auth/recover", post(recover))
        .route("/auth/recovery-code", post(recovery_code))
        .route("/auth/sessions", get(sessions_list))
        .route("/auth/sessions/end-others", post(sessions_end_others))
        .route("/auth/sessions/{id}", axum::routing::delete(sessions_end))
}

/// Paths anyone may call without a key or session.
pub fn is_open(path: &str) -> bool {
    ["/auth/config", "/auth/login", "/auth/signup", "/auth/logout", "/auth/recover"].iter().any(|p| path.ends_with(p)) || crate::identity::is_open(path)
}

pub fn actor(c: &Caller) -> Actor {
    Actor { role: c.role, name: c.name.clone(), user_id: c.user_id }
}

fn need(c: &Caller, role: Role) -> Result<(), ApiError> {
    if c.role.at_least(role) {
        Ok(())
    } else {
        Err(ApiError::forbidden(format!("this needs a {} or above", role.name())))
    }
}

/// The answer somebody who is kicked or banned gets, whatever they asked
/// for: 403 with what to tell them, and the block itself for a page that
/// wants to show the time counting down.
pub fn blocked_response(b: &Blocked) -> Response {
    let body = json!({ "error": hyrust_library::blocks::blocked_message(b, hyrust_core::now_ms()), "status": 403, "blocked": b });
    (StatusCode::FORBIDDEN, Json(body)).into_response()
}

/// Is whoever sent this request kicked or banned: their account, or the
/// address they come from? Also notes, now and then, the address a
/// signed-in account comes from (for "and their addresses"). The owner is
/// never kept out by an address.
pub async fn kept_out(
    state: &SharedState,
    caller: &Caller,
    peer: Option<std::net::SocketAddr>,
    headers: &HeaderMap,
) -> Option<Blocked> {
    let lib = &state.library;
    let now = hyrust_core::now_ms();
    let due = caller.user_id.filter(|u| lib.address_due(*u, now));
    // working out the address asks the library for the proxy settings, so
    // only when something will use it
    let ip = if due.is_some() || lib.any_address_blocked() {
        crate::identity::client_ip(state, peer, headers).await
    } else {
        None
    };
    if let (Some(user), Some(ip)) = (due, ip) {
        let lib = Arc::clone(lib);
        let _ = blocking(move || lib.saw_address(user, ip)).await;
    }
    lib.blocked(caller.user_id, ip.filter(|_| caller.role != Role::Owner))
}

/// The session token a request carries in the `hyrust_session` cookie.
pub fn cookie_token(headers: &HeaderMap) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).find_map(|v| {
        v.split(';').find_map(|kv| {
            let (k, val) = kv.trim().split_once('=')?;
            (k == COOKIE && !val.is_empty()).then(|| val.to_string())
        })
    })
}

pub fn session_cookie(state: &SharedState, token: &str, max_age_s: u64) -> HeaderValue {
    let secure = if state.config.secure_cookies { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_s}{secure}"))
        .unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// What the sign-in page needs to know: no secrets.
async fn config(State(state): State<SharedState>) -> ApiResult<Json<Value>> {
    let lib = Arc::clone(&state.library);
    let (s, has_owner) = blocking(move || Ok((lib.account_settings()?, lib.owner()?.is_some()))).await?;
    let oidc = crate::identity::public_oidc(&state).await;
    Ok(Json(json!({
        "oidc": oidc,
        "guest_browse": s.guest_browse,
        "signup_open": s.signup_open,
        "signup_approval": s.signup_approval,
        "signup_invites": s.signup_invites,
        "signup_enabled": s.signup_open || s.signup_approval || s.signup_invites,
        "has_owner": has_owner,
    })))
}

#[derive(Deserialize)]
pub struct Credentials {
    name: String,
    password: String,
    #[serde(default)]
    invite: Option<String>,
    /// What is signing in, for the account's list of devices ("Hyrust app
    /// on the study computer"). A browser sends none: its User-Agent is
    /// kept instead.
    #[serde(default)]
    device: Option<String>,
}

/// Who connected, when the server knows (it does not under test).
pub struct Peer(pub Option<std::net::SocketAddr>);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Peer {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut axum::http::request::Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Peer(parts.extensions.get::<axum::extract::ConnectInfo<crate::tls::PeerAddr>>().map(|c| c.0.0)))
    }
}

async fn login(State(state): State<SharedState>, peer: Peer, headers: HeaderMap, Json(body): Json<Credentials>) -> ApiResult<Response> {
    // Wrong passwords are counted, and guessing made to wait (see `guard`).
    let ip = crate::identity::client_ip(&state, peer.0, &headers).await;
    if let Err(wait) = state.guard.check(ip, &body.name, hyrust_core::now_ms()) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            format!("too many wrong passwords: try again {}", crate::guard::in_words(wait)),
        ));
    }
    let lib = Arc::clone(&state.library);
    let name = body.name.clone();
    let device = body.device.clone().filter(|d| !d.trim().is_empty()).or_else(|| headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).map(str::to_string)).unwrap_or_default();
    let out = blocking(move || {
        let (t, u) = lib.log_in(&body.name, &body.password)?;
        Ok((t, u, lib.account_settings()?.session_days as u64))
    })
    .await;
    let (token, user, days) = match out {
        Ok(v) => {
            state.guard.succeeded(ip, &name);
            // A kicked or banned account is told so, with the right password only.
            if let Some(b) = state.library.blocked(Some(v.1.id), None) {
                let (lib, token) = (Arc::clone(&state.library), v.0.clone());
                let _ = blocking(move || lib.log_out(&token)).await;
                return Ok(blocked_response(&b));
            }
            if let Some(ip) = ip {
                let (lib, id) = (Arc::clone(&state.library), v.1.id);
                let _ = blocking(move || lib.saw_address(id, ip)).await;
            }
            // what signed in and from where, for the account's list of devices
            let (lib, token, address) = (Arc::clone(&state.library), v.0.clone(), ip.map(|ip| ip.to_string()));
            let _ = blocking(move || lib.name_session(&token, &device, address)).await;
            v
        }
        Err(e) => {
            if e.status == StatusCode::UNAUTHORIZED {
                state.guard.failed(ip, &name, hyrust_core::now_ms());
            }
            return Err(e);
        }
    };
    let mut res = Json(json!({ "token": token, "user": user })).into_response();
    res.headers_mut().insert(header::SET_COOKIE, session_cookie(&state, &token, days * 86_400));
    Ok(res)
}

async fn signup(State(state): State<SharedState>, peer: Peer, headers: HeaderMap, Json(body): Json<Credentials>) -> ApiResult<Json<SignupOutcome>> {
    let ip = crate::identity::client_ip(&state, peer.0, &headers).await;
    if let Err(wait) = state.guard.signup(ip, hyrust_core::now_ms()) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            format!("too many sign-ups from here: try again {}", crate::guard::in_words(wait)),
        ));
    }
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.sign_up(&body.name, &body.password, body.invite.as_deref())).await?))
}

async fn logout(State(state): State<SharedState>, req: Request) -> ApiResult<Response> {
    let token = crate::auth::credential(&req).filter(|t| t.starts_with(hyrust_library::accounts::TOKEN_PREFIX));
    if let Some(t) = token {
        let lib = Arc::clone(&state.library);
        blocking(move || lib.log_out(&t)).await?;
    }
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, session_cookie(&state, "", 0));
    Ok(res)
}

async fn me(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Value>> {
    let user = match caller.user_id {
        Some(id) => {
            let lib = Arc::clone(&state.library);
            blocking(move || lib.user_info(id)).await?
        }
        None => None,
    };
    let kind = if caller.user_id.is_some() {
        "session"
    } else if caller.key_prefix.is_some() {
        "key"
    } else if caller.role == Role::Guest {
        "guest"
    } else {
        "local"
    };
    Ok(Json(json!({
        "kind": kind,
        "name": caller.name,
        "role": caller.role,
        "permissions": caller.permissions.iter().map(|p| p.name()).collect::<Vec<_>>(),
        "user": user,
    })))
}

#[derive(Deserialize)]
pub struct PasswordChange {
    old: String,
    new: String,
}

async fn change_password(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    req_headers: HeaderMap,
    Json(body): Json<PasswordChange>,
) -> ApiResult<StatusCode> {
    let id = caller.user_id.ok_or_else(|| ApiError::forbidden("sign in to an account to change its password"))?;
    let keep = cookie_token(&req_headers).or_else(|| {
        req_headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|s| s.strip_prefix("Bearer ")).map(|s| s.trim().to_string())
    });
    let lib = Arc::clone(&state.library);
    blocking(move || lib.change_password(id, &body.old, &body.new, keep.as_deref())).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The session token a request was sent with: its cookie, or its bearer.
fn own_token(headers: &HeaderMap) -> Option<String> {
    cookie_token(headers).or_else(|| headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|s| s.strip_prefix("Bearer ")).map(|s| s.trim().to_string()))
}

/// Where the signed-in account is signed in: its sessions, the newest
/// used first, the asking one marked.
async fn sessions_list(State(state): State<SharedState>, Extension(caller): Extension<Caller>, headers: HeaderMap) -> ApiResult<Json<Vec<hyrust_api_types::SessionInfo>>> {
    let id = caller.user_id.ok_or_else(|| ApiError::forbidden("sign in to an account to see where it is signed in"))?;
    let (lib, token) = (Arc::clone(&state.library), own_token(&headers));
    Ok(Json(blocking(move || lib.sessions_of(id, token.as_deref())).await?))
}

/// End one of the signed-in account's sessions: that device is signed
/// out, and needs the password to come back.
async fn sessions_end(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(session): Path<String>) -> ApiResult<StatusCode> {
    let id = caller.user_id.ok_or_else(|| ApiError::forbidden("sign in to an account to sign its devices out"))?;
    let lib = Arc::clone(&state.library);
    if blocking(move || lib.end_session(id, &session)).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::new(StatusCode::NOT_FOUND, "this account has no such session"))
    }
}

/// Sign the account out everywhere but here.
async fn sessions_end_others(State(state): State<SharedState>, Extension(caller): Extension<Caller>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let id = caller.user_id.ok_or_else(|| ApiError::forbidden("sign in to an account to sign its devices out"))?;
    let token = own_token(&headers).ok_or_else(|| ApiError::forbidden("this needs the session it is asked from"))?;
    let lib = Arc::clone(&state.library);
    let ended = blocking(move || lib.end_other_sessions(id, &token)).await?;
    Ok(Json(json!({ "ended": ended })))
}

#[derive(Deserialize)]
pub struct Recovery {
    name: String,
    code: String,
    password: String,
}

/// A forgotten password: the name and the account's recovery code set a
/// new one. Wrong codes are counted like wrong passwords (see `guard`).
/// Answers with the code that replaces the one just used.
async fn recover(State(state): State<SharedState>, peer: Peer, headers: HeaderMap, Json(body): Json<Recovery>) -> ApiResult<Json<serde_json::Value>> {
    let ip = crate::identity::client_ip(&state, peer.0, &headers).await;
    if let Err(wait) = state.guard.check(ip, &body.name, hyrust_core::now_ms()) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            format!("too many wrong tries: try again {}", crate::guard::in_words(wait)),
        ));
    }
    let lib = Arc::clone(&state.library);
    let name = body.name.clone();
    match blocking(move || lib.recover_account(&body.name, &body.code, &body.password)).await {
        Ok(code) => {
            state.guard.succeeded(ip, &name);
            Ok(Json(json!({ "recovery_code": code })))
        }
        Err(e) => {
            if e.status == StatusCode::UNAUTHORIZED {
                state.guard.failed(ip, &name, hyrust_core::now_ms());
            }
            Err(e)
        }
    }
}

#[derive(Deserialize)]
pub struct WithPassword {
    password: String,
}

/// A new recovery code for the signed-in account, shown this once.
async fn recovery_code(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<WithPassword>) -> ApiResult<Json<serde_json::Value>> {
    let id = caller.user_id.ok_or_else(|| ApiError::forbidden("sign in to an account to make its recovery code"))?;
    let lib = Arc::clone(&state.library);
    let code = blocking(move || lib.new_recovery_code(id, &body.password)).await?;
    Ok(Json(json!({ "recovery_code": code })))
}

#[derive(Deserialize)]
pub struct NewAccount {
    name: String,
    password: String,
    #[serde(default)]
    role: Option<Role>,
}

/// An invite key: an account for someone and the key they connect with.
async fn invite_key_create(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::NewInviteKey>,
) -> ApiResult<Json<hyrust_api_types::InviteKey>> {
    need(&caller, Role::Admin)?;
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    let inv = blocking(move || lib.invite_key(&a, &body.name, body.role.unwrap_or(Role::User))).await?;
    Ok(Json(hyrust_api_types::InviteKey { user_id: inv.user_id, name: inv.name, access_key: inv.access_key }))
}

/// `GET /roles`: the roles of the library's own making, and the pages
/// there are to choose from.
async fn roles_list(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<hyrust_api_types::RolesInfo>> {
    need(&caller, Role::Moderator)?;
    let may_edit = caller.role.at_least(Role::Admin);
    let lib = Arc::clone(&state.library);
    let roles = blocking(move || lib.custom_roles()).await?;
    let pages = hyrust_library::access::PAGES.iter().map(|(id, label, _)| (id.to_string(), label.to_string())).collect();
    Ok(Json(hyrust_api_types::RolesInfo { roles, pages, may_edit }))
}

/// `POST /roles`: make a role (id 0) or change one.
async fn roles_save(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::CustomRole>,
) -> ApiResult<Json<hyrust_api_types::CustomRole>> {
    need(&caller, Role::Admin)?;
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.save_custom_role(&a, body)).await?))
}

async fn roles_delete(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u32>) -> ApiResult<Json<serde_json::Value>> {
    need(&caller, Role::Admin)?;
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    let removed = blocking(move || lib.delete_custom_role(&a, id)).await?;
    Ok(Json(serde_json::json!({ "removed": removed })))
}

/// `PUT /users/{id}/custom-role`: give an account a role made here, or
/// take it away.
async fn users_custom_role(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
    Json(body): Json<hyrust_api_types::SetCustomRoleBody>,
) -> ApiResult<Json<UserInfo>> {
    need(&caller, Role::Admin)?;
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.set_custom_role(&a, id, body.role)).await?))
}

/// `PUT /users/{id}/roles`: the roles an account holds, set anew.
async fn users_roles(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
    Json(body): Json<hyrust_api_types::SetRolesBody>,
) -> ApiResult<Json<UserInfo>> {
    need(&caller, Role::Admin)?;
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.set_custom_roles(&a, id, &body.roles)).await?))
}

/// `PUT /roles/order`: every role in a new order, highest first.
async fn roles_order(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<hyrust_api_types::RoleOrderBody>,
) -> ApiResult<Json<Vec<hyrust_api_types::CustomRole>>> {
    need(&caller, Role::Admin)?;
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.reorder_custom_roles(&a, &body.order)).await?))
}

async fn claim_owner(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<NewAccount>,
) -> ApiResult<Json<UserInfo>> {
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    // the key that claimed is the new owner's from now on
    let tag = caller.key_tag.clone();
    Ok(Json(blocking(move || {
        let owner = lib.claim_owner(&a, &body.name, &body.password)?;
        match tag {
            Some(t) => lib.tie_key(&t, Some(owner.id))?,
            // claimed with no key (on this computer): settle whose the keys
            // are now, so a key made later is not taken for the owner's first
            None => lib.settle_key_ties()?,
        }
        Ok(owner)
    })
    .await?))
}

async fn settings_get(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<AccountSettings>> {
    need(&caller, Role::Moderator)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.account_settings()).await?))
}

async fn settings_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<AccountSettings>,
) -> ApiResult<Json<AccountSettings>> {
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.set_account_settings(&a, body)).await?))
}

async fn users_list(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<UserInfo>>> {
    need(&caller, Role::Moderator)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.users()).await?))
}

async fn users_create(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<NewAccount>,
) -> ApiResult<Json<UserInfo>> {
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.create_user(&a, &body.name, &body.password, body.role.unwrap_or(Role::User))).await?))
}

#[derive(Deserialize)]
pub struct UserPatch {
    #[serde(default)]
    role: Option<Role>,
    #[serde(default)]
    disabled: Option<bool>,
    #[serde(default)]
    password: Option<String>,
}

async fn users_update(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
    Json(body): Json<UserPatch>,
) -> ApiResult<Json<UserInfo>> {
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    let out = blocking(move || {
        // all of it, or none
        if body.password.is_some() && a.user_id == Some(id) {
            return Err(hyrust_library::LibraryError::Invalid("change your own password in your account's settings, with the one you have now".into()));
        }
        lib.may_change_user(&a, id, body.password.as_deref(), body.role, body.disabled)?;
        if let Some(p) = &body.password {
            lib.reset_password(&a, id, p)?;
        }
        if let Some(r) = body.role {
            lib.set_user_role(&a, id, r)?;
        }
        if let Some(d) = body.disabled {
            lib.set_user_disabled(&a, id, d)?;
        }
        lib.user_info(id)?.ok_or_else(|| hyrust_library::LibraryError::Invalid(format!("no account {id}")))
    })
    .await?;
    Ok(Json(out))
}

async fn users_delete(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u32>) -> ApiResult<StatusCode> {
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    blocking(move || lib.delete_user(&a, id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn users_approve(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u32>) -> ApiResult<Json<UserInfo>> {
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.approve_user(&a, id)).await?))
}

async fn users_reject(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(id): Path<u32>) -> ApiResult<StatusCode> {
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    blocking(move || lib.reject_user(&a, id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Ownership is not passed on from the apps (the owner, 2026-12-09: the
/// owner's role is "permanent, non transferable, non removable"). The
/// command line on the server's own machine still can, to recover a lost
/// owner's account.
async fn users_transfer(Path(_id): Path<u32>) -> ApiResult<Json<UserInfo>> {
    Err(ApiError::forbidden("ownership stays with the account that claimed the library; only the command line on the server's machine passes it on"))
}

async fn invites_list(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<InviteInfo>>> {
    need(&caller, Role::Admin)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.invites()).await?))
}

async fn invites_create(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<NewInvite>,
) -> ApiResult<Json<InviteInfo>> {
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.create_invite(&a, &body)).await?))
}

async fn invites_revoke(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(code): Path<String>) -> ApiResult<StatusCode> {
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    let gone = blocking(move || lib.revoke_invite(&a, &code)).await?;
    Ok(if gone { StatusCode::NO_CONTENT } else { StatusCode::NOT_FOUND })
}

// Kicks and bans

async fn blocks_list(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<Vec<BlockInfo>>> {
    need(&caller, Role::Moderator)?;
    let lib = Arc::clone(&state.library);
    let admin = caller.role.at_least(Role::Admin);
    let mut list = blocking(move || lib.blocks()).await?;
    // Addresses are for admins: a moderator sees that there are some.
    if !admin {
        for b in &mut list {
            b.addresses = b
                .addresses
                .iter()
                .map(|_| "an address".to_string())
                .collect();
        }
    }
    Ok(Json(list))
}

async fn blocks_create(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    peer: Peer,
    headers: HeaderMap,
    Json(body): Json<NewBlock>,
) -> ApiResult<Json<BlockInfo>> {
    let a = actor(&caller);
    let ip = crate::identity::client_ip(&state, peer.0, &headers).await;
    let lib = Arc::clone(&state.library);
    Ok(Json(
        blocking(move || lib.create_block(&a, ip, &body)).await?,
    ))
}

async fn blocks_lift(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u64>,
) -> ApiResult<Json<BlockInfo>> {
    let a = actor(&caller);
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.lift_block(&a, id)).await?))
}

/// The addresses an account lately connected from: what "and their
/// addresses" would block.
async fn user_addresses(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<u32>,
) -> ApiResult<Json<Vec<String>>> {
    need(&caller, Role::Admin)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.addresses_of(id)).await?))
}
