//! Network settings: routes (which proxy requests leave through), the
//! FlareSolverr address, per-domain headers and per-domain cookies. They
//! live in the store as JSON documents so the interface and the companion
//! extension can manage them; the daemon re-applies them to its fetcher on
//! every change (see `Change::NetworkChanged`).

use hyrust_api_types::{Change, DomainCookie, NetworkSettings};
use hyrust_core::now_ms;

use crate::{Library, LibraryError, Result};

const SETTINGS_KEY: &str = "network";
const COOKIES_KEY: &str = "cookies";

/// Lower-case a domain and drop a leading dot; `.pixiv.net`, `Pixiv.net`
/// and `pixiv.net` are the same thing.
pub fn clean_domain(d: &str) -> String {
    d.trim().trim_start_matches('.').to_ascii_lowercase()
}

/// `host` is `domain` or a subdomain of it.
pub fn domain_matches(domain: &str, host: &str) -> bool {
    let d = clean_domain(domain);
    let h = host.to_ascii_lowercase();
    !d.is_empty() && (h == d || h.ends_with(&format!(".{d}")))
}

fn valid_proxy(p: &str) -> std::result::Result<(), String> {
    if p.is_empty() {
        return Ok(());
    }
    let url = url::Url::parse(p).map_err(|e| format!("{p:?}: {e}"))?;
    match url.scheme() {
        "http" | "https" | "socks5" | "socks5h" => {}
        other => {
            return Err(format!(
                "{p:?}: scheme {other:?} is not http, https, socks5 or socks5h"
            ));
        }
    }
    if url.host_str().is_none() {
        return Err(format!("{p:?}: no host"));
    }
    Ok(())
}

pub fn validate_settings(s: &NetworkSettings) -> Result<()> {
    let bad = |m: String| LibraryError::Invalid(m);
    let mut names = std::collections::HashSet::new();
    for r in &s.routes {
        let name = r.name.trim();
        if name.is_empty() || name.len() > 40 {
            return Err(bad("route names are 1-40 characters".into()));
        }
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(bad(format!("two routes are named {name:?}")));
        }
        valid_proxy(r.proxy.trim()).map_err(|e| bad(format!("route {name:?}: {e}")))?;
        valid_proxy(r.solver_proxy.trim())
            .map_err(|e| bad(format!("route {name:?} solver proxy: {e}")))?;
        for d in &r.domains {
            let d = clean_domain(d);
            if d.is_empty() || d.contains('/') || d.contains(' ') {
                return Err(bad(format!("route {name:?}: {d:?} is not a domain")));
            }
        }
    }
    if !s.default_route.trim().is_empty()
        && !names.contains(&s.default_route.trim().to_ascii_lowercase())
    {
        return Err(bad(format!(
            "default route {:?} does not exist",
            s.default_route
        )));
    }
    let f = s.flaresolverr_url.trim();
    if !f.is_empty() {
        let url = url::Url::parse(f).map_err(|e| bad(format!("flaresolverr url {f:?}: {e}")))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(bad("flaresolverr url must be http or https".into()));
        }
    }
    for l in &s.limits {
        if clean_domain(&l.domain).is_empty() {
            return Err(bad("rate limits need a domain".into()));
        }
        if l.concurrency == 0 || l.concurrency > 16 {
            return Err(bad(format!(
                "rate limit for {}: concurrency must be 1-16",
                l.domain
            )));
        }
        if l.min_delay_ms > 600_000 {
            return Err(bad(format!(
                "rate limit for {}: the gap is over ten minutes",
                l.domain
            )));
        }
    }
    for r in &s.routes {
        let c = r.expect_country.trim();
        if !c.is_empty() && !(c.len() == 2 && c.chars().all(|ch| ch.is_ascii_alphabetic())) {
            return Err(bad(format!(
                "route {:?}: expected country must be a two-letter code such as JP",
                r.name
            )));
        }
    }
    for p in &s.params {
        if clean_domain(&p.domain).is_empty() || p.name.trim().is_empty() {
            return Err(bad("query parameters need a domain and a name".into()));
        }
    }
    for h in &s.headers {
        if clean_domain(&h.domain).is_empty() || h.name.trim().is_empty() {
            return Err(bad("headers need a domain and a name".into()));
        }
        if h.name
            .trim()
            .contains(|c: char| c.is_whitespace() || c == ':')
        {
            return Err(bad(format!("{:?} is not a header name", h.name)));
        }
    }
    Ok(())
}

/// Tidy a settings document: trimmed, routes' domains cleaned, blanks out.
fn normalise(mut s: NetworkSettings) -> NetworkSettings {
    for r in &mut s.routes {
        r.name = r.name.trim().to_string();
        r.proxy = r.proxy.trim().to_string();
        r.solver_proxy = r.solver_proxy.trim().to_string();
        r.note = r.note.trim().to_string();
        r.expect_country = r.expect_country.trim().to_ascii_uppercase();
        r.domains = r
            .domains
            .iter()
            .map(|d| clean_domain(d))
            .filter(|d| !d.is_empty())
            .collect();
        r.domains.dedup();
    }
    s.default_route = s.default_route.trim().to_string();
    s.flaresolverr_url = s.flaresolverr_url.trim().trim_end_matches('/').to_string();
    for l in &mut s.limits {
        l.domain = clean_domain(&l.domain);
    }
    for p in &mut s.params {
        p.domain = clean_domain(&p.domain);
        p.name = p.name.trim().to_string();
        p.value = p.value.trim().to_string();
    }
    for h in &mut s.headers {
        h.domain = clean_domain(&h.domain);
        h.name = h.name.trim().to_string();
        h.value = h.value.trim().to_string();
    }
    s
}

impl Library {
    pub fn network_settings(&self) -> Result<NetworkSettings> {
        match self.store.read()?.setting(SETTINGS_KEY)? {
            Some(json) => serde_json::from_str(&json).map_err(|e| {
                LibraryError::Invalid(format!("network settings are unreadable: {e}"))
            }),
            None => Ok(NetworkSettings::default()),
        }
    }

    pub fn set_network_settings(&self, settings: NetworkSettings) -> Result<NetworkSettings> {
        let settings = normalise(settings);
        validate_settings(&settings)?;
        let json =
            serde_json::to_string(&settings).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(SETTINGS_KEY, &json)?;
        w.commit()?;
        self.emit(Change::NetworkChanged);
        Ok(settings)
    }

    /// Every stored cookie, values included. Callers that show them mask
    /// the values.
    pub fn cookies(&self) -> Result<Vec<DomainCookie>> {
        match self.store.read()?.setting(COOKIES_KEY)? {
            Some(json) => serde_json::from_str(&json)
                .map_err(|e| LibraryError::Invalid(format!("stored cookies are unreadable: {e}"))),
            None => Ok(Vec::new()),
        }
    }

    /// Add or replace cookies (same domain, path and name replace). With
    /// `replace_domains`, every cookie on a mentioned domain goes first.
    /// Expired cookies are dropped on the way. Returns the stored set.
    pub fn put_cookies(
        &self,
        cookies: &[DomainCookie],
        replace_domains: bool,
    ) -> Result<Vec<DomainCookie>> {
        let now = now_ms();
        let mut incoming: Vec<DomainCookie> = Vec::new();
        for c in cookies {
            let domain = clean_domain(&c.domain);
            let name = c.name.trim().to_string();
            if domain.is_empty() || name.is_empty() {
                return Err(LibraryError::Invalid(
                    "cookies need a domain and a name".into(),
                ));
            }
            if name.contains(|ch: char| ch.is_whitespace() || ch == ';' || ch == '=') {
                return Err(LibraryError::Invalid(format!(
                    "{name:?} is not a cookie name"
                )));
            }
            if c.value.contains([';', '\n', '\r']) {
                return Err(LibraryError::Invalid(format!(
                    "cookie {name} has an invalid value"
                )));
            }
            if c.expires_ms.is_some_and(|t| t <= now) {
                continue;
            }
            incoming.push(DomainCookie {
                domain,
                name,
                value: c.value.clone(),
                path: if c.path.trim().is_empty() {
                    "/".into()
                } else {
                    c.path.trim().to_string()
                },
                expires_ms: c.expires_ms,
                secure: c.secure,
                http_only: c.http_only,
                updated_ms: now,
            });
        }
        let mut all = self.cookies()?;
        all.retain(|c| !c.expires_ms.is_some_and(|t| t <= now));
        if replace_domains {
            let domains: std::collections::HashSet<&str> =
                cookies.iter().map(|c| c.domain.as_str()).collect();
            let cleaned: Vec<String> = domains.iter().map(|d| clean_domain(d)).collect();
            all.retain(|c| !cleaned.contains(&c.domain));
        }
        for c in incoming {
            all.retain(|e| !(e.domain == c.domain && e.path == c.path && e.name == c.name));
            all.push(c);
        }
        all.sort_by(|a, b| (&a.domain, &a.path, &a.name).cmp(&(&b.domain, &b.path, &b.name)));
        self.store_cookies(&all)?;
        Ok(all)
    }

    /// Remove every cookie on a domain, or one by name. Returns how many went.
    pub fn delete_cookies(&self, domain: &str, name: Option<&str>) -> Result<usize> {
        let domain = clean_domain(domain);
        let mut all = self.cookies()?;
        let before = all.len();
        all.retain(|c| !(c.domain == domain && name.is_none_or(|n| n == c.name)));
        let removed = before - all.len();
        if removed > 0 {
            self.store_cookies(&all)?;
        }
        Ok(removed)
    }

    fn store_cookies(&self, all: &[DomainCookie]) -> Result<()> {
        let json = serde_json::to_string(all).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(COOKIES_KEY, &json)?;
        w.commit()?;
        self.emit(Change::NetworkChanged);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains_match_themselves_and_subdomains() {
        assert!(domain_matches(".pixiv.net", "www.pixiv.net"));
        assert!(domain_matches("pixiv.net", "pixiv.net"));
        assert!(!domain_matches("pixiv.net", "notpixiv.net"));
        assert!(!domain_matches("", "pixiv.net"));
    }

    #[test]
    fn settings_are_validated() {
        let mut s = NetworkSettings::default();
        s.routes.push(hyrust_api_types::NetworkRoute {
            name: "jp".into(),
            proxy: "http://127.0.0.1:8889".into(),
            domains: vec![".Pixiv.net".into()],
            ..Default::default()
        });
        validate_settings(&s).unwrap();
        s.default_route = "us".into();
        assert!(validate_settings(&s).is_err());
        s.default_route.clear();
        s.routes.push(hyrust_api_types::NetworkRoute {
            name: "JP".into(),
            proxy: "ftp://x".into(),
            ..Default::default()
        });
        assert!(validate_settings(&s).is_err());
    }
}
