//! The booru: a browsing front end for the library on its own port (8872
//! by default), served by the daemon itself, so there is nothing else to
//! install or keep running. It replaces the Python gateway that proxied a
//! Hybooru-compatible API: the same page talks to the same paths
//! (`/api/post`, `/api/tags`, `/api/ids`, `/files/…`), answered here
//! straight from the library through `hybooru::router`.
//!
//! People sign in with their accounts (or through single sign-on, or a
//! trusted proxy); guests browse when the owner allows it, under the
//! content rules for guests. Signing in sets the `hyrust_session` cookie
//! on the booru's own address. Access keys work too, for scripts.
//!
//! The pages are built in (`apps/booru/`); `--booru-dir` serves them from a
//! directory instead, to change them without rebuilding. So is Blockly, for
//! the settings page's search builder (`apps/booru/vendor/`, vetted: see the
//! dependency policy), which the page loads only when the settings open.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};

use crate::{ApiError, Caller, SharedState, accounts, hybooru, identity};

const INDEX: &str = include_str!("../../../apps/booru/index.html");
const LOGIN: &str = include_str!("../../../apps/booru/login.html");

/// The vendored Blockly files, by their path under `/vendor/`. The version is
/// in the path, so they can be cached for good.
macro_rules! vendored {
    ($($p:literal),* $(,)?) => { &[$(($p, include_bytes!(concat!("../../../apps/booru/vendor/", $p)) as &[u8])),*] };
}
static VENDOR: &[(&str, &[u8])] = vendored![
    "blockly-13.5.0/blockly_compressed.js",
    "blockly-13.5.0/en.js",
    "blockly-13.5.0/block-dynamic-connection.js",
    "blockly-13.5.0/media/1x1.gif",
    "blockly-13.5.0/media/delete-icon.svg",
    "blockly-13.5.0/media/dropdown-arrow.svg",
    "blockly-13.5.0/media/foldout-icon.svg",
    "blockly-13.5.0/media/handclosed.cur",
    "blockly-13.5.0/media/handdelete.cur",
    "blockly-13.5.0/media/handopen.cur",
    "blockly-13.5.0/media/pilcrow.png",
    "blockly-13.5.0/media/quote0.png",
    "blockly-13.5.0/media/quote1.png",
    "blockly-13.5.0/media/resize-handle.svg",
    "blockly-13.5.0/media/sprites.svg",
];
/// Gzipped copies of the text files (the scripts are about 700 KB, 195 KB
/// gzipped), made once, the first time any is asked for.
static VENDOR_GZ: OnceLock<Vec<Option<Vec<u8>>>> = OnceLock::new();

#[derive(Clone)]
struct Pages {
    dir: Option<PathBuf>,
}

impl Pages {
    fn get(&self, name: &str, built_in: &'static str) -> Html<String> {
        if let Some(d) = &self.dir
            && let Ok(text) = std::fs::read_to_string(d.join(name))
        {
            return Html(text);
        }
        Html(built_in.to_string())
    }
}

pub fn router(state: SharedState, dir: Option<PathBuf>) -> Router {
    use axum::routing::get;
    let pages = Pages { dir };
    let index_pages = pages.clone();
    let login_pages = pages.clone();
    let vendor_pages = pages;
    let api = hybooru::router()
        // listings must always be fresh: deletions show on reload
        .layer(middleware::map_response(|mut res: Response| async move {
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res
        }));
    Router::new()
        .route("/", get(move || async move { index_pages.get("index.html", INDEX) }))
        .route("/login", get(move || async move { login_pages.get("login.html", LOGIN) }))
        .route("/logout", get(logout))
        .route("/health", get(|| async { "ok" }))
        // where the server's other listeners are, while discovery is on
        .route("/api/v1/ports", get(crate::discovery::shared))
        .route("/vendor/{*path}", get(move |path: Path<String>, headers: HeaderMap| vendor(vendor_pages.clone(), path, headers)))
        .route("/auth/oidc/start", get(identity::booru_oidc_start))
        .route("/auth/oidc/callback", get(identity::booru_oidc_callback))
        .merge(accounts::public_router())
        .merge(api)
        .layer(middleware::from_fn_with_state(Arc::clone(&state), authenticate))
        .layer(middleware::from_fn(crate::safe_headers::add))
        .layer(crate::compression())
        .with_state(state)
}

fn vendor_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("js") => "text/javascript; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("cur") => "image/x-icon",
        _ => "application/octet-stream",
    }
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    enc.write_all(bytes).and_then(|_| enc.finish()).expect("gzip into memory")
}

/// A vendored file: from `--booru-dir`'s `vendor/` when it has it, else built
/// in, gzipped for browsers that take gzip.
async fn vendor(pages: Pages, Path(path): Path<String>, headers: HeaderMap) -> Response {
    let mime = vendor_type(&path);
    let reply = |body: Vec<u8>, gz: bool| {
        let mut res = body.into_response();
        let h = res.headers_mut();
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=31536000, immutable"));
        h.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
        if gz {
            h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
        res
    };
    if let Some(d) = &pages.dir
        && !path.contains('\\')
        && !path.contains(':')
        && path.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
        && let Ok(root) = std::fs::canonicalize(d.join("vendor"))
        && let Ok(target) = std::fs::canonicalize(d.join("vendor").join(&path))
        && target.starts_with(&root)
        && let Ok(bytes) = std::fs::read(&target)
    {
        return reply(bytes, false);
    }
    let Some(i) = VENDOR.iter().position(|(p, _)| *p == path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let takes_gzip = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|e| e.split(';').next().is_some_and(|e| e.trim().eq_ignore_ascii_case("gzip"))));
    let text = mime.starts_with("text/") || mime == "image/svg+xml";
    if takes_gzip && text {
        let all = match VENDOR_GZ.get() {
            Some(all) => all,
            None => {
                let made = tokio::task::spawn_blocking(|| {
                    VENDOR.iter().map(|(p, b)| {
                        let t = vendor_type(p);
                        (t.starts_with("text/") || t == "image/svg+xml").then(|| gzip(b))
                    }).collect::<Vec<_>>()
                })
                .await
                .expect("gzip task");
                VENDOR_GZ.get_or_init(|| made)
            }
        };
        if let Some(gz) = &all[i] {
            return reply(gz.clone(), true);
        }
    }
    reply(VENDOR[i].1.to_vec(), false)
}

/// Sign out from a link: end the session and go to the sign-in page.
async fn logout(State(state): State<SharedState>, req: Request) -> Response {
    if let Some(t) = crate::auth::credential(&req).filter(|t| t.starts_with(hyrust_library::accounts::TOKEN_PREFIX)) {
        let lib = Arc::clone(&state.library);
        let _ = crate::blocking(move || lib.log_out(&t)).await;
    }
    let mut res = Redirect::to("/login").into_response();
    res.headers_mut().insert(header::SET_COOKIE, accounts::session_cookie(&state, "", 0));
    res
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The page somebody kicked or banned gets in place of the booru: what
/// happened, why, and how long is left, counting down.
fn blocked_page(b: &hyrust_api_types::Blocked) -> Response {
    let (title, lead) = match b.kind {
        hyrust_api_types::BlockKind::Kick => ("Kicked", "You have been kicked from this Hyrust."),
        hyrust_api_types::BlockKind::Ban => ("Banned", "You are banned from this Hyrust."),
    };
    let reason = if b.reason.is_empty() {
        String::new()
    } else {
        format!(
            "<p class=\"why\"><span>Reason</span>{}</p>",
            escape(&b.reason)
        )
    };
    let left = match b.until_ms {
        Some(u) => format!(
            "<p class=\"left\"><span>Time left</span><b id=\"left\" data-until=\"{u}\">{}</b></p>",
            hyrust_library::blocks::span_words(u.saturating_sub(hyrust_core::now_ms()))
        ),
        None => {
            "<p class=\"left\"><span>Time left</span><b>This does not run out.</b></p>".to_string()
        }
    };
    let html = BLOCKED
        .replace("{title}", title)
        .replace("{lead}", lead)
        .replace("{reason}", &reason)
        .replace("{left}", &left);
    let mut res = (axum::http::StatusCode::FORBIDDEN, Html(html)).into_response();
    res.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    res
}

const BLOCKED: &str = r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{title}</title>
<style>body{margin:0;min-height:100vh;display:grid;place-items:center;background:#0d1117;color:#e6edf3;font:16px/1.55 system-ui,"Segoe UI",sans-serif}
main{width:min(460px,calc(100vw - 40px));padding:30px 32px;border-radius:18px;background:#161b22;box-shadow:0 20px 60px rgba(0,0,0,.5)}
h1{margin:0 0 6px;font-size:26px}p{margin:10px 0}span{display:block;font-size:12px;letter-spacing:.08em;text-transform:uppercase;color:#8b949e}
.why,.left{margin-top:18px}b{font-size:18px}.why{white-space:pre-wrap;overflow-wrap:anywhere}</style></head>
<body><main><h1>{title}</h1><p>{lead}</p>{reason}{left}</main>
<script>(()=>{const e=document.getElementById("left");if(!e)return;const u=+e.dataset.until;const n=(k,w)=>k+" "+w+(k===1?"":"s");
const t=()=>{const ms=u-Date.now();if(ms<=0){location.reload();return}const s=Math.floor(ms/1000),d=Math.floor(s/86400),h=Math.floor(s%86400/3600),m=Math.floor(s%3600/60),c=s%60;
e.textContent=d?n(d,"day")+" "+n(h,"hour"):h?n(h,"hour")+" "+n(m,"minute"):m?n(m,"minute")+" "+n(c,"second"):n(c,"second")};t();setInterval(t,1000)})()</script></body></html>"#;

/// Paths anyone may open: the sign-in page and what it calls.
fn is_open(path: &str) -> bool {
    matches!(path, "/login" | "/logout" | "/health") || path.starts_with("/auth/") || path.starts_with("/vendor/")
}

/// Who is asking: a trusted proxy's person, a session, a key, or a guest
/// when guests may browse. Without any of those the page goes to the
/// sign-in page and the API answers 401.
async fn authenticate(State(state): State<SharedState>, mut req: Request, next: Next) -> Result<Response, ApiError> {
    let path = req.uri().path().to_string();
    let open = is_open(&path);
    let peer = req.extensions().get::<axum::extract::ConnectInfo<crate::tls::PeerAddr>>().map(|c| c.0.0);
    crate::auth::refuse_other_sites(&state, &req)?;
    let mut caller = if state.config.no_auth {
        if crate::auth::foreign_origin(req.headers(), &state.config.allowed_origins) {
            return Err(ApiError::forbidden(
                "this Hyrust takes no sign-in, so it only answers its own pages: a page from another site may not use it (hyrustd --allow-origin lets one in)",
            ));
        }
        Some(Caller::local())
    } else if let Some(u) = identity::proxy_user(&state, peer, req.headers()).await? {
        Some(Caller::from_session(u))
    } else if let Some(cred) = crate::auth::credential(&req) {
        let lib = Arc::clone(&state.library);
        let c = cred.clone();
        if cred.starts_with(hyrust_library::accounts::TOKEN_PREFIX) {
            crate::blocking(move || lib.session_user(&c)).await?.map(Caller::from_session)
        } else {
            crate::blocking(move || lib.key_holder(&c)).await?.map(|h| Caller::from_key(&cred, h))
        }
    } else {
        None
    };
    if caller.is_none() {
        let lib = Arc::clone(&state.library);
        if crate::blocking(move || lib.account_settings()).await?.guest_browse {
            caller = Some(Caller::guest());
        }
    }
    // Kicked or banned: the pages say so, everything else answers 403.
    if !state.config.no_auth && path != "/health" && !path.starts_with("/vendor/") {
        let who = caller.clone().unwrap_or_else(Caller::anonymous);
        if let Some(b) = crate::accounts::kept_out(&state, &who, peer, req.headers()).await {
            let page = path == "/" || path == "/login";
            return Ok(if page {
                blocked_page(&b)
            } else {
                crate::accounts::blocked_response(&b)
            });
        }
    }
    let caller = match caller {
        Some(c) => c,
        None if open => Caller::anonymous(),
        None if path == "/" => return Ok(Redirect::to("/login").into_response()),
        None => return Err(ApiError::new(StatusCode::UNAUTHORIZED, "sign in to browse")),
    };
    crate::access::gate(&state, &caller, &path).await?;
    crate::presence::seen(&state, &caller);
    req.extensions_mut().insert(caller);
    Ok(next.run(req).await)
}

/// Serve the booru on `addr` (HTTPS with the daemon's certificate when
/// given) until the daemon is asked to stop (`shutdown_signal`).
pub async fn serve(state: SharedState, addr: SocketAddr, dir: Option<PathBuf>, tls: Option<&crate::tls::Tls>) -> std::io::Result<()> {
    serve_until(state, addr, dir, tls, crate::shutdown_signal())
    .await
}

/// `serve`, stopping when `shutdown` completes.
pub async fn serve_until(
    state: SharedState,
    addr: SocketAddr,
    dir: Option<PathBuf>,
    tls: Option<&crate::tls::Tls>,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    crate::tls::serve_on(addr, router(state, dir), tls, "booru", shutdown).await
}
