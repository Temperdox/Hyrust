//! Who is calling: the same access keys as the native API, read from the
//! headers Hydrus clients send, plus short-lived session keys, and the
//! calls that describe the key and the daemon.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Extension, Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use hyrust_core::{Permission, Role, now_ms};
use serde_json::json;

use super::args::Args;
use super::reply::{HyError, HyResult, ok};
use crate::{Caller, SharedState};

pub const ACCESS_HEADER: &str = "hydrus-client-api-access-key";
pub const SESSION_HEADER: &str = "hydrus-client-api-session-key";
const SESSION_TTL_MS: u64 = 24 * 3600 * 1000;

/// Per-daemon state of the compatible API: session keys and boot facts.
pub struct HydrusState {
    sessions: Mutex<HashMap<String, Session>>,
    pub boot_id: String,
    pub boot_time: f64,
}

struct Session {
    access_key: String,
    last_used_ms: u64,
}

impl Default for HydrusState {
    fn default() -> Self {
        Self::new()
    }
}

impl HydrusState {
    pub fn session_count(&self) -> usize {
        self.sessions.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            boot_id: random_hex(),
            boot_time: now_ms() as f64 / 1000.0,
        }
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<String, Session>> {
        self.sessions.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn open_session(&self, access_key: &str) -> String {
        let id = random_hex();
        let mut s = self.sessions();
        let now = now_ms();
        s.retain(|_, v| now.saturating_sub(v.last_used_ms) < SESSION_TTL_MS);
        s.insert(id.clone(), Session { access_key: access_key.to_string(), last_used_ms: now });
        id
    }

    /// The access key behind a live session, touching it.
    pub fn session_owner(&self, id: &str) -> Option<String> {
        let mut s = self.sessions();
        let now = now_ms();
        let v = s.get_mut(id)?;
        if now.saturating_sub(v.last_used_ms) >= SESSION_TTL_MS {
            s.remove(id);
            return None;
        }
        v.last_used_ms = now;
        Some(v.access_key.clone())
    }
}

fn random_hex() -> String {
    let bytes: [u8; 32] = rand::random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The access key the caller presented (or "local" without auth), kept so
/// a session can be opened on it.
#[derive(Clone, Debug)]
pub struct Presented(pub String);

/// Which credential a request carries, from a header or a query parameter.
fn credential(req: &Request) -> (Option<String>, Option<String>) {
    let from_header = |name: &str| {
        req.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let args = Args::from_query(req.uri().query());
    (
        from_header(ACCESS_HEADER).or_else(|| args.text("Hydrus-Client-API-Access-Key")),
        from_header(SESSION_HEADER).or_else(|| args.text("Hydrus-Client-API-Session-Key")),
    )
}

pub async fn authenticate(
    State(state): State<SharedState>,
    mut req: Request,
    next: Next,
) -> Result<Response, HyError> {
    let path = req.uri().path().to_string();
    let open = path == "/api_version" || path == "/" || path.is_empty();
    let peer = req.extensions().get::<axum::extract::ConnectInfo<crate::tls::PeerAddr>>().map(|c| c.0.0);
    let (access, session) = credential(&req);
    let presented = if state.config.no_auth {
        if crate::auth::foreign_origin(req.headers(), &state.config.allowed_origins) {
            return Err(HyError::forbidden(
                "this Hyrust takes no sign-in, so it only answers its own pages: a page from another site may not use it (hyrustd --allow-origin lets one in)",
            ));
        }
        "local".to_string()
    } else if let Some(s) = session {
        match state.hydrus.session_owner(&s) {
            Some(k) => k,
            None => {
                return Err(HyError::new(
                    StatusCode::from_u16(419).expect("419"),
                    "session key is unknown or has expired",
                ));
            }
        }
    } else if let Some(k) = access {
        k
    } else if open {
        String::new()
    } else {
        return Err(HyError::new(StatusCode::UNAUTHORIZED, "no access key given"));
    };
    let caller = if state.config.no_auth {
        Caller::local()
    } else if presented.is_empty() {
        Caller::anonymous()
    } else {
        let lib = Arc::clone(&state.library);
        let key = presented.clone();
        let lookup = key.clone();
        let record = tokio::task::spawn_blocking(move || lib.key_holder(&lookup))
            .await
            .map_err(|e| HyError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
        match record {
            Some(r) => Caller::from_key(&key, r),
            None if open => Caller::anonymous(),
            None => return Err(HyError::forbidden("access key is not recognised")),
        }
    };
    if !state.config.no_auth
        && crate::accounts::kept_out(&state, &caller, peer, req.headers()).await.is_some()
    {
        return Err(HyError::forbidden("this account or address is blocked"));
    }
    let mut caller = caller;
    if caller.role == Role::Unverified {
        caller.permissions.clear();
    }
    caller.client = req.headers().get("hyrust-client").and_then(|v| v.to_str().ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    req.extensions_mut().insert(caller);
    req.extensions_mut().insert(Presented(presented));
    Ok(next.run(req).await)
}

pub fn permits_everything(caller: &Caller) -> bool {
    Permission::ALL.iter().all(|p| caller.permissions.contains(p))
}

pub async fn api_version() -> HyResult {
    Ok(ok(json!({})))
}

pub async fn request_new_permissions() -> HyResult {
    Err(HyError::forbidden(
        "Hyrust has no permission dialog: make a key on the agents & keys page and use it as the access key",
    ))
}

pub async fn session_key(
    State(state): State<SharedState>,
    Extension(presented): Extension<Presented>,
) -> HyResult {
    let id = state.hydrus.open_session(&presented.0);
    Ok(ok(json!({ "session_key": id })))
}

pub async fn verify_access_key(Extension(caller): Extension<Caller>) -> HyResult {
    let ids: Vec<u8> = caller.permissions.iter().map(|p| p.hydrus_id()).collect();
    let names: Vec<&str> = caller.permissions.iter().map(|p| p.label()).collect();
    Ok(ok(json!({
        "name": caller.name,
        "permits_everything": permits_everything(&caller),
        "basic_permissions": ids,
        "human_description": format!("API Permissions ({}): {}", caller.name, names.join(", ")),
    })))
}

pub async fn client_info(State(state): State<SharedState>) -> HyResult {
    Ok(ok(json!({
        "boot_id": state.hydrus.boot_id,
        "boot_time": state.hydrus.boot_time,
        "currently_idle": false,
    })))
}
