//! Counters behind `GET /status`: requests per API with a one-minute
//! window, open event streams, keys seen lately, whether the compatible
//! API came up.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;

use crate::SharedState;

pub struct ApiCounters {
    requests: AtomicU64,
    errors: AtomicU64,
    /// Requests per second over the last 60 seconds, by second-of-minute.
    window: Mutex<[(u64, u64); 60]>,
}

impl Default for ApiCounters {
    fn default() -> Self {
        Self { requests: AtomicU64::new(0), errors: AtomicU64::new(0), window: Mutex::new([(0, 0); 60]) }
    }
}

impl ApiCounters {
    fn hit(&self, now_secs: u64, error: bool) {
        self.requests.fetch_add(1, Relaxed);
        if error {
            self.errors.fetch_add(1, Relaxed);
        }
        let mut w = self.window.lock().unwrap_or_else(|p| p.into_inner());
        let slot = &mut w[(now_secs % 60) as usize];
        if slot.0 != now_secs {
            *slot = (now_secs, 0);
        }
        slot.1 += 1;
    }

    pub fn snapshot(&self, now_secs: u64) -> (u64, u64, u64) {
        let w = self.window.lock().unwrap_or_else(|p| p.into_inner());
        let last_minute = w.iter().filter(|(s, _)| now_secs - *s < 60).map(|(_, n)| *n).sum();
        (self.requests.load(Relaxed), self.errors.load(Relaxed), last_minute)
    }
}

pub struct Metrics {
    pub started: Instant,
    pub started_ms: u64,
    pub native: ApiCounters,
    pub hydrus: ApiCounters,
    pub hydrus_up: AtomicBool,
    pub event_streams: AtomicU64,
    /// Key prefix -> last request (unix ms).
    keys_seen: Mutex<HashMap<String, u64>>,
    /// When the daemon was running, kept from the first router made.
    pub uptime: std::sync::OnceLock<crate::uptime::Uptime>,
    /// Which accounts are using the server, and since when (`presence`).
    pub presence: crate::presence::Live,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            started_ms: hyrust_core::now_ms(),
            native: ApiCounters::default(),
            hydrus: ApiCounters::default(),
            hydrus_up: AtomicBool::new(false),
            event_streams: AtomicU64::new(0),
            keys_seen: Mutex::new(HashMap::new()),
            uptime: std::sync::OnceLock::new(),
            presence: crate::presence::Live::default(),
        }
    }
}

impl Metrics {
    pub fn saw_key(&self, prefix: &str) {
        let now = hyrust_core::now_ms();
        let mut m = self.keys_seen.lock().unwrap_or_else(|p| p.into_inner());
        m.insert(prefix.to_string(), now);
        if m.len() > 1000 {
            m.retain(|_, t| now.saturating_sub(*t) < 300_000);
        }
    }

    pub fn keys_active(&self, within_ms: u64) -> u64 {
        let now = hyrust_core::now_ms();
        let m = self.keys_seen.lock().unwrap_or_else(|p| p.into_inner());
        m.values().filter(|t| now.saturating_sub(**t) < within_ms).count() as u64
    }
}

/// Holds one open event stream in the count for as long as it lives.
pub struct StreamGuard(pub std::sync::Arc<Metrics>);

impl StreamGuard {
    pub fn new(m: std::sync::Arc<Metrics>) -> Self {
        m.event_streams.fetch_add(1, Relaxed);
        Self(m)
    }
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.0.event_streams.fetch_sub(1, Relaxed);
    }
}

fn now_secs() -> u64 {
    hyrust_core::now_ms() / 1000
}

pub async fn count_native(State(state): State<SharedState>, req: Request, next: Next) -> Response {
    let res = next.run(req).await;
    state.metrics.native.hit(now_secs(), res.status().is_client_error() || res.status().is_server_error());
    res
}

pub async fn count_hydrus(State(state): State<SharedState>, req: Request, next: Next) -> Response {
    let res = next.run(req).await;
    state.metrics.hydrus.hit(now_secs(), res.status().is_client_error() || res.status().is_server_error());
    res
}
