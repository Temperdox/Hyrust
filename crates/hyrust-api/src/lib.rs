//! The native Hyrust HTTP API, version 1.
//!
//! Every route lives under `/api/v1`. Responses are JSON except file content
//! and thumbnails, using the wire types from `hyrust-api-types`.
//! Authentication is an access key in `Authorization: Bearer`, the
//! `Hyrust-Access-Key` header, or `?access_key=`, with the same permission
//! set as Hydrus's Client API. A daemon bound to loopback may run with
//! authentication disabled.

pub mod accounts;
pub mod backup;
pub mod booru;
pub mod discovery;
pub mod friends;
pub mod guard;
pub mod identity;
mod auth;
mod handlers;
pub mod hybooru;
mod hybooru_items;
pub mod hydrus;
pub mod metrics;
pub mod nexus;
pub mod vellum;
pub mod presence;
mod safe_headers;
pub mod access;
pub mod server_log;
pub mod setup;
pub mod social;
pub mod tls;
pub mod uptime;
pub mod visibility;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{
    Json, Router, middleware,
    routing::{delete, get, post, put},
};
use hyrust_api_types::ErrorResponse;
use hyrust_library::{Library, LibraryError};
use tower_http::trace::TraceLayer;

pub use auth::Caller;
pub use hyrust_api_types::API_VERSION;

#[derive(Clone, Debug, Default)]
pub struct ApiConfig {
    /// Treat every request as fully privileged. Only safe on loopback.
    pub no_auth: bool,
    /// Where the native API listens, for the status page.
    pub bind: Option<SocketAddr>,
    /// Where the Hydrus-compatible API listens, if it is on.
    pub hydrus_bind: Option<SocketAddr>,
    /// The port the booru listens on, if it is served: told to clients in
    /// `/version`.
    pub booru_port: Option<u16>,
    /// Mark session cookies Secure (the API is served over HTTPS).
    pub secure_cookies: bool,
    /// The listeners serve HTTPS: told to clients in `/ports`.
    pub https: bool,
    /// Where the management API and the booru are reached from outside, as
    /// the owner says: told to clients in `/ports`.
    pub public_url: Option<String>,
    pub booru_public_url: Option<String>,
    /// The discovery listener runs, and the booru says where the other
    /// listeners are (`discovery`).
    pub discovery: bool,
    /// Run by the desktop app (`--control-stdin`), which restarts the daemon
    /// on another library when told to.
    pub desktop: bool,
    /// Origins of other sites' pages that may use the API when sign-in is
    /// off (`--allow-origin`); see `auth::foreign_origin`.
    pub allowed_origins: Vec<String>,
}

pub struct AppState {
    pub library: Arc<Library>,
    pub config: ApiConfig,
    /// Background job runner. The daemon starts its loop; tests may leave it
    /// idle.
    pub jobs: Arc<hyrust_jobs::Runner>,
    /// Session keys and boot facts of the Hydrus-compatible API.
    pub hydrus: hydrus::HydrusState,
    /// Request counters and connection counts for `GET /status`.
    pub metrics: Arc<metrics::Metrics>,
    /// The library import or switch in progress (`/setup`).
    pub setup: setup::SetupState,
    /// Whether a backup is running and how the last one went (`/backup`).
    pub backup: backup::BackupState,
    /// Counts wrong passwords and sign-ups, to slow guessing and floods.
    pub guard: guard::Guard,
    /// Nexus's queue: site checks and downloads to the NAS. The daemon
    /// starts it; tests may leave it idle.
    pub nexus: Arc<hyrust_nexus::Nexus>,
}

/// Nexus's queue for a library, sharing the job runner's fetcher (and so
/// its pacing, routes and cookies).
pub fn nexus_for(library: &Arc<Library>, jobs: &Arc<hyrust_jobs::Runner>) -> Arc<hyrust_nexus::Nexus> {
    hyrust_nexus::Nexus::new(Arc::clone(library), Arc::clone(jobs.fetcher()))
}

pub type SharedState = Arc<AppState>;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }
}

impl From<LibraryError> for ApiError {
    fn from(e: LibraryError) -> Self {
        let status = match &e {
            LibraryError::NoSuchFile(_)
            | LibraryError::NoSuchService(_)
            | LibraryError::NoSuchJob(_)
            | LibraryError::NoSuchSubscription(_)
            | LibraryError::NoSuchPage(_)
            | LibraryError::NoSuchGame(_)
            | LibraryError::NoSuchCollection(_)
            | LibraryError::NoSuchStory(_) => StatusCode::NOT_FOUND,
            LibraryError::Forbidden(_) => StatusCode::FORBIDDEN,
            LibraryError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            LibraryError::Query(_) | LibraryError::Tag(_) | LibraryError::Invalid(_) | LibraryError::NotMedia(_) => {
                StatusCode::BAD_REQUEST
            }
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self::new(status, e.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut res = (self.status, Json(ErrorResponse { error: self.message.clone(), status: self.status.as_u16() })).into_response();
        // for the log of refused and failed requests
        res.extensions_mut().insert(server_log::Refusal(self.message));
        res
    }
}

pub type ApiResult<T> = std::result::Result<T, ApiError>;

/// Run a blocking library call on the blocking pool.
pub async fn blocking<T, F>(f: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> hyrust_library::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("task failed: {e}"),
            )
        })?
        .map_err(ApiError::from)
}

/// The API plus, optionally, a static web app served at `/` with SPA fallback.
pub fn router_with_web(state: SharedState, web_dir: Option<std::path::PathBuf>) -> Router {
    let app = router(state);
    match web_dir {
        Some(dir) => {
            let index = dir.join("index.html");
            let files = tower_http::services::ServeDir::new(&dir)
                .fallback(tower_http::services::ServeFile::new(index));
            let web = Router::new()
                .fallback_service(files)
                .layer(axum::middleware::from_fn(web_cache_headers));
            app.fallback_service(web).layer(axum::middleware::from_fn(safe_headers::add)).layer(compression())
        }
        None => app.layer(axum::middleware::from_fn(safe_headers::add)).layer(compression()),
    }
}

/// Text worth compressing: pages, scripts, styles, JSON and SVG. Pictures,
/// video and thumbnail packs are compressed already, the event stream must
/// flow as it is written, and byte ranges and responses that already carry
/// an encoding are left alone by the layer itself.
#[derive(Clone, Copy)]
struct Compressible;

impl tower_http::compression::Predicate for Compressible {
    fn should_compress<B>(&self, res: &axum::http::Response<B>) -> bool
    where
        B: axum::body::HttpBody,
    {
        let ct = res
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let ct = ct.split(';').next().unwrap_or("").trim();
        (ct.starts_with("text/") && ct != "text/event-stream")
            || matches!(ct, "application/json" | "application/javascript" | "image/svg+xml" | "application/manifest+json")
    }
}

/// gzip (flate2's pure-Rust backend) for the web app, the API and the booru.
pub(crate) fn compression() -> tower_http::compression::CompressionLayer<impl tower_http::compression::Predicate> {
    use tower_http::compression::predicate::{Predicate, SizeAbove};
    tower_http::compression::CompressionLayer::new()
        .gzip(true)
        .compress_when(SizeAbove::new(1024).and(Compressible))
}

/// Cache policy for the web app: hashed assets are immutable, everything else
/// (the page itself) must be revalidated so a new deploy is picked up on the
/// next load.
async fn web_cache_headers(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let immutable = req.uri().path().starts_with("/assets/");
    let mut res = next.run(req).await;
    let value = if immutable {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    res.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static(value),
    );
    res
}

pub fn router(state: SharedState) -> Router {
    uptime::start(&state);
    let no_auth = state.config.no_auth;
    let api = Router::new()
        .route("/version", get(handlers::version))
        .route("/ports", get(discovery::on_api))
        .route("/server/local", get(discovery::local))
        .route("/server/prove", get(discovery::prove))
        .route("/verify", get(handlers::verify))
        .route("/services", get(handlers::services))
        .route("/stats", get(handlers::stats))
        .route("/stats/activity", get(handlers::activity))
        .route("/status", get(handlers::status))
        .route("/uptime", get(uptime::uptime))
        .route("/events", get(handlers::events))
        .route("/pages", get(handlers::pages_list))
        .route(
            "/pages/{id}",
            get(handlers::page_get)
                .put(handlers::page_put)
                .delete(handlers::page_delete),
        )
        .route("/pages/{id}/files", get(handlers::page_files))
        .route("/vellum/search", post(vellum::search))
        .route("/vellum/tags", get(vellum::tags))
        .route("/vellum/tags/rename", post(vellum::rename_tag))
        .route("/vellum/tags/remove", post(vellum::remove_tag))
        .route("/vellum/authors", get(vellum::authors))
        .route("/vellum/authors/{name}/avatar", get(vellum::avatar))
        .route("/vellum/authors/{name}/look", axum::routing::put(vellum::put_author_look))
        .route("/vellum/look", get(vellum::get_look).put(vellum::put_look))
        .route("/vellum/looks/clear", post(vellum::clear_looks))
        .route("/vellum/save", post(vellum::save).layer(axum::extract::DefaultBodyLimit::max(96 * 1024 * 1024)))
        .route("/vellum/exists", get(vellum::exists))
        .route("/vellum/merge", post(vellum::merge))
        .route("/vellum/series/order", post(vellum::series_order))
        .route("/vellum/import", post(vellum::import_vellum))
        .route("/vellum/stories/{id}", get(vellum::get_story).patch(vellum::edit_story).delete(vellum::delete_story))
        .route("/vellum/stories/{id}/similar", get(vellum::similar))
        .route("/vellum/stories/{id}/file", axum::routing::put(vellum::import_file).layer(axum::extract::DefaultBodyLimit::max(96 * 1024 * 1024)))
        .route("/vellum/stories/{id}/chapters/{chapter}", get(vellum::chapter).delete(vellum::delete_chapter))
        .route("/nexus/search", post(nexus::search))
        .route("/nexus/tags", get(nexus::tags))
        .route("/nexus/collections", get(nexus::collections).post(nexus::create_collection))
        .route("/nexus/collections/remove", post(nexus::remove_collection))
        .route("/nexus/collections/games", post(nexus::collect_games))
        .route("/nexus/games", post(nexus::add_game))
        .route("/nexus/games/from-url", post(nexus::add_game_from_url))
        .route("/nexus/games/take", post(friends::take))
        .route("/nexus/games/have", post(friends::have))
        .route("/nexus/deleted", get(nexus::deleted_games))
        .route("/nexus/deleted/have", post(nexus::deleted_have))
        .route("/nexus/deleted/{id}", axum::routing::delete(nexus::forget_deleted).put(nexus::mark_deleted))
        .route("/nexus/sharing", get(friends::get_sharing).put(friends::put_sharing))
        .route("/nexus/people", get(friends::owner_people))
        .route("/nexus/games/{id}", get(nexus::get_game).patch(nexus::edit_game).delete(nexus::delete_game))
        .route("/nexus/games/{id}/cover", axum::routing::put(nexus::put_cover).layer(axum::extract::DefaultBodyLimit::max(33 * 1024 * 1024)))
        .route("/nexus/games/{id}/banner", axum::routing::put(nexus::put_banner).layer(axum::extract::DefaultBodyLimit::max(33 * 1024 * 1024)))
        .route("/nexus/games/{id}/screenshots", axum::routing::put(nexus::add_screenshot).layer(axum::extract::DefaultBodyLimit::max(33 * 1024 * 1024)))
        .route("/nexus/games/{id}/screenshots/{name}", axum::routing::delete(nexus::remove_screenshot))
        .route("/nexus/games/{id}/pictures", get(nexus::pictures))
        .route("/nexus/games/{id}/picture", post(nexus::set_picture))
        .route("/nexus/images/{name}", get(nexus::image))
        .route("/nexus/import/gamevault", post(nexus::import_gamevault))
        .route("/nexus/settings", get(nexus::get_settings).put(nexus::put_settings))
        .route("/nexus/check", post(nexus::check))
        .route("/nexus/tasks", get(nexus::tasks))
        .route("/nexus/tasks/{id}", axum::routing::delete(nexus::remove_task))
        .route("/nexus/tasks/{id}/{what}", post(nexus::control_task))
        .route("/nexus/games/{id}/download", post(nexus::download))
        // archives are games: many GB, streamed both ways
        .route("/nexus/games/{id}/archives", axum::routing::put(nexus::put_archive).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/nexus/games/{id}/archives/{name}", get(nexus::get_archive).delete(nexus::delete_archive))
        .route("/nexus/games/{id}/install", axum::routing::put(nexus::put_install))
        .route("/nexus/games/{id}/played", post(nexus::played))
        .route("/nexus/games/{id}/folder", get(nexus::folder).put(nexus::put_folder).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/nexus/games/{id}/place", get(nexus::game_place))
        .route("/nexus/games/{id}/folder-finish", post(nexus::finish_folder))
        .route("/nexus/games/{id}/folder/{*path}", get(nexus::folder_file).put(nexus::put_folder_file).layer(axum::extract::DefaultBodyLimit::disable()))
        .route(
            "/search",
            get(handlers::search_get).post(handlers::search_post),
        )
        .route("/files/by-hash/{sha256}", get(handlers::file_by_hash))
        .route("/files/thumbnails", get(handlers::file_thumbnails_pack))
        .route("/files/summaries", post(handlers::files_summaries))
        .route("/files/{id}", get(handlers::file_detail))
        .route("/files/{id}/content", get(handlers::file_content))
        .route("/files/{id}/thumbnail", get(handlers::file_thumbnail))
        .route("/files/{id}/preview", get(handlers::file_preview))
        .route("/files/{id}/similar", get(handlers::file_similar))
        .route("/files/{id}/tags", post(handlers::file_tags))
        .route("/files/{id}/notes", put(handlers::file_notes_put))
        .route("/files/{id}/urls", post(handlers::file_urls_edit))
        .route("/files/{id}/rating", put(handlers::file_rating_put))
        .route("/files/tags", post(handlers::files_tags))
        .route("/files/tags-summary", post(handlers::files_tags_summary))
        .route("/files/archive", post(handlers::files_archive))
        .route("/files/inbox", post(handlers::files_inbox))
        .route("/files/trash", post(handlers::files_trash))
        .route("/files/match", post(handlers::files_match))
        .route("/files/restore", post(handlers::files_restore))
        .route("/files/purge", post(handlers::files_purge))
        .route("/files/discard", post(handlers::files_discard))
        .route("/files/download-again", post(handlers::files_download_again))
        .route("/import/deleted", put(handlers::import_deleted_put))
        .route("/files/arrange", post(handlers::files_arrange))
        .route("/duplicates", get(handlers::duplicates))
        .route("/quality", get(handlers::quality_stats))
        .route("/quality/scan", post(handlers::quality_scan).delete(handlers::quality_stop))
        .route("/duplicates/stats", get(handlers::duplicates_stats))
        .route("/duplicates/pairs", get(handlers::duplicates_pairs))
        .route("/duplicates/search", post(handlers::duplicates_search))
        .route("/duplicates/decide", post(handlers::duplicates_decide))
        .route("/duplicates/batch", post(handlers::duplicates_batch))
        .route("/notices", get(handlers::notices_get).post(handlers::notices_post).delete(handlers::notices_clear))
        .route("/notices/read", post(handlers::notices_read))
        .route("/notices/{id}", delete(handlers::notice_delete))
        .route("/files/{id}/relationships", get(handlers::file_relationships))
        .route("/import/paths", post(handlers::import_paths))
        .route("/import/web", post(handlers::import_web))
        .route("/import/web/plan", post(handlers::import_web_plan))
        .route(
            "/import/upload",
            post(handlers::import_upload)
                .layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024 * 1024)),
        )
        .route("/fingerprints", get(handlers::fingerprints_list).post(handlers::fingerprints_create))
        .route("/fingerprints/{key}", get(handlers::fingerprint_get).delete(handlers::fingerprint_delete))
        .route("/fingerprints/{key}/next", get(handlers::fingerprint_next))
        .route("/fingerprints/{key}/scores", post(handlers::fingerprint_scores).layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)))
        .route("/fingerprints/{key}/detail/{file}", post(handlers::fingerprint_detail).layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024)))
        .route("/fingerprints/{key}/tags", get(handlers::fingerprint_tags))
        .route("/fingerprints/{key}/uncond", get(handlers::fingerprint_uncond).post(handlers::fingerprint_uncond_put).layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024)))
        .route("/fingerprints/{key}/embed", get(handlers::fingerprint_embed))
        .route("/fingerprints/{key}/file", get(handlers::fingerprint_download))
        .route("/tags/autocomplete", get(handlers::autocomplete))
        .route("/tags/rules", get(handlers::tag_rules_get).put(handlers::tag_rules_put))
        .route(
            "/jobs",
            get(handlers::jobs_list).post(handlers::jobs_create),
        )
        .route(
            "/jobs/{id}",
            get(handlers::job_get).delete(handlers::job_delete),
        )
        .route("/jobs/{id}/items", get(handlers::job_items))
        .route("/jobs/{id}/log", get(handlers::job_log))
        .route("/jobs/{id}/pause", post(handlers::job_pause))
        .route("/jobs/{id}/resume", post(handlers::job_resume))
        .route("/jobs/{id}/cancel", post(handlers::job_cancel))
        .route("/downloaders", get(handlers::downloaders))
        .route("/downloaders/import", post(handlers::downloaders_import))
        .route(
            "/subscriptions",
            get(handlers::subscriptions_list).post(handlers::subscriptions_create),
        )
        .route(
            "/subscriptions/{id}",
            get(handlers::subscription_get)
                .put(handlers::subscription_update)
                .delete(handlers::subscription_delete),
        )
        .route("/subscriptions/paused-together", get(handlers::subscriptions_paused_together))
        .route("/subscriptions/pause-all", post(handlers::subscriptions_pause_all))
        .route("/subscriptions/resume-all", post(handlers::subscriptions_resume_all))
        .route("/subscriptions/{id}/run", post(handlers::subscription_run))
        .route("/subscriptions/{id}/clear-failures", post(handlers::subscription_clear_failures))
        .route(
            "/subscriptions/{id}/pause",
            post(handlers::subscription_pause),
        )
        .route(
            "/subscriptions/{id}/resume",
            post(handlers::subscription_resume),
        )
        .route("/network", get(handlers::network_get).put(handlers::network_put))
        .route("/network/cookies", post(handlers::cookies_put))
        .route("/network/cookies/{domain}", delete(handlers::cookies_delete))
        .route("/network/routes/{name}/test", post(handlers::route_test))
        .route("/network/solver/test", post(handlers::solver_test))
        .route(
            "/access-keys",
            get(handlers::access_keys_list).post(handlers::access_keys_create),
        )
        .route("/access-keys/current", delete(handlers::access_keys_revoke_own))
        .route("/access-keys/{key}", delete(handlers::access_keys_revoke))
        .route("/access-keys/{key}/role", put(handlers::access_keys_set_role))
        .route("/access-keys/{key}/sees", put(handlers::access_keys_set_sees))
        .route("/access-keys/{key}/staff", delete(handlers::access_keys_make_bot))
        .route("/access-keys/{key}/reveal", get(handlers::access_keys_reveal))
        .route("/access-keys/companion", post(handlers::access_keys_companion))
        .route("/access-keys/{key}/regenerate", post(handlers::access_keys_regenerate))
        .route("/access-keys/{key}/permissions", put(handlers::access_keys_set_permissions))
        .route("/content-rules", get(handlers::content_rules_get).put(handlers::content_rules_put))
        .route("/tagging-rules", get(handlers::tagging_rules_get).put(handlers::tagging_rules_put))
        .route("/source-tags", get(handlers::source_tags_get).put(handlers::source_tags_put))
        .route("/source-tags/missing", get(handlers::source_tags_missing))
        .route("/source-tags/apply", post(handlers::source_tags_apply))
        .route("/tagging-rules/mine", get(handlers::tagging_rules_mine))
        .route("/tagging-rules/clear-ai-tags", post(handlers::clear_ai_tags))
        .route("/rebuild-index", post(handlers::rebuild_index))
        .nest("/hybooru", hybooru::router())
        .merge(accounts::router())
        .merge(setup::router())
        .merge(backup::router())
        .merge(identity::router())
        .merge(server_log::router())
        // inside the sign-in check, so it knows who asked
        .layer(middleware::from_fn(server_log::log_requests))
        .layer(middleware::from_fn_with_state(Arc::clone(&state), metrics::count_native))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            auth::authenticate,
        ))
        .with_state(state);
    Router::new()
        .nest("/api/v1", api)
        .layer(auth::cors(no_auth, &[]))
        .layer(TraceLayer::new_for_http())
}

/// Resolves when the daemon is asked to stop, however that is asked:
/// ctrl-c everywhere; SIGTERM (`kill`, systemd, Docker, TrueNAS) and
/// SIGHUP on Unix; on Windows the console being closed, the user logging
/// off or the computer shutting down. Every listener waits on its own
/// copy, so all of them hear it. Before 2026-12-09 only ctrl-c was heard,
/// and a plain `kill` ended the daemon on the spot.
pub async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut term), Ok(mut hup)) = (signal(SignalKind::terminate()), signal(SignalKind::hangup())) else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
            _ = hup.recv() => {}
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_break, ctrl_close, ctrl_logoff, ctrl_shutdown};
        let (Ok(mut close), Ok(mut brk), Ok(mut logoff), Ok(mut down)) = (ctrl_close(), ctrl_break(), ctrl_logoff(), ctrl_shutdown()) else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = close.recv() => {}
            _ = brk.recv() => {}
            _ = logoff.recv() => {}
            _ = down.recv() => {}
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Serves the native API (and the web app, when given) on `addr`, over
/// HTTPS when `tls` is set.
pub async fn serve(
    state: SharedState,
    addr: SocketAddr,
    web_dir: Option<std::path::PathBuf>,
    tls: Option<&tls::Tls>,
) -> std::io::Result<()> {
    serve_until(state, addr, web_dir, tls, async {
        shutdown_signal().await;
        tracing::info!("asked to stop: finishing the requests under way");
    })
    .await
}

/// `serve`, stopping when `shutdown` completes (the desktop app stops and
/// starts listeners one at a time).
pub async fn serve_until(
    state: SharedState,
    addr: SocketAddr,
    web_dir: Option<std::path::PathBuf>,
    tls: Option<&tls::Tls>,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    if let Some(dir) = &web_dir {
        tracing::info!("serving web app from {}", dir.display());
    }
    tls::serve_on(addr, router_with_web(state, web_dir), tls, "hyrust api", shutdown).await
}
