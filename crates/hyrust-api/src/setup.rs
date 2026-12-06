//! Library setup, for the welcome screen and Settings > Library: browse the
//! daemon's folders, look at a Hydrus database, import it into a new
//! library that uses Hydrus's media folders in place, or switch to another
//! library.
//!
//! A library is opened once at start, so switching means restarting the
//! daemon on the other root. Under the desktop app (`--control-stdin`) the
//! daemon prints `library <path>` and the app restarts it there; a server's
//! owner restarts it with `--root` themselves.
//!
//! Only the owner (or an admin key with the database permission) may use
//! these: they list the machine's folders.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use hyrust_api_types::{
    BackupEntry, FilesLocationBody, FolderEntry, FolderKind, FolderListing, HydrusCheck, ImportHydrusBody, OpenLibraryBody,
    RestoreBody, SetupReportLine, SetupStatus, SetupTask, SetupTaskState,
};
use hyrust_core::{Permission, Role};
use hyrust_library::config::portable;
use hyrust_library::{Library, LibraryConfig, backup};
use serde::Deserialize;

use crate::{ApiError, ApiResult, Caller, SharedState};

/// The import or switch in progress, or how the last one ended.
#[derive(Default)]
pub struct SetupState {
    task: Arc<Mutex<Option<SetupTask>>>,
}

pub fn router() -> Router<SharedState> {
    Router::new()
        .route("/setup", get(status))
        .route("/setup/welcomed", post(welcomed))
        .route("/setup/folders", get(folders))
        .route("/setup/hydrus", get(hydrus))
        .route("/setup/import-hydrus", post(import_hydrus))
        .route("/setup/open", post(open))
        .route("/setup/backups", get(backups))
        .route("/setup/restore", post(restore))
        .route("/setup/files", post(files_location))
}

pub(crate) fn owner(caller: &Caller) -> ApiResult<()> {
    caller.require(Permission::ManageDatabase)?;
    if matches!(caller.role, Role::Owner | Role::Admin) {
        Ok(())
    } else {
        Err(ApiError::forbidden("only the owner or an admin can change where the library is"))
    }
}

fn shown(p: &Path) -> String {
    p.display().to_string()
}

fn has_library(dir: &Path) -> bool {
    Library::db_path(dir).is_file()
}

fn kind_of(dir: &Path) -> FolderKind {
    if hyrust_migrate::is_hydrus_dir(dir) {
        FolderKind::Hydrus
    } else if has_library(dir) {
        FolderKind::Hyrust
    } else if backup::is_backup_dir(dir) {
        FolderKind::Backup
    } else {
        FolderKind::Folder
    }
}

/// `base`, or `base-2`, `base-3`... : the first that holds no library.
fn free_root(base: PathBuf) -> PathBuf {
    if !has_library(&base) {
        return base;
    }
    let name = base.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "library".into());
    (2..)
        .map(|n| base.with_file_name(format!("{name}-{n}")))
        .find(|p| !has_library(p))
        .expect("an unused name")
}

/// Where a library "on this computer" goes: a new folder beside this one.
fn local_root(current: &Path) -> PathBuf {
    free_root(current.with_file_name("library-hydrus"))
}

async fn status(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<Json<SetupStatus>> {
    owner(&caller)?;
    let lib = Arc::clone(&state.library);
    let task = state.setup.task.lock().expect("setup lock").clone();
    let desktop = state.config.desktop;
    let status = crate::blocking(move || {
        let root = lib.root().to_path_buf();
        let config = LibraryConfig::load(&root).unwrap_or_else(|_| lib.config().clone());
        let file_count = lib.store.read().and_then(|r| r.file_count())?;
        Ok(SetupStatus {
            needs_welcome: file_count == 0 && !config.welcomed,
            root: shown(&root),
            files_root: shown(lib.layout().files_root()),
            thumbs_root: shown(lib.layout().thumbs_root()),
            files_missing: !lib.layout().files_root().is_dir(),
            file_count,
            desktop,
            local_root: shown(&local_root(&root)),
            task,
        })
    })
    .await?;
    Ok(Json(status))
}

/// "Start with an empty library": do not show the welcome screen again.
async fn welcomed(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> ApiResult<StatusCode> {
    owner(&caller)?;
    let root = state.library.root().to_path_buf();
    crate::blocking(move || LibraryConfig { welcomed: true, ..LibraryConfig::load(&root)? }.save(&root)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct PathQuery {
    #[serde(default)]
    path: String,
}

/// The drives (Windows), or `/`, the home folder and where removable
/// drives appear.
fn top_folders() -> Vec<PathBuf> {
    if cfg!(windows) {
        return (b'A'..=b'Z').map(|l| PathBuf::from(format!("{}:\\", l as char))).filter(|p| p.is_dir()).collect();
    }
    let mut out = vec![PathBuf::from("/")];
    if let Some(home) = std::env::var_os("HOME") {
        out.push(PathBuf::from(home));
    }
    let user = std::env::var("USER").unwrap_or_default();
    for p in ["/Volumes".to_string(), format!("/media/{user}"), format!("/run/media/{user}"), "/mnt".to_string()] {
        let p = PathBuf::from(p);
        if p.is_dir() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

const MAX_FOLDERS: usize = 2000;

async fn folders(Extension(caller): Extension<Caller>, Query(q): Query<PathQuery>) -> ApiResult<Json<FolderListing>> {
    owner(&caller)?;
    let listing = tokio::task::spawn_blocking(move || -> Result<FolderListing, String> {
        if q.path.trim().is_empty() {
            let folders = top_folders()
                .into_iter()
                .map(|p| FolderEntry { name: shown(&p), kind: kind_of(&p), path: shown(&p) })
                .collect();
            return Ok(FolderListing { path: String::new(), kind: FolderKind::Folder, parent: None, folders });
        }
        let dir = PathBuf::from(q.path.trim());
        if !dir.is_absolute() {
            return Err("give a full path, such as E:\\Hydrus or /Volumes/Drive/Hydrus".into());
        }
        let read = std::fs::read_dir(&dir).map_err(|e| format!("cannot open {}: {e}", dir.display()))?;
        let mut folders: Vec<FolderEntry> = read
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let hidden = name.starts_with('.') || name.starts_with('$') || name == "System Volume Information";
                (!hidden).then(|| (name, e.path()))
            })
            .take(MAX_FOLDERS)
            .map(|(name, path)| FolderEntry { kind: kind_of(&path), path: shown(&path), name })
            .collect();
        folders.sort_by_key(|f| f.name.to_lowercase());
        // The top of a drive goes back to the list of drives.
        let parent = Some(dir.parent().map(shown).unwrap_or_default());
        Ok(FolderListing { path: shown(&dir), kind: kind_of(&dir), parent, folders })
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(ApiError::bad_request)?;
    Ok(Json(listing))
}

fn check(dir: &Path) -> Result<HydrusCheck, String> {
    let info = hyrust_migrate::inspect(dir).map_err(|e| e.to_string())?;
    Ok(HydrusCheck {
        path: shown(dir),
        files: info.files,
        running: info.running,
        files_dir: info.locations.as_ref().map(|l| shown(&l.files)),
        thumbs_dir: info.locations.as_ref().map(|l| shown(&l.thumbnails)),
        problem: info.problem.or_else(|| {
            let l = info.locations.as_ref()?;
            (!l.files.is_dir()).then(|| format!("Hydrus's files folder {} is not there.", l.files.display()))
        }),
        warning: info.warning,
        beside_root: shown(&free_root(dir.join("hyrust"))),
    })
}

async fn hydrus(Extension(caller): Extension<Caller>, Query(q): Query<PathQuery>) -> ApiResult<Json<HydrusCheck>> {
    owner(&caller)?;
    let dir = PathBuf::from(q.path.trim());
    let c = tokio::task::spawn_blocking(move || check(&dir))
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(ApiError::bad_request)?;
    Ok(Json(c))
}

/// Records progress on the shared task.
#[derive(Clone)]
struct Progress(Arc<Mutex<Option<SetupTask>>>);

impl Progress {
    fn start(&self, root: &Path) -> ApiResult<()> {
        let mut t = self.0.lock().expect("setup lock");
        if t.as_ref().is_some_and(|t| t.state == SetupTaskState::Running) {
            return Err(ApiError::new(StatusCode::CONFLICT, "an import is already running"));
        }
        *t = Some(SetupTask {
            state: SetupTaskState::Running,
            root: shown(root),
            log: Vec::new(),
            error: None,
            report: Vec::new(),
            notes: Vec::new(),
            restarting: false,
        });
        Ok(())
    }

    fn update(&self, f: impl FnOnce(&mut SetupTask)) {
        if let Some(t) = self.0.lock().expect("setup lock").as_mut() {
            f(t);
        }
    }

    fn log(&self, line: String) {
        self.update(|t| {
            t.log.push(line);
            if t.log.len() > 200 {
                t.log.remove(0);
            }
        });
    }
}

/// Finish by restarting on `root`: under the desktop app, tell it to; a
/// server's owner does it by hand.
fn switch_to(state: &SharedState, progress: &Progress, root: &Path) {
    let desktop = state.config.desktop;
    progress.update(|t| {
        t.state = SetupTaskState::Done;
        t.restarting = desktop;
    });
    if desktop {
        // Read by the desktop app, which restarts the daemon on this root.
        println!("library {}", root.display());
    }
}

/// A target for a new library: a folder that holds none yet.
fn new_root(root: &str) -> ApiResult<PathBuf> {
    let root = PathBuf::from(root.trim());
    if !root.is_absolute() {
        return Err(ApiError::bad_request("give a full path for the library"));
    }
    if hyrust_migrate::is_hydrus_dir(&root) {
        return Err(ApiError::bad_request(
            "that folder is the Hydrus database itself; choose a folder inside or beside it for Hyrust's library",
        ));
    }
    Ok(root)
}

async fn import_hydrus(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<ImportHydrusBody>,
) -> ApiResult<(StatusCode, Json<SetupTask>)> {
    owner(&caller)?;
    let root = new_root(&body.root)?;
    if has_library(&root) {
        return Err(ApiError::bad_request(format!("{} already holds a Hyrust library; choose another folder", root.display())));
    }
    let db_dir = PathBuf::from(body.db_dir.trim());
    let c = {
        let d = db_dir.clone();
        tokio::task::spawn_blocking(move || check(&d))
            .await
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .map_err(ApiError::bad_request)?
    };
    if let Some(p) = c.problem {
        return Err(ApiError::bad_request(p));
    }
    let (Some(files), Some(thumbs)) = (c.files_dir.map(PathBuf::from), c.thumbs_dir.map(PathBuf::from)) else {
        return Err(ApiError::bad_request("could not tell where Hydrus keeps its files"));
    };
    let progress = Progress(Arc::clone(&state.setup.task));
    progress.start(&root)?;
    let (st, p) = (Arc::clone(&state), progress.clone());
    std::thread::spawn(move || {
        let made_dir = !root.exists();
        let run = || -> Result<hyrust_migrate::Report, String> {
            std::fs::create_dir_all(&root).map_err(|e| format!("cannot make {}: {e}", root.display()))?;
            // Use Hydrus's media folders in place: nothing is copied, and
            // new imports land beside Hydrus's files.
            // Written relative to the library when they share a drive, so
            // both keep working when the drive's letter changes.
            LibraryConfig {
                files_root: Some(portable(&root, &files)),
                thumbs_root: Some(portable(&root, &thumbs)),
                welcomed: true,
                ..Default::default()
            }
            .save(&root)
            .map_err(|e| e.to_string())?;
            let lib = Library::init(&root).map_err(|e| e.to_string())?;
            p.log(format!("new library at {}", root.display()));
            let opts = hyrust_migrate::Options {
                db_dir: db_dir.clone(),
                client_files: Some(files),
                batch: 20_000,
                mapping_batch: 1_000_000,
                update: false,
                downloaders: true,
                subscriptions: true,
                // This replaces Hydrus: subscriptions carry on as they
                // were there (paused ones stay paused).
                subscriptions_active: true,
            };
            let report = hyrust_migrate::migrate(&lib.store, &opts, &mut |line| p.log(line)).map_err(|e| e.to_string())?;
            Ok(report)
        };
        match run() {
            Ok(report) => {
                p.update(|t| {
                    t.report = report
                        .lines
                        .iter()
                        .map(|l| SetupReportLine { what: l.what.clone(), hydrus: l.hydrus, hyrust: l.hyrust })
                        .collect();
                    t.notes = report.notes.clone();
                });
                switch_to(&st, &p, &root);
            }
            Err(e) => {
                // Take back what was made, so the same folder can be tried again.
                for f in [Library::db_path(&root), LibraryConfig::path(&root)] {
                    let _ = std::fs::remove_file(f);
                }
                if made_dir {
                    let _ = std::fs::remove_dir(&root);
                }
                p.update(|t| {
                    t.state = SetupTaskState::Failed;
                    t.error = Some(e);
                });
            }
        }
    });
    let task = progress.0.lock().expect("setup lock").clone().expect("just started");
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// Switch to the library at a folder, making an empty one there if it holds
/// none.
async fn open(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<OpenLibraryBody>,
) -> ApiResult<Json<SetupTask>> {
    owner(&caller)?;
    let root = new_root(&body.root)?;
    let progress = Progress(Arc::clone(&state.setup.task));
    progress.start(&root)?;
    let r = root.clone();
    let made = tokio::task::spawn_blocking(move || -> Result<(), String> {
        if !has_library(&r) {
            drop(Library::init(&r).map_err(|e| e.to_string())?);
            LibraryConfig { welcomed: true, ..LibraryConfig::load(&r).map_err(|e| e.to_string())? }
                .save(&r)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if let Err(e) = made {
        progress.update(|t| {
            t.state = SetupTaskState::Failed;
            t.error = Some(e.clone());
        });
        return Err(ApiError::bad_request(e));
    }
    switch_to(&state, &progress, &root);
    Ok(Json(progress.0.lock().expect("setup lock").clone().expect("just started")))
}

/// `GET /setup/backups?path=`: the backups in a folder, newest first.
async fn backups(Extension(caller): Extension<Caller>, Query(q): Query<PathQuery>) -> ApiResult<Json<Vec<BackupEntry>>> {
    owner(&caller)?;
    let dir = PathBuf::from(q.path.trim());
    let list = tokio::task::spawn_blocking(move || backup::list(&dir))
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        list.into_iter()
            .map(|b| BackupEntry { path: shown(&b.path), created_ms: b.created_s * 1000, size: b.size })
            .collect(),
    ))
}

/// Make a library at `root` from a backup, then switch to it.
async fn restore(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<RestoreBody>,
) -> ApiResult<Json<SetupTask>> {
    owner(&caller)?;
    let root = new_root(&body.root)?;
    if has_library(&root) {
        return Err(ApiError::bad_request(format!(
            "{} already holds a Hyrust library; choose another folder (a backup is never restored over a library)",
            root.display()
        )));
    }
    let file = PathBuf::from(body.backup.trim());
    let progress = Progress(Arc::clone(&state.setup.task));
    progress.start(&root)?;
    let r = root.clone();
    let made = tokio::task::spawn_blocking(move || backup::restore(&file, &r).map_err(|e| e.to_string()))
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if let Err(e) = made {
        progress.update(|t| {
            t.state = SetupTaskState::Failed;
            t.error = Some(e.clone());
        });
        return Err(ApiError::bad_request(e));
    }
    switch_to(&state, &progress, &root);
    Ok(Json(progress.0.lock().expect("setup lock").clone().expect("just started")))
}

/// The library's files are in another folder now (a drive whose letter
/// changed, files moved, or a new empty folder after a loss). Saved in the
/// library's settings; the daemon restarts to use it.
async fn files_location(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<FilesLocationBody>,
) -> ApiResult<Json<SetupTask>> {
    owner(&caller)?;
    let files = PathBuf::from(body.files_root.trim());
    let thumbs = body.thumbs_root.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(PathBuf::from).unwrap_or_else(|| files.clone());
    for d in [&files, &thumbs] {
        if !d.is_absolute() {
            return Err(ApiError::bad_request("give a full path for the files folder"));
        }
        if !d.is_dir() {
            return Err(ApiError::bad_request(format!("{} is not a folder", d.display())));
        }
    }
    let root = state.library.root().to_path_buf();
    let progress = Progress(Arc::clone(&state.setup.task));
    progress.start(&root)?;
    let r = root.clone();
    let saved = tokio::task::spawn_blocking(move || {
        let c = LibraryConfig { files_root: Some(portable(&r, &files)), thumbs_root: Some(portable(&r, &thumbs)), ..LibraryConfig::load(&r)? };
        c.save(&r)?;
        // The f00..fff and t00..tff folders, for a folder that starts empty.
        c.layout(&r).create_dirs()?;
        Ok::<(), hyrust_library::LibraryError>(())
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if let Err(e) = saved {
        progress.update(|t| {
            t.state = SetupTaskState::Failed;
            t.error = Some(e.to_string());
        });
        return Err(ApiError::bad_request(e.to_string()));
    }
    switch_to(&state, &progress, &root);
    Ok(Json(progress.0.lock().expect("setup lock").clone().expect("just started")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_root_skips_folders_with_a_library() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("hyrust");
        assert_eq!(free_root(base.clone()), base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(Library::db_path(&base), b"").unwrap();
        assert_eq!(free_root(base.clone()), dir.path().join("hyrust-2"));
    }
}
