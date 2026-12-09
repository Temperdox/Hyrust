//! Presence and direct messages (an experiment; see
//! `hyrust_library::presence`). On the booru, and on the management API
//! under `/api/v1/hybooru`, for accounts that have been let in:
//!
//! * `GET /api/presence`: everyone, online first, with "last seen"
//! * `PUT /api/me/presence`: one's own choice (auto, away, busy,
//!   invisible) and a few words
//! * `GET /api/messages`: one's conversations, the latest first
//! * `GET /api/messages/{user}`: the thread with someone (what came is
//!   marked read); `POST` one more (`{"body": "..."}`)
//!
//! Who is using the server this minute is kept here, in memory, from
//! every request an account makes; "last seen" is written to the library
//! at most every [`KEEP_EVERY_MS`] per account, so a restart loses at most
//! that much of it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Extension, Path, State};
use hyrust_api_types::{ConversationInfo, MessageInfo, NewMessage, PresenceInfo, PresencePatch};
use hyrust_core::Role;

use crate::{ApiError, ApiResult, Caller, SharedState, blocking};

pub const KEEP_EVERY_MS: u64 = 5 * 60_000;

/// When each account was last seen: (now, as last written to the library).
#[derive(Default)]
pub struct Live {
    seen: Mutex<HashMap<u32, (u64, u64)>>,
}

impl Live {
    /// `user` made a request at `now`: whether "last seen" is due to be
    /// written to the library.
    pub fn touch(&self, user: u32, now: u64) -> bool {
        let mut seen = self.seen.lock().unwrap_or_else(|p| p.into_inner());
        let entry = seen.entry(user).or_insert((now, 0));
        entry.0 = now;
        if now.saturating_sub(entry.1) >= KEEP_EVERY_MS {
            entry.1 = now;
            true
        } else {
            false
        }
    }

    pub fn snapshot(&self) -> HashMap<u32, u64> {
        self.seen.lock().unwrap_or_else(|p| p.into_inner()).iter().map(|(u, (now, _))| (*u, *now)).collect()
    }
}

/// Note a request by `caller`: called by both sign-in checks.
pub fn seen(state: &SharedState, caller: &Caller) {
    let Some(user) = caller.user_id else { return };
    let now = hyrust_core::now_ms();
    if state.metrics.presence.touch(user, now) {
        let lib = Arc::clone(&state.library);
        tokio::task::spawn_blocking(move || {
            if let Err(e) = lib.note_seen(user, now) {
                tracing::debug!(user, error = %e, "last seen not kept");
            }
        });
    }
}

/// An account that has been let in: user or above.
fn member(c: &Caller) -> Result<u32, ApiError> {
    let id = c.user_id.ok_or_else(|| ApiError::new(axum::http::StatusCode::UNAUTHORIZED, "sign in with an account for this"))?;
    if !c.role.at_least(Role::User) {
        return Err(ApiError::forbidden("your account is waiting to be approved; this opens up once it is"));
    }
    Ok(id)
}

pub async fn list(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<PresenceInfo>>> {
    let me = member(&caller)?;
    let (lib, live) = (Arc::clone(&state.library), state.metrics.presence.snapshot());
    Ok(Json(blocking(move || lib.presence(&live, Some(me))).await?))
}

pub async fn set(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(patch): Json<PresencePatch>) -> ApiResult<Json<PresenceInfo>> {
    let me = member(&caller)?;
    let (lib, live) = (Arc::clone(&state.library), state.metrics.presence.snapshot().get(&me).copied());
    Ok(Json(blocking(move || lib.set_presence(me, patch, live)).await?))
}

pub async fn conversations(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<ConversationInfo>>> {
    let me = member(&caller)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.conversations(me)).await?))
}

pub async fn thread(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(other): Path<u32>) -> ApiResult<Json<Vec<MessageInfo>>> {
    let me = member(&caller)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.read_thread(me, other)).await?))
}

pub async fn send(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Path(other): Path<u32>, Json(body): Json<NewMessage>) -> ApiResult<Json<MessageInfo>> {
    let me = member(&caller)?;
    let lib = Arc::clone(&state.library);
    Ok(Json(blocking(move || lib.send_message(me, other, &body.body)).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_seen_is_written_now_and_then_not_on_every_request() {
        let live = Live::default();
        assert!(live.touch(1, 1_000_000));
        assert!(!live.touch(1, 1_000_000 + 60_000));
        assert!(live.touch(1, 1_000_000 + KEEP_EVERY_MS));
        assert_eq!(live.snapshot().get(&1), Some(&(1_000_000 + KEEP_EVERY_MS)));
    }
}
