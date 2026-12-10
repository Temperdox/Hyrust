//! The Hydrus Client API, served by Hyrust so that the tools built for
//! Hydrus (Hydrus Companion, Hydrus Web, tagging scripts, mobile boorus)
//! work unchanged. It is its own router on Hydrus's default port, 45869,
//! with Hydrus's paths, headers, envelope and permission numbers, mapped
//! onto the library. Access keys are the same keys the native API uses.

mod access;
mod args;
mod edits;
mod files;
mod misc;
mod reply;
mod services;
mod urls;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::http::HeaderName;
use axum::routing::{get, post};
use axum::{Router, middleware};
use tower_http::trace::TraceLayer;

pub use access::HydrusState;
pub use reply::{CLIENT_API_VERSION, HYDRUS_VERSION};

use crate::SharedState;

async fn not_found() -> reply::HyError {
    reply::HyError::not_found("no such Client API path")
}

pub fn router(state: SharedState) -> Router {
    let big = DefaultBodyLimit::max(8 * 1024 * 1024 * 1024);
    Router::new()
        .route("/", get(misc::welcome))
        .route("/api_version", get(access::api_version))
        .route("/request_new_permissions", get(access::request_new_permissions))
        .route("/session_key", get(access::session_key))
        .route("/verify_access_key", get(access::verify_access_key))
        .route("/client_info", get(access::client_info))
        .route("/get_service", get(services::get_service))
        .route("/get_services", get(services::get_services))
        .route("/add_files/add_file", post(edits::add_file).layer(big))
        .route("/add_files/generate_hashes", post(edits::generate_hashes).layer(big))
        .route("/add_files/delete_files", post(edits::delete_files))
        .route("/add_files/undelete_files", post(edits::undelete_files))
        .route("/add_files/clear_file_deletion_record", post(edits::clear_file_deletion_record))
        .route("/add_files/migrate_files", post(edits::migrate_files))
        .route("/add_files/archive_files", post(edits::archive_files))
        .route("/add_files/unarchive_files", post(edits::unarchive_files))
        .route("/add_urls/get_url_files", get(urls::get_url_files))
        .route("/add_urls/get_url_info", get(urls::get_url_info))
        .route("/add_urls/add_url", post(urls::add_url))
        .route("/add_urls/associate_url", post(urls::associate_url))
        .route("/add_tags/clean_tags", get(edits::clean_tags))
        .route("/add_tags/search_tags", get(edits::search_tags))
        .route("/add_tags/get_siblings_and_parents", get(edits::get_siblings_and_parents))
        .route("/add_tags/get_favourite_tags", get(edits::get_favourite_tags))
        .route("/add_tags/set_favourite_tags", post(edits::set_favourite_tags))
        .route("/add_tags/add_tags", post(edits::add_tags))
        .route("/add_notes/set_notes", post(edits::set_notes))
        .route("/add_notes/delete_notes", post(edits::delete_notes))
        .route("/get_files/search_files", get(files::search_files))
        .route("/get_files/file_hashes", get(files::file_hashes))
        .route("/get_files/file_metadata", get(files::file_metadata))
        .route("/get_files/file", get(files::file))
        .route("/get_files/thumbnail", get(files::thumbnail))
        .route("/get_files/file_path", get(files::file_path))
        .route("/get_files/thumbnail_path", get(files::thumbnail_path))
        .route("/get_files/local_file_storage_locations", get(files::local_file_storage_locations))
        .route("/get_files/render", get(files::render))
        .route("/manage_cookies/get_cookies", get(misc::get_cookies))
        .route("/manage_cookies/set_cookies", post(misc::set_cookies))
        .route("/manage_headers/get_headers", get(misc::get_headers))
        .route("/manage_headers/set_headers", post(misc::set_headers))
        .route("/manage_headers/set_user_agent", post(misc::set_user_agent))
        .route("/manage_pages/get_pages", get(misc::get_pages))
        .route("/manage_pages/get_page_info", get(misc::get_page_info))
        .route("/manage_pages/get_media_viewers", get(misc::get_media_viewers))
        .route("/manage_pages/add_files", post(misc::add_files))
        .route("/manage_pages/focus_page", post(misc::focus_page))
        .route("/manage_pages/refresh_page", post(misc::refresh_page))
        .route("/manage_pages/close_page", post(misc::close_page))
        .route("/manage_pages/new_page", post(misc::new_page))
        .route("/manage_popups/get_popups", get(misc::get_popups))
        .route("/manage_popups/add_popup", post(misc::popup_action))
        .route("/manage_popups/call_user_callable", post(misc::popup_action))
        .route("/manage_popups/cancel_popup", post(misc::popup_action))
        .route("/manage_popups/dismiss_popup", post(misc::popup_action))
        .route("/manage_popups/finish_popup", post(misc::popup_action))
        .route("/manage_popups/finish_and_dismiss_popup", post(misc::popup_action))
        .route("/manage_popups/update_popup", post(misc::popup_action))
        .route("/manage_services/get_pending_counts", get(misc::get_pending_counts))
        .route("/manage_services/commit_pending", post(misc::pending_action))
        .route("/manage_services/forget_pending", post(misc::pending_action))
        .route("/manage_file_relationships/get_file_relationships", get(misc::get_file_relationships))
        .route("/manage_file_relationships/get_potentials_count", get(misc::get_potentials_count))
        .route("/manage_file_relationships/get_potential_pairs", get(misc::get_potential_pairs))
        .route("/manage_file_relationships/get_random_potentials", get(misc::relationships_unsupported))
        .route("/manage_file_relationships/remove_potentials", post(misc::relationships_unsupported))
        .route("/manage_file_relationships/set_file_relationships", post(misc::set_file_relationships))
        .route("/manage_file_relationships/set_kings", post(misc::set_kings))
        .route("/manage_database/force_commit", post(misc::database_action))
        .route("/manage_database/lock_on", post(misc::database_action))
        .route("/manage_database/lock_off", post(misc::database_action))
        .route("/manage_database/mr_bones", get(misc::mr_bones))
        .route("/manage_database/get_client_options", get(misc::get_client_options))
        .fallback(not_found)
        .layer(middleware::from_fn_with_state(Arc::clone(&state), access::authenticate))
        .layer(middleware::from_fn_with_state(Arc::clone(&state), crate::metrics::count_hydrus))
        .layer(crate::auth::cors(
            state.config.no_auth,
            &[
                HeaderName::from_static(access::ACCESS_HEADER),
                HeaderName::from_static(access::SESSION_HEADER),
            ],
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

pub async fn serve(state: SharedState, addr: SocketAddr, tls: Option<&crate::tls::Tls>) -> std::io::Result<()> {
    serve_until(state, addr, tls, crate::shutdown_signal())
    .await
}

/// `serve`, stopping when `shutdown` completes.
pub async fn serve_until(
    state: SharedState,
    addr: SocketAddr,
    tls: Option<&crate::tls::Tls>,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let up = Arc::clone(&state);
    let app = router(state);
    // Marked up once the port is bound, inside serve_on; a bind failure
    // returns before this matters.
    up.metrics.hydrus_up.store(true, std::sync::atomic::Ordering::Relaxed);
    let res = crate::tls::serve_on(addr, app, tls, "hydrus-compatible client api", shutdown).await;
    up.metrics.hydrus_up.store(false, std::sync::atomic::Ordering::Relaxed);
    res
}
