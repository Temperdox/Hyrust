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
