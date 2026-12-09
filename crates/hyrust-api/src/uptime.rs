//! When the daemon was running: `GET /uptime`.
//!
//! Each run of the daemon is one entry, from when it started to when it
//! was last known to be going. The current run's end is moved forward
//! once a minute and the list written to `uptime.json` in the library's
//! folder, so a run that ends without warning (a crash, the power) is
//! known to within that minute. Runs older than 90 days are dropped.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::Extension;
use axum::Json;
use axum::extract::State;
use hyrust_api_types::{UptimeReport, UptimeRun};
use hyrust_core::Permission;

use crate::{ApiResult, Caller, SharedState};

const KEPT_MS: u64 = 90 * 86_400_000;
/// How often the current run's end is moved forward and written.
pub const BEAT_SECS: u64 = 60;

pub struct Uptime {
    path: PathBuf,
    runs: Mutex<Vec<UptimeRun>>,
}

impl Uptime {
    /// Read what earlier runs left in `root` and begin this one.
    pub fn open(root: &Path, started_ms: u64) -> Self {
        let path = root.join("uptime.json");
        let mut runs: Vec<UptimeRun> = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        runs.retain(|r| r.last_ms >= r.started_ms && r.last_ms + KEPT_MS > started_ms && r.started_ms <= started_ms);
        runs.sort_by_key(|r| r.started_ms);
        runs.push(UptimeRun { started_ms, last_ms: started_ms });
        let uptime = Self { path, runs: Mutex::new(runs) };
        uptime.beat();
        uptime
    }

    /// The daemon is still going: say so, and write it down.
    pub fn beat(&self) {
        let bytes = {
            let mut runs = self.runs.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(run) = runs.last_mut() {
                run.last_ms = hyrust_core::now_ms().max(run.started_ms);
            }
            serde_json::to_vec(&*runs).unwrap_or_default()
        };
        // beside it first, then into its place: never half a file
        let beside = self.path.with_extension("json.tmp");
        if std::fs::write(&beside, bytes).is_ok() {
            let _ = std::fs::rename(&beside, &self.path);
        }
    }

    pub fn report(&self) -> UptimeReport {
        let now_ms = hyrust_core::now_ms();
        let mut runs = self.runs.lock().unwrap_or_else(|p| p.into_inner()).clone();
        // the run that is answering is going right now
        if let Some(run) = runs.last_mut() {
            run.last_ms = now_ms.max(run.started_ms);
        }
        UptimeReport { now_ms, runs }
    }
}

/// Begin keeping the daemon's uptime, once: the first router made does
/// it, and keeps the current run's end moving while the daemon runs.
pub fn start(state: &SharedState) {
    let fresh = Uptime::open(state.library.root(), state.metrics.started_ms);
    if state.metrics.uptime.set(fresh).is_err() {
        return;
    }
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        let state = std::sync::Arc::clone(state);
        runtime.spawn(async move {
            let mut every = tokio::time::interval(std::time::Duration::from_secs(BEAT_SECS));
            every.tick().await;
            loop {
                every.tick().await;
                let state = std::sync::Arc::clone(&state);
                let _ = tokio::task::spawn_blocking(move || {
                    if let Some(uptime) = state.metrics.uptime.get() {
                        uptime.beat();
                    }
                })
                .await;
            }
        });
    }
}

pub async fn uptime(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<UptimeReport>> {
    caller.require(Permission::SearchForAndFetchFiles)?;
    Ok(report(State(state)).await)
}

/// The booru's: its own sign-in check has let the caller browse.
pub async fn report(State(state): State<SharedState>) -> Json<UptimeReport> {
    Json(match state.metrics.uptime.get() {
        Some(uptime) => uptime.report(),
        None => {
            let now_ms = hyrust_core::now_ms();
            UptimeReport { now_ms, runs: vec![UptimeRun { started_ms: state.metrics.started_ms, last_ms: now_ms }] }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_runs_are_kept_and_this_one_added() {
        let dir = std::env::temp_dir().join(format!("hyrust-uptime-test-{}-{}", std::process::id(), hyrust_core::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let now = hyrust_core::now_ms();
        let old = vec![
            UptimeRun { started_ms: now - 100 * 86_400_000, last_ms: now - 99 * 86_400_000 },
            UptimeRun { started_ms: now - 7_200_000, last_ms: now - 3_600_000 },
        ];
        std::fs::write(dir.join("uptime.json"), serde_json::to_vec(&old).unwrap()).unwrap();
        let uptime = Uptime::open(&dir, now - 1000);
        let report = uptime.report();
        // the run of 100 days ago is dropped; the earlier one and this one stay
        assert_eq!(report.runs.len(), 2);
        assert_eq!(report.runs[0].last_ms, now - 3_600_000);
        assert_eq!(report.runs[1].started_ms, now - 1000);
        assert!(report.runs[1].last_ms >= now);
        // and it was written, so the next start reads it
        let again = Uptime::open(&dir, hyrust_core::now_ms());
        assert_eq!(again.report().runs.len(), 3);
        std::fs::remove_file(dir.join("uptime.json")).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
