//! Finding a server by its name alone: `GET /api/v1/ports` says where its
//! listeners are. A small listener on the discovery port (8780 unless the
//! owner moves it) answers nothing else, so an app given only a bare name
//! (`nas`, `hyrust.example.ts.net`) asks there, then connects to the
//! management API or the booru on whatever ports they are. The management
//! API answers it too, and the booru while discovery is on: a server
//! reached on one port can say where the others are. With discovery off
//! (`--no-discovery`) the server is found only by those who know its
//! ports, and the booru does not tell where the management API is.

use std::net::SocketAddr;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use hyrust_api_types::{API_VERSION, Ports};

use crate::{ApiConfig, SharedState};

pub use hyrust_api_types::DISCOVERY_PORT;

/// The server's listeners as its settings say.
pub fn ports(config: &ApiConfig) -> Ports {
    Ports {
        api_version: API_VERSION,
        hyrust: config.bind.map(|a| a.port()),
        booru: config.booru_port,
        hydrus: config.hydrus_bind.map(|a| a.port()),
        https: config.https,
        hyrust_url: config.public_url.clone(),
        booru_url: config.booru_public_url.clone().filter(|_| config.booru_port.is_some()),
    }
}

/// What this server process calls itself until it stops: a local
/// address that gives the same is the same server.
pub fn instance() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| format!("{:032x}", rand::random::<u128>()))
}

/// An address on a home or office network: 10/8, 172.16/12, 192.168/16.
/// Not Tailscale's (100.64/10), not loopback.
pub fn is_local_network(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_private(),
        std::net::IpAddr::V6(_) => false,
    }
}

/// This computer's address on its own network: the one it would send
/// from to the wider world (asked of the system; nothing is sent), and
/// the one it is bound to when that is a single network address.
pub fn local_ips(bind: Option<SocketAddr>) -> Vec<std::net::IpAddr> {
    let mut out = Vec::new();
    if let Some(b) = bind
        && is_local_network(b.ip())
    {
        out.push(b.ip());
    }
    // a UDP socket "connected" to an outside address takes the address of
    // the way out; no packet leaves
    for to in ["192.0.2.1:9", "10.255.255.254:9", "172.31.255.254:9", "192.168.255.254:9"] {
        if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0")
            && sock.connect(to).is_ok()
            && let Ok(local) = sock.local_addr()
            && is_local_network(local.ip())
            && !out.contains(&local.ip())
        {
            out.push(local.ip());
        }
    }
    out
}

/// `GET /api/v1/server/local`: the owner only, as it tells the server's
/// home network address.
pub async fn local(State(state): State<SharedState>, axum::Extension(caller): axum::Extension<crate::Caller>) -> crate::ApiResult<Json<hyrust_api_types::LocalAddresses>> {
    if caller.role != hyrust_core::Role::Owner {
        return Err(crate::ApiError::forbidden("only the owner sees the server's own network address"));
    }
    let port = state.config.bind.map_or(8787, |b| b.port());
    let scheme = if state.config.https { "https" } else { "http" };
    let addresses = local_ips(state.config.bind).into_iter().map(|ip| format!("{scheme}://{ip}:{port}")).collect();
    let lib = std::sync::Arc::clone(&state.library);
    let key = crate::blocking(move || lib.proof_secret()).await?;
    Ok(Json(hyrust_api_types::LocalAddresses { instance: instance().to_string(), addresses, proof_key: hyrust_api_types::to_hex(&key) }))
}

#[derive(serde::Deserialize)]
pub struct ProveQuery {
    nonce: String,
}

/// `GET /api/v1/server/prove?nonce=…` (open): this server shows it holds
/// its proof key, so the owner's app knows a home network address is this
/// server before it sends a password or token there.
pub async fn prove(State(state): State<SharedState>, axum::extract::Query(q): axum::extract::Query<ProveQuery>) -> crate::ApiResult<Json<hyrust_api_types::ServerProof>> {
    let nonce = q.nonce.trim();
    if !(16..=128).contains(&nonce.len()) || !nonce.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(crate::ApiError::bad_request("the nonce is 16 to 128 letters and digits"));
    }
    let lib = std::sync::Arc::clone(&state.library);
    let key = crate::blocking(move || lib.proof_secret()).await?;
    let message = format!("{}{nonce}", hyrust_api_types::PROOF_CONTEXT);
    Ok(Json(hyrust_api_types::ServerProof { proof: hyrust_api_types::to_hex(&hyrust_api_types::hmac_sha256(&key, message.as_bytes())) }))
}

/// The management API's answer: always (whoever reaches it may already
/// read `/version`, which names the booru's port).
pub async fn on_api(State(state): State<SharedState>) -> Json<Ports> {
    Json(ports(&state.config))
}

/// The booru's and the discovery listener's answer: only while discovery
/// is on, so a server kept undiscoverable does not give its management
/// port away to the booru's visitors.
pub async fn shared(State(state): State<SharedState>) -> Response {
    if state.config.discovery {
        Json(ports(&state.config)).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

/// Serve the discovery listener on `addr` until `shutdown`. Plain HTTP
/// always: it says only port numbers, and a client must be able to read it
/// before it knows whether the rest is HTTPS.
pub async fn serve_until(state: SharedState, addr: SocketAddr, shutdown: impl std::future::Future<Output = ()> + Send + 'static) -> std::io::Result<()> {
    let app = Router::new().route("/api/v1/ports", get(shared)).with_state(state);
    crate::tls::serve_on(addr, app, None, "discovery", shutdown).await
}
