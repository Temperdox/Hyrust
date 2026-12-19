//! What every answer tells the browser, and which pages may change things.
//!
//! The pages run scripts written into them, so the policy allows those; it
//! keeps a page to its own server (nothing loaded from or sent to another
//! site) and out of other sites' frames, where a click could be borrowed.

use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::Response;

const POLICY: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; \
img-src 'self' data: blob:; media-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; \
object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'self'";

/// A header an answer has already (a file's own, stricter policy) stays.
pub(crate) async fn add(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let page = res.headers().get(header::CONTENT_TYPE).is_some_and(|v| v.as_bytes().starts_with(b"text/html"));
    let h = res.headers_mut();
    h.entry(header::X_CONTENT_TYPE_OPTIONS).or_insert(HeaderValue::from_static("nosniff"));
    if page {
        h.entry(header::CONTENT_SECURITY_POLICY).or_insert(HeaderValue::from_static(POLICY));
        h.entry(header::X_FRAME_OPTIONS).or_insert(HeaderValue::from_static("SAMEORIGIN"));
        // asked for anew each visit, so an updated page is the one seen
        h.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-cache"));
    }
    res
}

/// Whether a request that changes something comes from a page of another
/// site, another port of this machine included (cookies are shared between
/// ports). Asked only of requests a browser signs in by itself, with its
/// cookie or a proxy in front; one with a key or token was made by someone
/// who has it.
///
/// The browser's own word (`Sec-Fetch-Site`) is taken where it gives it,
/// over HTTPS and on localhost: it is right whatever name a proxy passes
/// on. Elsewhere `Origin` must be the host asked. No `Origin`: not a page.
pub(crate) fn from_another_site(method: &Method, headers: &HeaderMap, allowed: &[String]) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return false;
    }
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim);
    let Some(origin) = text("origin").map(|o| o.trim_end_matches('/')) else {
        return matches!(text("sec-fetch-site"), Some("cross-site" | "same-site"));
    };
    if allowed.iter().any(|a| a.trim().trim_end_matches('/').eq_ignore_ascii_case(origin)) {
        return false;
    }
    let (scheme, authority) = origin.split_once("://").unwrap_or(("", ""));
    if scheme.ends_with("-extension") {
        return false;
    }
    match text("sec-fetch-site") {
        Some("same-origin" | "none") => return false,
        Some(_) => return true,
        None => {}
    }
    let bare = |a: &str| {
        let a = a.trim().to_ascii_lowercase();
        let port = if scheme == "https" { ":443" } else { ":80" };
        a.strip_suffix(port).map(str::to_string).unwrap_or(a)
    };
    // a page cannot set either of these on a request that carries a cookie
    let asked = [text("host"), text("x-forwarded-host").and_then(|h| h.split(',').next())];
    authority.is_empty() || !asked.into_iter().flatten().any(|h| bare(h) == bare(authority))
}

pub(crate) const ANOTHER_SITE: &str = "this came from a page of another site, which may not change anything here (hyrustd --allow-origin lets one in)";

#[cfg(test)]
mod tests {
    use super::*;

    fn other(method: Method, pairs: &[(&'static str, &str)]) -> bool {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, v.parse().unwrap());
        }
        from_another_site(&method, &h, &["https://friend.example/".to_string()])
    }

    #[test]
    fn only_its_own_pages_change_things() {
        let nas = ("host", "nas.lan:8872");
        for ok in [
            &[nas][..],
            &[nas, ("origin", "http://nas.lan:8872")],
            &[("host", "booru.example"), ("origin", "https://booru.example:443")],
            // a proxy that passes another name on
            &[("host", "10.0.0.2:8872"), ("origin", "https://booru.example"), ("sec-fetch-site", "same-origin")],
            &[("host", "10.0.0.2:8872"), ("origin", "http://booru.lan"), ("x-forwarded-host", "booru.lan")],
            &[nas, ("origin", "https://friend.example"), ("sec-fetch-site", "cross-site")],
            &[nas, ("origin", "chrome-extension://abc"), ("sec-fetch-site", "cross-site")],
        ] {
            assert!(!other(Method::POST, ok), "{ok:?}");
        }
        for bad in [
            &[nas, ("origin", "http://evil.example")][..],
            &[nas, ("origin", "http://nas.lan:9000")],
            &[nas, ("origin", "null")],
            &[nas, ("origin", "http://nas.lan:8872"), ("sec-fetch-site", "same-site")],
            &[nas, ("sec-fetch-site", "cross-site")],
        ] {
            assert!(other(Method::POST, bad), "{bad:?}");
            assert!(!other(Method::GET, bad), "reading is not refused: {bad:?}");
        }
    }
}
