//! Access-key authentication.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use hyrust_core::{Permission, Role};
use hyrust_library::visibility::View;

use crate::{ApiError, SharedState};

pub const HEADER: &str = "hyrust-access-key";

/// Who is calling and what they may do. Inserted into request extensions.
#[derive(Clone, Debug)]
pub struct Caller {
    pub name: String,
    pub permissions: Vec<Permission>,
    /// Their standing: an account's role, a guest, or a bot (a key of
    /// its own).
    pub role: Role,
    /// What they may see: whose content rules apply, and tags of their
    /// own that are hidden too (see `hyrust_library::visibility`). An
    /// account's follows its role; a key's is set on the key.
    pub view: View,
    /// The booru pages a role of the library's own making lets them
    /// open, in place of what their rank may (`hyrust_library::roles`).
    pub pages: Option<Vec<String>>,
    /// The first eight hex characters of the key, for rules naming keys.
    pub key_prefix: Option<String>,
    /// The first sixteen, which tie a key to an account (`key_accounts`).
    pub key_tag: Option<String>,
    /// What the client called itself in `Hyrust-Client` (`hyrust-mcp/0.1.0`).
    pub client: Option<String>,
    /// The signed-in account, for callers with a session.
    pub user_id: Option<u32>,
    /// The person at a Hyrust that takes no sign-in. There is no account,
    /// but the booru still keeps a profile for them (`social::keeper`).
    pub local: bool,
}

impl Caller {
    pub fn local() -> Self {
        Self {
            name: "local".into(),
            permissions: Permission::ALL.to_vec(),
            // The library's own machine with auth off: as the owner.
            role: Role::Owner,
            view: View::of(Role::Owner),
            pages: None,
            key_prefix: None,
            key_tag: None,
            client: None,
            user_id: None,
            local: true,
        }
    }

    /// Someone not signed in, browsing the booru when the owner allows it.
    pub fn guest() -> Self {
        Self {
            name: "guest".into(),
            permissions: hyrust_library::accounts::role_permissions(Role::Guest),
            role: Role::Guest,
            view: View::of(Role::Guest),
            pages: None,
            key_prefix: None,
            key_tag: None,
            client: None,
            user_id: None,
            local: false,
        }
    }

    pub fn from_session(u: hyrust_library::accounts::SessionUser) -> Self {
        Self {
            name: u.name,
            permissions: u.permissions,
            role: u.role,
            view: u.sees.as_ref().map_or(View::of(u.role), View::from_sees),
            pages: u.pages,
            key_prefix: None,
            key_tag: None,
            client: None,
            user_id: Some(u.id),
            local: false,
        }
    }

    /// Is this an AI agent, or does the request say its tags are a model's?
    pub fn tag_actor(&self, source: Option<&str>) -> Option<String> {
        let is_ai = source.is_some_and(|s| s.eq_ignore_ascii_case("ai")) || self.client.as_deref().is_some_and(|c| c.starts_with("hyrust-mcp"));
        is_ai.then(|| format!("ai:{}", self.name))
    }

    pub fn anonymous() -> Self {
        Self {
            name: "anonymous".into(),
            permissions: Vec::new(),
            role: Role::Guest,
            view: View::of(Role::Guest),
            pages: None,
            key_prefix: None,
            key_tag: None,
            client: None,
            user_id: None,
            local: false,
        }
    }

    /// A key's caller: the account it belongs to, if it belongs to one
    /// (its name, role and id, with what both may do), else the key itself.
    pub fn from_key(key: &str, h: hyrust_library::key_accounts::KeyHolder) -> Self {
        let mut c = Self::from_record(key, h.record, h.hide);
        if h.keeper {
            // no owner yet: the key that sees everything keeps the library
            c.role = Role::Admin;
        }
        if let Some(role) = h.staff {
            // from before keys were bots: it stands as it did
            c.role = role;
        }
        if let Some(u) = h.account {
            c.view = u.sees.as_ref().map_or(View::of(u.role), View::from_sees);
            (c.name, c.role, c.permissions, c.user_id, c.pages) = (u.name, u.role, u.permissions, Some(u.id), u.pages);
        }
        c
    }

    /// A key of its own: a bot. What it may do is its permissions; what
    /// it may see is the level kept in its record (where a role used to
    /// be) and `hide`, the tags of its own.
    pub fn from_record(key: &str, r: hyrust_core::AccessKeyRecord, hide: Vec<String>) -> Self {
        Self {
            name: r.name,
            permissions: r.permissions,
            role: Role::Bot,
            view: View { level: r.role, hide },
            pages: None,
            key_prefix: Some(key.trim().to_ascii_lowercase().chars().take(8).collect()),
            key_tag: Some(key.trim().to_ascii_lowercase().chars().take(16).collect()),
            client: None,
            user_id: None,
            local: false,
        }
    }

    pub fn require(&self, p: Permission) -> Result<(), ApiError> {
        if self.permissions.contains(&p) {
            Ok(())
        } else {
            Err(ApiError::forbidden(format!(
                "{} lacks the {:?} permission",
                if self.user_id.is_some() { "this account" } else if self.role == Role::Guest { "a guest" } else { "this key" },
                p.label()
            )))
        }
    }
}

/// With sign-in off, every request is the owner's, so a page from some
/// other site must not be able to make them through the owner's browser.
/// Only called with sign-in off (the server then listens on loopback
/// alone). Refused:
/// - a request sent to any name but this computer's own (`Host` not
///   localhost or a loopback address, nor the host of an origin the owner
///   allowed): a site whose name was made to point at 127.0.0.1 (DNS
///   rebinding) sends its own name there, and would otherwise count as
///   the server's own page;
/// - a cross-site request (`Origin`, which browsers add) from anything but
///   this computer's own pages (any port: the booru, a dev server),
///   browser extensions and origins the owner allowed.
///
/// Requests without `Origin` sent to this computer's name pass (the app's
/// own page loads, the CLI, scripts). `X-Forwarded-Host` counts for
/// nothing: no proxy belongs in front of a server without sign-in.
pub(crate) fn foreign_origin(headers: &axum::http::HeaderMap, allowed: &[String]) -> bool {
    let host_of = |authority: &str| -> String {
        let a = authority.trim();
        let host = if let Some(end) = a.strip_prefix('[').and_then(|r| r.find(']')) {
            &a[1..=end]
        } else {
            a.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map(|(h, _)| h).unwrap_or(a)
        };
        host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase()
    };
    let local = |host: &str| host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
    let allowed_hosts = || allowed.iter().filter_map(|a| a.trim().split_once("://").map(|(_, rest)| host_of(rest.trim_end_matches('/'))));
    if let Some(sent_to) = headers.get(axum::http::header::HOST).and_then(|v| v.to_str().ok()) {
        let to = host_of(sent_to);
        if !local(&to) && !allowed_hosts().any(|h| h == to) {
            return true;
        }
    }
    let Some(origin) = headers.get(axum::http::header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let origin = origin.trim().trim_end_matches('/');
    if allowed.iter().any(|a| a.trim().trim_end_matches('/').eq_ignore_ascii_case(origin)) {
        return false;
    }
    let Some((scheme, rest)) = origin.split_once("://") else {
        // "null": a sandboxed frame or a local file
        return true;
    };
    if scheme.ends_with("-extension") {
        return false;
    }
    !local(&host_of(rest))
}

/// CORS layer for API routers. Under `--no-auth`, `X-Forwarded-Host` is
/// omitted from allowed headers so browser preflights cannot spoof proxy headers.
pub(crate) fn cors(no_auth: bool, extra_headers: &[axum::http::HeaderName]) -> tower_http::cors::CorsLayer {
    use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, HeaderName};
    use tower_http::cors::{AllowOrigin, Any, CorsLayer};
    if !no_auth {
        return CorsLayer::permissive();
    }
    let mut headers = vec![
        AUTHORIZATION,
        CONTENT_TYPE,
        HeaderName::from_static(HEADER),
        HeaderName::from_static("hyrust-client"),
    ];
    headers.extend(extra_headers.iter().cloned());
    CorsLayer::new()
        .allow_origin(AllowOrigin::mirror_request())
        .allow_methods(Any)
        .allow_headers(headers)
}

/// The credential: an access key or a session token (`hys_…`), from (in
/// order) `Hyrust-Access-Key`, `Authorization: Bearer`, `?access_key=`, or
/// the `hyrust_session` cookie.
pub fn credential(req: &Request) -> Option<String> {
    key_from(req).or_else(|| crate::accounts::cookie_token(req.headers()))
}

fn key_from(req: &Request) -> Option<String> {
    if let Some(v) = req.headers().get(HEADER)
        && let Ok(s) = v.to_str()
    {
        return Some(s.trim().to_string());
    }
    if let Some(v) = req.headers().get(axum::http::header::AUTHORIZATION)
        && let Ok(s) = v.to_str()
        && let Some(token) = s
            .trim()
            .strip_prefix("Bearer ")
            .or_else(|| s.trim().strip_prefix("bearer "))
    {
        return Some(token.trim().to_string());
    }
    req.uri().query().and_then(|q| {
        q.split('&')
            .find_map(|kv| kv.strip_prefix("access_key=").map(|v| v.to_string()))
    })
}

async fn guests_allowed(state: &SharedState) -> Result<bool, ApiError> {
    let lib = std::sync::Arc::clone(&state.library);
    let s = tokio::task::spawn_blocking(move || lib.account_settings())
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(s.guest_browse)
}

/// With sign-in on: a change asked for by a page of another site, through
/// the browser of someone signed in here, is refused.
pub(crate) fn refuse_other_sites(state: &SharedState, req: &Request) -> Result<(), ApiError> {
    if !state.config.no_auth && key_from(req).is_none() && crate::safe_headers::from_another_site(req.method(), req.headers(), &state.config.allowed_origins) {
        return Err(ApiError::forbidden(crate::safe_headers::ANOTHER_SITE));
    }
    Ok(())
}

pub async fn authenticate(
    State(state): State<SharedState>,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let path = req.uri().path().to_string();
    // `/ports` as the management API's layer sees it (inside `/api/v1`),
    // the full path as the booru's does
    let open = path.ends_with("/version") || path == "/ports" || path.ends_with("/api/v1/ports") || path == "/server/prove" || path.ends_with("/api/v1/server/prove") || crate::accounts::is_open(&path);
    // Guests may browse the booru, never the rest of the API.
    let booru = path.contains("/hybooru/");
    let peer = req.extensions().get::<axum::extract::ConnectInfo<crate::tls::PeerAddr>>().map(|c| c.0.0);
    refuse_other_sites(&state, &req)?;
    let caller = if state.config.no_auth {
        if foreign_origin(req.headers(), &state.config.allowed_origins) {
            return Err(ApiError::forbidden(
                "this Hyrust takes no sign-in, so it only answers its own pages: a page from another site may not use it (hyrustd --allow-origin lets one in)",
            ));
        }
        Caller::local()
    } else if let Some(u) = crate::identity::proxy_user(&state, peer, req.headers()).await? {
        // A trusted reverse proxy has already signed this person in.
        Caller::from_session(u)
    } else if let Some(token) = credential(&req).filter(|c| c.starts_with(hyrust_library::accounts::TOKEN_PREFIX)) {
        let lib = std::sync::Arc::clone(&state.library);
        let user = tokio::task::spawn_blocking(move || lib.session_user(&token))
            .await
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
        match user {
            Some(u) => Caller::from_session(u),
            None if open => Caller::anonymous(),
            None if booru && guests_allowed(&state).await? => Caller::guest(),
            None => return Err(ApiError::new(StatusCode::UNAUTHORIZED, "signed out: sign in again")),
        }
    } else if let Some(key) = key_from(&req) {
        let lib = std::sync::Arc::clone(&state.library);
        let presented = key.clone();
        let record = tokio::task::spawn_blocking(move || lib.key_holder(&presented))
            .await
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
        match record {
            Some(r) => {
                let c = Caller::from_key(&key, r);
                if let Some(p) = &c.key_prefix {
                    state.metrics.saw_key(p);
                }
                c
            }
            None if open => Caller::anonymous(),
            None => {
                return Err(ApiError::new(
                    StatusCode::UNAUTHORIZED,
                    "invalid access key",
                ));
            }
        }
    } else if open {
        Caller::anonymous()
    } else if booru && guests_allowed(&state).await? {
        Caller::guest()
    } else {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "missing Hyrust-Access-Key header",
        ));
    };
    if !state.config.no_auth
        && let Some(b) = crate::accounts::kept_out(&state, &caller, peer, req.headers()).await
    {
        return Ok(crate::accounts::blocked_response(&b));
    }
    let mut caller = caller;
    // Like a guest, an unverified account browses the booru and never the
    // rest of the API (its own account routes ask for no permission).
    if caller.role == Role::Unverified && !booru {
        caller.permissions.clear();
    }
    caller.client = req.headers().get("hyrust-client").and_then(|v| v.to_str().ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if booru {
        crate::access::gate(&state, &caller, &path).await?;
    }
    crate::presence::seen(&state, &caller);
    req.extensions_mut().insert(caller);
    Ok(next.run(req).await)
}

#[cfg(test)]
mod origin_tests {
    use super::foreign_origin;
    use axum::http::HeaderMap;

    fn h(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut m = HeaderMap::new();
        for (k, v) in pairs {
            m.insert(*k, v.parse().unwrap());
        }
        m
    }

    #[test]
    fn an_allowed_origin_lets_its_name_in() {
        let allowed = vec!["http://nas.lan:8787".to_string()];
        assert!(!foreign_origin(&h(&[("host", "nas.lan:8787"), ("origin", "http://nas.lan:8787")]), &allowed));
        assert!(!foreign_origin(&h(&[("host", "nas.lan:8787")]), &allowed), "a page load sends no Origin");
        assert!(foreign_origin(&h(&[("host", "other.lan:8787")]), &allowed));
        assert!(foreign_origin(&h(&[("host", "nas.lan:8787"), ("origin", "http://evil.example")]), &allowed));
        assert!(!foreign_origin(&h(&[("host", "[::1]:8787")]), &[]));
    }
}
