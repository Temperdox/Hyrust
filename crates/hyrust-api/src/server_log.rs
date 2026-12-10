//! The server's own log, read and tuned from the apps: a line for every
//! request refused or failed (and, at verbose, for every request), the
//! level it is written at, and the recent lines kept in memory.
//!
//! The daemon owns the logger; it hands this module a [`LogControl`] at
//! start. Verbose and everything are the owner's alone, to set and to
//! read (`OWNER_LOG_LEVEL`): they show the workings an attacker would
//! look for. Admins read errors, warnings and info.

use std::sync::{Arc, OnceLock};
use std::time::Instant;

use axum::Json;
use axum::extract::{Extension, Query, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use hyrust_api_types::{LOG_LEVELS, LogLevelBody, OWNER_LOG_LEVEL, ServerLog};
use hyrust_core::Role;
use serde::Deserialize;

use crate::{ApiError, ApiResult, Caller, SharedState, blocking};

/// What the daemon's logger offers this module.
pub trait LogControl: Send + Sync {
    /// The level it writes at, one of `LOG_LEVELS`.
    fn level(&self) -> String;
    /// Write at another level, one of `LOG_LEVELS`.
    fn set_level(&self, level: &str) -> Result<(), String>;
    /// The recent lines, oldest first, without colour codes.
    fn lines(&self) -> Vec<String>;
}

static CONTROL: OnceLock<Arc<dyn LogControl>> = OnceLock::new();

/// Called once by the daemon, with its logger.
pub fn install(control: Arc<dyn LogControl>) {
    let _ = CONTROL.set(control);
}

/// Why a request was refused, carried on the response for the log.
#[derive(Clone)]
pub struct Refusal(pub String);

/// A line for each request refused or failed, and at verbose one for
/// every request: the method, the path (never the query, which can hold
/// a search), the answer, how long it took, and who asked.
pub async fn log_requests(req: Request, next: Next) -> Response {
    let (method, path) = (req.method().clone(), req.uri().path().to_string());
    let who = req.extensions().get::<Caller>().map_or_else(|| "nobody".to_string(), |c| c.name.clone());
    let start = Instant::now();
    let res = next.run(req).await;
    let (status, ms) = (res.status(), start.elapsed().as_millis());
    let why = res.extensions().get::<Refusal>().map_or("", |r| r.0.as_str());
    if status.is_server_error() {
        tracing::error!(target: "hyrust_api::requests", "{method} {path} failed: {} in {ms} ms for {who}: {why}", status.as_u16());
    } else if status.is_client_error() && status.as_u16() != 404 {
        tracing::warn!(target: "hyrust_api::requests", "{method} {path} refused: {} in {ms} ms for {who}: {why}", status.as_u16());
    } else {
        tracing::debug!(target: "hyrust_api::requests", "{method} {path} {} in {ms} ms for {who}", status.as_u16());
    }
    res
}

pub fn router() -> axum::Router<SharedState> {
    use axum::routing::{get, put};
    axum::Router::new().route("/server/log", get(log_get)).route("/server/log/level", put(level_put))
}

fn is_owner(c: &Caller) -> bool {
    c.role == Role::Owner
}

/// Admins and the owner read the log; a bot never does.
fn may_read(c: &Caller) -> Result<(), ApiError> {
    if c.role != Role::Bot && c.role.at_least(Role::Admin) { Ok(()) } else { Err(ApiError::forbidden("the server's log is for admins and the owner")) }
}

/// How a line's level stands among `LOG_LEVELS` (0 errors .. 4 everything).
pub fn line_rank(line: &str) -> usize {
    match line.split_whitespace().nth(1) {
        Some("ERROR") => 0,
        Some("WARN") => 1,
        Some("INFO") => 2,
        Some("DEBUG") => 3,
        Some("TRACE") => 4,
        // a line that goes on from the one before
        _ => 2,
    }
}

#[derive(Deserialize)]
struct LogQuery {
    /// The newest this many lines (at most 2000).
    limit: Option<usize>,
}

async fn log_get(Extension(caller): Extension<Caller>, Query(q): Query<LogQuery>) -> ApiResult<Json<ServerLog>> {
    may_read(&caller)?;
    let control = CONTROL.get().ok_or_else(|| ApiError::bad_request("this server keeps no log in memory"))?;
    let owner = is_owner(&caller);
    let limit = q.limit.unwrap_or(500).min(2000);
    let mut lines: Vec<String> = control.lines().into_iter().filter(|l| owner || line_rank(l) < OWNER_LOG_LEVEL).collect();
    lines.drain(..lines.len().saturating_sub(limit));
    let mut level = control.level();
    if !owner && LOG_LEVELS.iter().position(|l| *l == level).is_some_and(|at| at >= OWNER_LOG_LEVEL) {
        level = "info".into();
    }
    Ok(Json(ServerLog { level, lines, owner }))
}

async fn level_put(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<LogLevelBody>) -> ApiResult<Json<ServerLog>> {
    may_read(&caller)?;
    let at = LOG_LEVELS.iter().position(|l| *l == body.level).ok_or_else(|| ApiError::bad_request(format!("the levels are {}", LOG_LEVELS.join(", "))))?;
    if at >= OWNER_LOG_LEVEL && !is_owner(&caller) {
        return Err(ApiError::forbidden("only the owner turns on the verbose log"));
    }
    let control = CONTROL.get().ok_or_else(|| ApiError::bad_request("this server's log level is set where it starts"))?;
    control.set_level(&body.level).map_err(ApiError::bad_request)?;
    tracing::info!("the log is written at {} now ({})", body.level, caller.name);
    let lib = Arc::clone(&state.library);
    let level = body.level.clone();
    blocking(move || lib.set_server_log_level(&level)).await?;
    log_get(Extension(caller), Query(LogQuery { limit: None })).await
}

#[cfg(test)]
mod tests {
    use super::line_rank;

    #[test]
    fn a_line_is_ranked_by_its_level() {
        assert_eq!(line_rank("2026-12-09T23:12:52.521716Z  INFO hyrustd: stopped cleanly"), 2);
        assert_eq!(line_rank("2026-12-09T23:12:52.521716Z DEBUG hyrust_api::requests: GET /x 200"), 3);
        assert_eq!(line_rank("2026-12-09T23:12:52.521716Z  WARN x: y"), 1);
        assert_eq!(line_rank("    at the end of a wrapped line"), 2);
    }
}
