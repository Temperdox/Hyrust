//! Where accounts come from besides signing up here (see
//! `hyrust_library::identity`): the owner's settings, the sync endpoint,
//! trusted proxy headers, and OpenID Connect sign-in.
//!
//! OpenID Connect is the authorization code flow with PKCE. The ID token
//! comes straight from the provider's token endpoint over TLS, which the
//! spec (Core 3.1.3.7) accepts in place of checking its signature, so no
//! JWT signature code is needed; its issuer, audience, expiry and nonce are
//! still checked. Groups come from the ID token, or from the userinfo
//! endpoint when the token lacks them.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Extension, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use base64ct::{Base64UrlUnpadded, Encoding};
use hyrust_api_types::{IdentitySettings, OidcIdentity, SyncReport, SyncRequest};
use hyrust_core::{UserSource, UserStatus, now_ms};
use hyrust_library::accounts::SessionUser;
use hyrust_library::identity::{ip_trusted, role_from_groups};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{ApiError, ApiResult, Caller, SharedState, blocking};

pub fn router() -> axum::Router<SharedState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/accounts/identity", get(settings_get).put(settings_put))
        .route("/accounts/sync", post(sync))
        .route("/auth/oidc/start", get(oidc_start))
        .route("/auth/oidc/callback", get(oidc_callback))
}

/// The OpenID Connect routes are open: the provider sends people back
/// without a key.
pub fn is_open(path: &str) -> bool {
    path.ends_with("/auth/oidc/start") || path.ends_with("/auth/oidc/callback")
}

async fn settings_get(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<IdentitySettings>> {
    if caller.role != hyrust_core::Role::Owner {
        return Err(ApiError::forbidden("only the owner sees where accounts come from"));
    }
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.identity_settings()).await?))
}

async fn settings_put(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<IdentitySettings>,
) -> ApiResult<Json<IdentitySettings>> {
    let a = crate::accounts::actor(&caller);
    let lib = Arc::clone(&state.library);
    let out = blocking(move || lib.set_identity_settings(&a, body)).await?;
    forget_discovery();
    Ok(Json(out))
}

/// Another service pushing accounts and roles, with the key the owner
/// registered for it.
async fn sync(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<SyncRequest>) -> ApiResult<Json<SyncReport>> {
    let prefix = caller.key_prefix.clone();
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.sync_users(prefix.as_deref(), &body)).await?))
}

// Trusted proxy headers

/// The account a trusted proxy names in this request's headers, if the
/// owner trusts proxies and the request comes from one. Errors when the
/// proxy names someone the group map refuses.
/// The address a request came from, for counting wrong passwords: the
/// peer, or, when the peer is a proxy the owner listed as trusted, the
/// address that proxy says it took the request from.
pub async fn client_ip(state: &SharedState, peer: Option<SocketAddr>, headers: &HeaderMap) -> Option<std::net::IpAddr> {
    let peer = peer?;
    let lib = Arc::clone(&state.library);
    if let Ok(settings) = blocking(move || lib.identity_settings_secret()).await
        && settings.proxy.enabled
        && ip_trusted(peer.ip(), &settings.proxy.trusted)
        && let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|v| v.trim().parse().ok())
    {
        return Some(ip);
    }
    Some(peer.ip())
}

pub async fn proxy_user(state: &SharedState, peer: Option<SocketAddr>, headers: &HeaderMap) -> Result<Option<SessionUser>, ApiError> {
    let Some(peer) = peer else { return Ok(None) };
    let lib = Arc::clone(&state.library);
    let settings = blocking(move || lib.identity_settings_secret()).await?;
    let p = settings.proxy;
    if !p.enabled || !ip_trusted(peer.ip(), &p.trusted) {
        return Ok(None);
    }
    let Some(name) = headers.get(p.user_header.as_str()).and_then(|v| v.to_str().ok()).map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let groups: Vec<String> = headers
        .get(p.groups_header.as_str())
        .and_then(|v| v.to_str().ok())
        .map(|g| g.split([',', '|']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
        .unwrap_or_default();
    let Some(role) = role_from_groups(&p.roles, &groups) else {
        return Err(ApiError::forbidden(format!("{name} is not in a group allowed here")));
    };
    let lib = Arc::clone(&state.library);
    let name = name.to_string();
    let (id, rec) = blocking(move || lib.external_user(UserSource::Proxy { name: name.clone() }, &name, role, None)).await?;
    if rec.status != UserStatus::Active {
        return Err(ApiError::forbidden("this account is disabled"));
    }
    let permissions = hyrust_library::accounts::effective_permissions(&rec);
    Ok(Some(SessionUser { id, name: rec.name, role: rec.role, permissions, sees: None, pages: None }))
}

// OpenID Connect

#[derive(Clone, Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    userinfo_endpoint: Option<String>,
}

struct Pending {
    verifier: String,
    nonce: String,
    return_to: String,
    /// The redirect URI this sign-in used (the management app's or the
    /// booru's); the token exchange must name the same one.
    redirect_uri: String,
    created: Instant,
}

static PENDING: LazyLock<Mutex<HashMap<String, Pending>>> = LazyLock::new(Default::default);
static DISCOVERY: LazyLock<Mutex<Option<(String, Discovery, Instant)>>> = LazyLock::new(Default::default);
const PENDING_TTL: Duration = Duration::from_secs(600);
const DISCOVERY_TTL: Duration = Duration::from_secs(3600);

fn forget_discovery() {
    *DISCOVERY.lock().expect("discovery lock") = None;
}

fn random_b64(n: usize) -> String {
    let bytes: Vec<u8> = (0..n).map(|_| rand::random::<u8>()).collect();
    Base64UrlUnpadded::encode_string(&bytes)
}

fn failure(status: StatusCode, msg: &str) -> Response {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Sign-in failed</title>\
         <body style=\"font-family:system-ui;max-width:520px;margin:12vh auto;padding:0 16px\">\
         <h2>Sign-in failed</h2><p>{}</p><p><a href=\"/\">Back</a></p>",
        msg.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    );
    (status, Html(body)).into_response()
}

async fn discover(o: &OidcIdentity) -> Result<Discovery, String> {
    if let Some((iss, d, at)) = DISCOVERY.lock().expect("discovery lock").clone()
        && iss == o.issuer
        && at.elapsed() < DISCOVERY_TTL
    {
        return Ok(d);
    }
    let client = hyrust_net::identity_client(&o.ca_pem).map_err(|e| e.to_string())?;
    let url = format!("{}/.well-known/openid-configuration", o.issuer);
    let d: Discovery = client
        .get(&url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("could not read {url}: {e}"))?
        .json()
        .await
        .map_err(|e| format!("{url} is not a discovery document: {e}"))?;
    if d.issuer.trim_end_matches('/') != o.issuer {
        return Err(format!("the provider calls itself {:?}, not {:?}", d.issuer, o.issuer));
    }
    *DISCOVERY.lock().expect("discovery lock") = Some((o.issuer.clone(), d.clone(), Instant::now()));
    Ok(d)
}

fn redirect_uri(o: &OidcIdentity) -> String {
    format!("{}/api/v1/auth/oidc/callback", o.public_url)
}

/// Where the booru's single sign-on comes back to, if it has an address.
fn booru_redirect_uri(o: &OidcIdentity) -> Option<String> {
    (!o.booru_url.is_empty()).then(|| format!("{}/auth/oidc/callback", o.booru_url))
}

/// Which app a sign-in starts from, so it comes back there.
#[derive(Clone, Copy)]
pub enum App {
    Manage,
    Booru,
}

/// Only paths on this server, so the sign-in cannot be bent into an open
/// redirect.
fn safe_return(r: Option<&str>) -> String {
    match r.map(str::trim) {
        Some(p) if p.starts_with('/') && !p.starts_with("//") && !p.contains('\\') => p.to_string(),
        _ => "/".into(),
    }
}

#[derive(Deserialize)]
pub struct StartQuery {
    #[serde(default, rename = "return")]
    return_to: Option<String>,
}

async fn oidc_start(State(state): State<SharedState>, Query(q): Query<StartQuery>) -> Response {
    start(state, q, App::Manage).await
}

/// The booru's sign-in start (mounted at `/auth/oidc/start` on its port).
pub async fn booru_oidc_start(State(state): State<SharedState>, Query(q): Query<StartQuery>) -> Response {
    start(state, q, App::Booru).await
}

/// The booru's callback: the same as the management app's.
pub async fn booru_oidc_callback(state: State<SharedState>, q: Query<CallbackQuery>) -> Response {
    oidc_callback(state, q).await
}

async fn start(state: SharedState, q: StartQuery, app: App) -> Response {
    let lib = Arc::clone(&state.library);
    let settings = match blocking(move || lib.identity_settings_secret()).await {
        Ok(s) => s,
        Err(e) => return failure(StatusCode::INTERNAL_SERVER_ERROR, &e.message),
    };
    let o = settings.oidc;
    if !o.enabled {
        return failure(StatusCode::NOT_FOUND, "Single sign-on is not set up here.");
    }
    let redirect = match app {
        App::Manage => redirect_uri(&o),
        App::Booru => match booru_redirect_uri(&o) {
            Some(r) => r,
            None => return failure(StatusCode::NOT_FOUND, "Single sign-on needs the booru's address in the sign-in services settings."),
        },
    };
    let d = match discover(&o).await {
        Ok(d) => d,
        Err(e) => return failure(StatusCode::BAD_GATEWAY, &e),
    };
    let state_id = random_b64(18);
    let verifier = random_b64(32);
    let nonce = random_b64(18);
    let challenge = Base64UrlUnpadded::encode_string(&Sha256::digest(verifier.as_bytes()));
    {
        let mut p = PENDING.lock().expect("pending lock");
        p.retain(|_, v| v.created.elapsed() < PENDING_TTL);
        p.insert(
            state_id.clone(),
            Pending { verifier, nonce: nonce.clone(), return_to: safe_return(q.return_to.as_deref()), redirect_uri: redirect.clone(), created: Instant::now() },
        );
    }
    let mut url = match url::Url::parse(&d.authorization_endpoint) {
        Ok(u) => u,
        Err(e) => return failure(StatusCode::BAD_GATEWAY, &format!("the provider's authorization endpoint is not a URL: {e}")),
    };
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", o.client_id.trim())
        .append_pair("redirect_uri", &redirect)
        .append_pair("scope", o.scopes.trim())
        .append_pair("state", &state_id)
        .append_pair("nonce", &nonce)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    Redirect::to(url.as_str()).into_response()
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    id_token: String,
    #[serde(default)]
    access_token: Option<String>,
}

/// The claims in an ID token's payload (its signature is not checked: the
/// token came straight from the token endpoint over TLS).
pub fn id_token_claims(token: &str) -> Result<Value, String> {
    let payload = token.split('.').nth(1).ok_or("the ID token is not a JWT")?;
    let bytes = Base64UrlUnpadded::decode_vec(payload.trim_end_matches('=')).map_err(|_| "the ID token is not base64url")?;
    serde_json::from_slice(&bytes).map_err(|_| "the ID token's claims are not JSON".to_string())
}

/// Issuer, audience, expiry and nonce, as Core 3.1.3.7 asks.
pub fn check_claims(c: &Value, issuer: &str, client_id: &str, nonce: &str, now_s: u64) -> Result<(), String> {
    if c["iss"].as_str().map(|s| s.trim_end_matches('/')) != Some(issuer.trim_end_matches('/')) {
        return Err("the ID token is from another issuer".into());
    }
    let aud_ok = match &c["aud"] {
        Value::String(a) => a == client_id,
        Value::Array(v) => v.iter().any(|a| a.as_str() == Some(client_id)),
        _ => false,
    };
    if !aud_ok {
        return Err("the ID token is for another client".into());
    }
    if c["exp"].as_u64().is_none_or(|e| e + 60 < now_s) {
        return Err("the ID token has expired".into());
    }
    if c["nonce"].as_str() != Some(nonce) {
        return Err("the ID token does not answer this sign-in".into());
    }
    if c["sub"].as_str().is_none_or(str::is_empty) {
        return Err("the ID token names nobody".into());
    }
    Ok(())
}

/// A claim's groups: a list of strings, or one string split on spaces or
/// commas.
pub fn claim_groups(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Value::String(s) => s.split([' ', ',']).filter(|x| !x.is_empty()).map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

async fn oidc_callback(State(state): State<SharedState>, Query(q): Query<CallbackQuery>) -> Response {
    if let Some(e) = q.error {
        return failure(StatusCode::UNAUTHORIZED, &format!("The provider said: {e} {}", q.error_description.unwrap_or_default()));
    }
    let (Some(code), Some(state_id)) = (q.code, q.state) else {
        return failure(StatusCode::BAD_REQUEST, "The provider sent no code.");
    };
    let Some(pending) = PENDING.lock().expect("pending lock").remove(&state_id).filter(|p| p.created.elapsed() < PENDING_TTL) else {
        return failure(StatusCode::BAD_REQUEST, "This sign-in has expired or was already used. Try again.");
    };
    let lib = Arc::clone(&state.library);
    let o = match blocking(move || lib.identity_settings_secret()).await {
        Ok(s) if s.oidc.enabled => s.oidc,
        Ok(_) => return failure(StatusCode::NOT_FOUND, "Single sign-on is not set up here."),
        Err(e) => return failure(StatusCode::INTERNAL_SERVER_ERROR, &e.message),
    };
    let d = match discover(&o).await {
        Ok(d) => d,
        Err(e) => return failure(StatusCode::BAD_GATEWAY, &e),
    };
    let client = match hyrust_net::identity_client(&o.ca_pem) {
        Ok(c) => c,
        Err(e) => return failure(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", pending.redirect_uri.as_str()),
        ("client_id", o.client_id.trim()),
        ("client_secret", o.client_secret.as_str()),
        ("code_verifier", pending.verifier.as_str()),
    ];
    let body = form.iter().map(|(k, v)| format!("{k}={}", url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>())).collect::<Vec<_>>().join("&");
    let tokens: TokenResponse = match client
        .post(&d.token_endpoint)
        .header(header::CONTENT_TYPE.as_str(), "application/x-www-form-urlencoded")
        .header(header::ACCEPT.as_str(), "application/json")
        .body(body)
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => match r.json().await {
            Ok(t) => t,
            Err(e) => return failure(StatusCode::BAD_GATEWAY, &format!("The provider's token answer was unreadable: {e}")),
        },
        Ok(r) => {
            let status = r.status();
            let text = r.text().await.unwrap_or_default();
            return failure(StatusCode::BAD_GATEWAY, &format!("The provider refused the code ({status}): {}", text.chars().take(300).collect::<String>()));
        }
        Err(e) => return failure(StatusCode::BAD_GATEWAY, &format!("Could not reach the provider: {e}")),
    };
    let mut claims = match id_token_claims(&tokens.id_token) {
        Ok(c) => c,
        Err(e) => return failure(StatusCode::BAD_GATEWAY, &e),
    };
    if let Err(e) = check_claims(&claims, &d.issuer, o.client_id.trim(), &pending.nonce, now_ms() / 1000) {
        return failure(StatusCode::UNAUTHORIZED, &e);
    }
    // Groups and names may live only behind the userinfo endpoint.
    if (claims[o.groups_claim.as_str()].is_null() || claims[o.username_claim.as_str()].is_null())
        && let (Some(ui), Some(at)) = (&d.userinfo_endpoint, &tokens.access_token)
        && let Ok(r) = client.get(ui).bearer_auth(at).send().await
        && let Ok(extra) = r.json::<Value>().await
        && extra["sub"] == claims["sub"]
        && let (Some(c), Some(e)) = (claims.as_object_mut(), extra.as_object())
    {
        for (k, v) in e {
            c.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    let subject = claims["sub"].as_str().unwrap_or_default().to_string();
    let name = [o.username_claim.as_str(), "preferred_username", "email", "name"]
        .iter()
        .find_map(|k| claims[*k].as_str().filter(|s| !s.trim().is_empty()))
        .unwrap_or(&subject)
        .to_string();
    let groups = claim_groups(&claims[o.groups_claim.as_str()]);
    let Some(role) = role_from_groups(&o.roles, &groups) else {
        return failure(StatusCode::FORBIDDEN, &format!("{name} is not in a group allowed here."));
    };
    let lib = Arc::clone(&state.library);
    let issuer = d.issuer.clone();
    let signed_in = blocking(move || {
        let (id, mut rec) = lib.external_user(UserSource::Oidc { issuer, subject }, &name, role, None)?;
        if rec.status != UserStatus::Active {
            return Ok(None);
        }
        let now = now_ms();
        rec.last_login_ms = Some(now);
        let token = lib.start_session(id, &rec, now)?;
        Ok(Some((token, lib.account_settings()?.session_days as u64)))
    })
    .await;
    match signed_in {
        Ok(Some((token, days))) => {
            let mut res = Redirect::to(&pending.return_to).into_response();
            res.headers_mut().insert(header::SET_COOKIE, crate::accounts::session_cookie(&state, &token, days * 86_400));
            res
        }
        Ok(None) => failure(StatusCode::FORBIDDEN, "This account is disabled."),
        Err(e) => failure(StatusCode::INTERNAL_SERVER_ERROR, &e.message),
    }
}

/// For the sign-in page: whether to offer the single sign-on button.
pub async fn public_oidc(state: &SharedState) -> Value {
    let lib = Arc::clone(&state.library);
    match blocking(move || lib.identity_settings()).await {
        Ok(s) if s.oidc.enabled => json!({ "enabled": true, "label": s.oidc.label, "booru": !s.oidc.booru_url.is_empty() }),
        _ => json!({ "enabled": false }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(claims: Value) -> String {
        format!("e30.{}.sig", Base64UrlUnpadded::encode_string(claims.to_string().as_bytes()))
    }

    #[test]
    fn id_token_checks() {
        let good = json!({"iss": "https://id.example/", "aud": ["hyrust", "other"], "exp": 2_000, "nonce": "n1", "sub": "abc"});
        let c = id_token_claims(&token(good.clone())).unwrap();
        assert!(check_claims(&c, "https://id.example", "hyrust", "n1", 1_000).is_ok());
        assert!(check_claims(&c, "https://evil.example", "hyrust", "n1", 1_000).is_err());
        assert!(check_claims(&c, "https://id.example", "someone-else", "n1", 1_000).is_err());
        assert!(check_claims(&c, "https://id.example", "hyrust", "n2", 1_000).is_err(), "replayed");
        assert!(check_claims(&c, "https://id.example", "hyrust", "n1", 3_000).is_err(), "expired");
        assert!(id_token_claims("not-a-jwt").is_err());
        assert_eq!(claim_groups(&json!(["a", "b"])), ["a", "b"]);
        assert_eq!(claim_groups(&json!("a b,c")), ["a", "b", "c"]);
    }

    #[test]
    fn returns_stay_on_this_server() {
        assert_eq!(safe_return(Some("/booru?x=1")), "/booru?x=1");
        assert_eq!(safe_return(Some("//evil.example")), "/");
        assert_eq!(safe_return(Some("https://evil.example")), "/");
        assert_eq!(safe_return(Some("/\\evil")), "/");
        assert_eq!(safe_return(None), "/");
    }
}
