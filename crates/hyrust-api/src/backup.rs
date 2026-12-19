//! Backups of the database, and putting a library and its files folder
//! back in step.
//!
//! The backup folder, how often and how many are settings in the
//! library's `hyrust.toml` (`[backup]`), read afresh each time so a change
//! applies at once. The daemon's scheduler makes a backup when the newest
//! one is older than the interval; a folder that is not there (a drive
//! not plugged in) is reported and tried again later.
//!
//! Recovery works from what a database knows: a file gone from disk is
//! downloaded again from its urls by a recover job, and a file on disk
//! the database has never seen is imported where it lies.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use hyrust_api_types::{BackupEntry, BackupSettingsBody, BackupStatus, ImportJobParams, JobInfo, NoticeInfo, NoticeKind, RecoverScan};
use hyrust_core::{JobKind, Permission};
use hyrust_library::{BackupConfig, Library, LibraryConfig, backup};

use crate::setup::owner;
use crate::{ApiError, ApiResult, Caller, SharedState};

#[derive(Default)]
pub struct BackupState {
    running: AtomicBool,
    last_error: Mutex<Option<String>>,
}

pub fn router() -> Router<SharedState> {
    Router::new()
        .route("/backup", get(status).put(settings))
        .route("/backup/run", post(run))
        .route("/recover/scan", post(scan))
        .route("/recover/missing", post(recover_missing))
        .route("/recover/unknown", post(import_unknown))
}

fn config(lib: &Library) -> BackupConfig {
    LibraryConfig::load(lib.root()).map(|c| c.backup).unwrap_or_else(|_| lib.config().backup.clone())
}

/// The backup folder in full (a relative one is read from the library).
fn dir_of(lib: &Library, c: &BackupConfig) -> Option<PathBuf> {
    c.dir.as_ref().map(|d| hyrust_library::config::resolve(lib.root(), d))
}

fn status_of(state: &SharedState) -> BackupStatus {
    let lib = &state.library;
    let c = config(lib);
    let dir = dir_of(lib, &c);
    BackupStatus {
        backups: dir
            .as_deref()
            .map(backup::list)
            .unwrap_or_default()
            .into_iter()
            .map(|b| BackupEntry { path: b.path.display().to_string(), created_ms: b.created_s * 1000, size: b.size })
            .collect(),
        dir_missing: dir.as_deref().is_some_and(|d| !d.is_dir()),
        dir: dir.map(|d| d.display().to_string()),
        every_hours: c.every_hours,
        keep: c.keep,
        running: state.backup.running.load(Ordering::SeqCst),
        last_error: state.backup.last_error.lock().expect("backup lock").clone(),
        database_size: std::fs::metadata(Library::db_path(lib.root())).map(|m| m.len()).unwrap_or(0),
    }
}

async fn status_blocking(state: SharedState) -> ApiResult<Json<BackupStatus>> {
    tokio::task::spawn_blocking(move || status_of(&state))
        .await
        .map(Json)
        .map_err(|e| ApiError::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn status(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<BackupStatus>> {
    owner(&caller)?;
    status_blocking(state).await
}

async fn settings(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<BackupSettingsBody>,
) -> ApiResult<Json<BackupStatus>> {
    owner(&caller)?;
    let dir = body.dir.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(PathBuf::from);
    if let Some(d) = &dir {
        if !d.is_absolute() {
            return Err(ApiError::bad_request("give a full path for the backup folder"));
        }
        if d.as_path() == state.library.root() || d.starts_with(state.library.layout().files_root()) {
            return Err(ApiError::bad_request(
                "choose a folder outside the library and its files, ideally on another drive: a backup beside the database is lost with it",
            ));
        }
    }
    if body.keep == 0 {
        return Err(ApiError::bad_request("keep at least one backup"));
    }
    let lib = Arc::clone(&state.library);
    crate::blocking(move || {
        if let Some(d) = &dir {
            hyrust_library::import_guard::check_keep_in(d).map_err(hyrust_library::LibraryError::Invalid)?;
        }
        let root = lib.root().to_path_buf();
        LibraryConfig { backup: BackupConfig { dir, every_hours: body.every_hours, keep: body.keep }, ..LibraryConfig::load(&root)? }.save(&root)
    })
    .await?;
    *state.backup.last_error.lock().expect("backup lock") = None;
    status_blocking(state).await
}

/// Make a backup now. One at a time; the outcome is kept for the status.
fn run_backup(state: &SharedState) -> Result<(), String> {
    let lib = &state.library;
    let c = config(lib);
    let Some(dir) = dir_of(lib, &c) else {
        return Err("no backup folder is set".into());
    };
    if state.backup.running.swap(true, Ordering::SeqCst) {
        return Err("a backup is already being made".into());
    }
    let made = lib.backup(&dir, c.keep).map_err(|e| e.to_string());
    state.backup.running.store(false, Ordering::SeqCst);
    *state.backup.last_error.lock().expect("backup lock") = made.as_ref().err().cloned();
    match made {
        Ok(b) => {
            tracing::info!(file = %b.path.display(), size = b.size, "database backed up");
            Ok(())
        }
        Err(e) => {
            tracing::warn!(dir = %dir.display(), error = %e, "database backup failed");
            Err(e)
        }
    }
}

async fn run(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<BackupStatus>> {
    owner(&caller)?;
    let st = Arc::clone(&state);
    tokio::task::spawn_blocking(move || run_backup(&st))
        .await
        .map_err(|e| ApiError::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(ApiError::bad_request)?;
    status_blocking(state).await
}

/// The daemon's backup scheduler: every few minutes, make a backup if the
/// newest is older than the interval. A failure is told once as a notice
/// (and again only after a success in between).
pub fn spawn_scheduler(state: SharedState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut told = false;
        loop {
            let st = Arc::clone(&state);
            let outcome = tokio::task::spawn_blocking(move || -> Option<Result<(), String>> {
                let lib = &st.library;
                let c = config(lib);
                let dir = dir_of(lib, &c)?;
                if c.every_hours == 0 {
                    return None;
                }
                let now = hyrust_core::now_ms() / 1000;
                let due = backup::list(&dir).first().is_none_or(|b| now.saturating_sub(b.created_s) >= u64::from(c.every_hours) * 3600);
                due.then(|| run_backup(&st))
            })
            .await
            .ok()
            .flatten();
            match outcome {
                Some(Ok(())) => told = false,
                Some(Err(e)) if !told => {
                    told = true;
                    let lib = Arc::clone(&state.library);
                    let notice = NoticeInfo {
                        kind: NoticeKind::Warn,
                        title: "The database backup could not be made".into(),
                        body: Some(format!("{e}. Hyrust will keep trying; settings has the backup folder.")),
                        ttl_ms: Some(0),
                        key: Some("backup".into()),
                        ..Default::default()
                    };
                    let _ = tokio::task::spawn_blocking(move || lib.add_notice(notice, None)).await;
                }
                _ => {}
            }
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        }
    })
}

fn recover_rights(caller: &Caller) -> ApiResult<()> {
    caller.require(Permission::ManageDatabase)?;
    caller.require(Permission::ImportAndDeleteFiles)
}

async fn scan(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<RecoverScan>> {
    recover_rights(&caller)?;
    let lib = Arc::clone(&state.library);
    let s = crate::blocking(move || lib.scan_files()).await?;
    Ok(Json(RecoverScan {
        checked: s.checked,
        missing: s.missing.len() as u64,
        missing_with_urls: s.missing_with_urls,
        unknown: s.unknown.len() as u64,
    }))
}

/// Queue a job that downloads the lost files again, one item per file
/// that has a url. It keeps the sites' pace like any download.
async fn recover_missing(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<JobInfo>> {
    recover_rights(&caller)?;
    let lib = Arc::clone(&state.library);
    let items = crate::blocking(move || {
        let s = lib.scan_files()?;
        let read = lib.store.read()?;
        let mut items = Vec::new();
        for f in &s.missing {
            if !read.file_urls(f.id)?.is_empty() {
                items.push(format!("file:{}", f.id.raw()));
            }
        }
        Ok(items)
    })
    .await?;
    if items.is_empty() {
        return Err(ApiError::bad_request("no lost file has a url to download it from"));
    }
    let name = format!("recover {} lost files", items.len());
    let rec = state.jobs.create(JobKind::RecoverFiles, &name, &ImportJobParams::default(), items).await?;
    Ok(Json(crate::handlers::job_info(&rec)))
}

/// Queue an import of the files on disk the database does not know. They
/// are imported where they lie (nothing is copied) and land in the inbox.
async fn import_unknown(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<JobInfo>> {
    recover_rights(&caller)?;
    let lib = Arc::clone(&state.library);
    let paths = crate::blocking(move || Ok(lib.scan_files()?.unknown)).await?;
    if paths.is_empty() {
        return Err(ApiError::bad_request("every file in the files folder is already in the library"));
    }
    let name = format!("bring in {} files found on disk", paths.len());
    let sources = paths.into_iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let rec = state.jobs.create(JobKind::ImportPaths, &name, &ImportJobParams::default(), sources).await?;
    Ok(Json(crate::handlers::job_info(&rec)))
}
