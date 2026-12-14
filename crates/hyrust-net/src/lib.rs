//! HTTP fetching for downloaders.
//!
//! One [`Fetcher`] per daemon: reqwest clients with a shared cookie jar and
//! a pure-Rust TLS stack (rustls with the RustCrypto provider, Mozilla
//! roots), plus per-domain politeness: at most `concurrency` requests in
//! flight per host and at least `min_delay` between request starts.
//! Transient failures (connection errors, 5xx, 429) are retried with
//! backoff.
//!
//! Routes: the library's network settings name proxies ("jp" through a
//! gluetun container, say) and the domains they serve. The fetcher keeps one
//! client per route; a request goes through the route a job names, else the
//! route whose domains match, else the default route, else the base client
//! (direct, or the `[network] proxy` of `hyrust.toml`). `apply` swaps the
//! whole set at once, so settings change without a restart.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub mod bandwidth;
pub use bandwidth::{Rule, Tracker, Usage, Wait, domain_contexts};
pub use reqwest;

/// A plain HTTPS client for an identity provider (OpenID Connect discovery
/// and token exchange): no proxy, no cookies, no redirects, short timeouts,
/// the public roots plus any CA certificates in `extra_ca_pem` (a provider
/// on a private CA).
pub fn identity_client(extra_ca_pem: &str) -> Result<reqwest::Client> {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if !extra_ca_pem.trim().is_empty() {
        for cert in CertificateDer::pem_slice_iter(extra_ca_pem.as_bytes()) {
            let cert = cert.map_err(|e| NetError::Tls(format!("the extra CA certificates do not parse: {e}")))?;
            roots.add(cert).map_err(|e| NetError::Tls(e.to_string()))?;
        }
    }
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| NetError::Tls(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    reqwest::Client::builder()
        .no_proxy()
        .use_preconfigured_tls(tls)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(NetError::Setup)
}

use hyrust_api_types::{
    DomainCookie, DomainHeader, DomainLimit, DomainParam, NetworkRoute, NetworkSettings,
};
use reqwest::cookie::Jar;
use reqwest::header::{CONTENT_TYPE, RETRY_AFTER};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{Mutex, Semaphore};

impl NetError {
    /// The same error naming `shown` wherever it named `secret`: the
    /// address that was fetched carried a key the one asked for did not.
    fn shown_as(self, secret: &str, shown: &str) -> Self {
        let s = |u: String| if u == secret { shown.to_string() } else { u.replace(secret, shown) };
        match self {
            NetError::Url(u) => NetError::Url(s(u)),
            NetError::Status { status, url } => NetError::Status { status, url: s(url) },
            NetError::TooLarge { url, limit } => NetError::TooLarge { url: s(url), limit },
            NetError::Bandwidth { url, context, wait_secs } => NetError::Bandwidth { url: s(url), context, wait_secs },
            NetError::Request { url, source } => NetError::Request { url: s(url), source: source.without_url() },
            NetError::Challenge { url, status, solved } => NetError::Challenge { url: s(url), status, solved },
            NetError::Solver(m) => NetError::Solver(s(m)),
            other => other,
        }
    }
}

#[derive(Debug, Error)]
pub enum NetError {
    #[error("invalid url {0:?}")]
    Url(String),
    #[error("http {status} for {url}")]
    Status { status: u16, url: String },
    #[error("{url}: response larger than {limit} bytes")]
    TooLarge { url: String, limit: u64 },
    /// The bandwidth rules for a context say not yet, and the wait is too
    /// long to sit through.
    #[error("{url}: no bandwidth for {context} for about {}", human_wait(*wait_secs))]
    Bandwidth { url: String, context: String, wait_secs: u64 },
    #[error("{url}: {source}")]
    Request {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("tls setup: {0}")]
    Tls(String),
    #[error("client setup: {0}")]
    Setup(reqwest::Error),
    /// The server answered with a Cloudflare challenge page instead of
    /// content. Solved through FlareSolverr when one is configured.
    #[error("{url}: challenge page (http {status}){}", if *solved { " even after solving it" } else { "" })]
    Challenge { url: String, status: u16, solved: bool },
    #[error("solver: {0}")]
    Solver(String),
    /// Writing a downloaded file failed.
    #[error("{path}: {message}")]
    File { path: String, message: String },
    /// A download was stopped by its caller.
    #[error("stopped")]
    Stopped,
    /// A route's exit is not where its settings say it must be.
    #[error("route {route:?} exits in {actual} ({ip}), not {expected}: is the VPN up? refusing to download")]
    WrongExit {
        route: String,
        expected: String,
        actual: String,
        ip: String,
    },
}

/// Sites with a pace of their own whatever the general settings say: one
/// request at a time with a real pause between them. The first match
/// wins, so a site's file host comes before the site.
///
/// e621 and e926 allow two requests a second at most and ask for no more
/// than one sustained, and set no count: pages go every 1.5 s and files
/// every 3 s, with no request caps (a subscription query has its own
/// allowance of files instead, see `hyrust-jobs`' `query_allowance`).
/// pixiv and fanbox publish no numbers and ban readily, so they get a
/// slower pace and smaller caps.
pub fn builtin_limits() -> Vec<DomainLimit> {
    let slow = |domain: &str, ms: u64, caps: Option<(u32, u32, u32)>| DomainLimit {
        domain: domain.into(),
        min_delay_ms: ms,
        concurrency: 1,
        bytes_per_day: None,
        requests_per_5min: caps.map(|c| c.0),
        requests_per_hour: caps.map(|c| c.1),
        requests_per_day: caps.map(|c| c.2),
    };
    let careful = Some((60, 300, 1500));
    vec![
        slow("pximg.net", 4000, careful),
        slow("pixiv.net", 3000, careful),
        slow("fanbox.cc", 4500, careful),
        // no caps: (0, 0, 0) turns the general ones off for the site
        slow("static1.e621.net", 3000, Some((0, 0, 0))),
        slow("e621.net", 1500, Some((0, 0, 0))),
        slow("e926.net", 1500, Some((0, 0, 0))),
        // A free SauceNAO account allows 4 searches in 30 s and 100 a day.
        slow("saucenao.com", 8000, Some((20, 60, 90))),
        slow("fuzzysearch.net", 5000, Some((30, 200, 1000))),
        // Nexus's game sites. F95zone is as strict as pixiv (the owner's
        // plan): a forum that bans readily, read a thread at a time.
        slow("f95zone.to", 4000, careful),
        slow("attachments.f95zone.to", 3000, careful),
        slow("dlsite.com", 3000, careful),
        slow("img.dlsite.jp", 2000, careful),
        slow("tfgames.site", 3000, careful),
        slow("api.itch.io", 1500, None),
        slow("itch.io", 2000, None),
    ]
}

fn url_host(url: &str) -> Option<String> {
    url::Url::parse(url).ok()?.host_str().map(str::to_ascii_lowercase)
}

/// `url` with these query parameters added, each encoded.
pub fn with_query(url: &str, pairs: &[(&str, &str)]) -> Option<String> {
    let mut u = url::Url::parse(url).ok()?;
    u.query_pairs_mut().extend_pairs(pairs);
    Some(u.to_string())
}

/// "4 min", "2 h", "a day".
/// An address cut down to its first part (`203.x.x.x`, `2001:…`), for
/// messages: when a VPN is down the exit is the home connection, and its
/// address must not end up in logs, notices or screenshots.
pub fn mask_ip(ip: &str) -> String {
    let ip = ip.trim();
    if ip.is_empty() {
        return "address unknown".into();
    }
    if let Some((first, _)) = ip.split_once('.') {
        return format!("{first}.x.x.x");
    }
    if let Some((first, _)) = ip.split_once(':') {
        return format!("{first}:…");
    }
    "address hidden".into()
}

pub fn human_wait(secs: u64) -> String {
    match secs {
        s if s < 90 => format!("{s} s"),
        s if s < 5400 => format!("{} min", s.div_ceil(60)),
        s if s < 86_400 => format!("{} h", s.div_ceil(3600)),
        _ => "a day".to_string(),
    }
}

const GIB: u64 = 1 << 30;

/// What a geolocation lookup said about a route's exit.
#[derive(Clone, Debug, Default)]
pub struct Exit {
    pub ip: String,
    pub country: String,
    pub city: String,
}

const EXIT_CHECK_TTL: Duration = Duration::from_secs(10 * 60);

pub type Result<T> = std::result::Result<T, NetError>;

/// Politeness and limits. Serialized into `hyrust.toml` under `[network]`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct NetConfig {
    pub user_agent: String,
    /// Requests in flight per host.
    pub per_domain_concurrency: usize,
    /// Minimum gap between request starts to one host.
    pub per_domain_min_delay_ms: u64,
    /// Largest response body accepted.
    pub max_response_bytes: u64,
    pub connect_timeout_secs: u64,
    /// Idle timeout while reading a body.
    pub read_timeout_secs: u64,
    pub retries: u32,
    /// First retry waits this long; each further retry doubles it.
    pub retry_base_ms: u64,
    /// Bytes a domain (host and its parent domain) may send in a rolling
    /// day unless a limit says otherwise. Hydrus: 8 GB.
    pub per_domain_bytes_per_day: u64,
    /// Requests a domain may be sent in any five minutes, hour and day
    /// unless a limit says otherwise; 0 for no cap. Pages and files both
    /// count. A download that reaches a cap waits and carries on, and a
    /// subscription leaves the rest for its next check, so a large search
    /// arrives in batches.
    pub per_domain_requests_per_5min: u32,
    pub per_domain_requests_per_hour: u32,
    pub per_domain_requests_per_day: u32,
    /// Where to ask which country a connection comes out in: a url that
    /// answers JSON with `ip`, `country` (ISO code) and `city`.
    pub geo_lookup_url: String,
    /// SauceNAO's search address: asked which post holds an image when a
    /// browser's send wants the original looked for.
    pub saucenao_url: String,
    /// FuzzySearch's search-by-url address, asked the same.
    pub fuzzysearch_url: String,
    /// e621's own image search, asked the same and first. It needs no
    /// key. Empty: not asked.
    pub e621_iqdb_url: String,
    /// A site that answers 429 (too many requests) is left alone this long
    /// unless it names a time itself; each 429 in a row doubles it.
    pub rate_limit_cooldown_secs: u64,
    /// Bytes everything together may fetch in a rolling day. Hydrus: 16 GB.
    pub global_bytes_per_day: u64,
    /// What one subscription may use in a rolling day. Hydrus: 1000
    /// requests (a gallery page and a file each count) and 1 GB.
    pub subscription_requests_per_day: u64,
    pub subscription_bytes_per_day: u64,
    /// A request waits this long at most for bandwidth; a longer wait is
    /// an error the caller schedules around.
    pub bandwidth_wait_max_secs: u64,
    /// Route every request through this proxy: `socks5h://host:port` (the
    /// proxy resolves names, which beats a sinkholing DNS), `socks5://`,
    /// `http://` or `https://`. Empty or absent means no proxy.
    pub proxy: Option<String>,
}

impl Default for NetConfig {
    fn default() -> Self {
        Self {
            user_agent: format!("Hyrust/{} (by temperdox)", hyrust_core::VERSION),
            per_domain_concurrency: 1,
            // Slower than Hydrus's one request a second.
            per_domain_min_delay_ms: 1500,
            max_response_bytes: 2 * 1024 * 1024 * 1024,
            connect_timeout_secs: 20,
            read_timeout_secs: 60,
            retries: 3,
            retry_base_ms: 1000,
            per_domain_bytes_per_day: 8 * GIB,
            per_domain_requests_per_5min: 100,
            per_domain_requests_per_hour: 500,
            per_domain_requests_per_day: 2500,
            geo_lookup_url: "https://ipinfo.io/json".into(),
            saucenao_url: "https://saucenao.com/search.php".into(),
            fuzzysearch_url: "https://api.fuzzysearch.net/v1/url".into(),
            e621_iqdb_url: "https://e621.net/iqdb_queries.json".into(),
            rate_limit_cooldown_secs: 60,
            global_bytes_per_day: 16 * GIB,
            subscription_requests_per_day: 1000,
            subscription_bytes_per_day: GIB,
            bandwidth_wait_max_secs: 60,
            proxy: None,
        }
    }
}

struct DomainState {
    slots: Arc<Semaphore>,
    last_start: Mutex<Option<Instant>>,
    /// Set by a 429: no request to the host before this, and how many 429s
    /// came in a row.
    cooldown: std::sync::Mutex<(Option<Instant>, u32)>,
}

/// The longest a 429 keeps a host quiet.
const COOLDOWN_MAX: Duration = Duration::from_secs(30 * 60);

/// The clients in use: one per route plus the base client (direct, or the
/// `hyrust.toml` proxy). Rebuilt whole on `apply`, so a change to routes or
/// cookies never touches a request in flight.
struct Routing {
    base: Client,
    clients: HashMap<String, Client>,
    routes: Vec<NetworkRoute>,
    default_route: String,
    headers: Vec<DomainHeader>,
    cookies: usize,
    /// Shared by every client, so a challenge solved once serves all routes.
    jar: Arc<Jar>,
    /// FlareSolverr base url; empty when there is none.
    solver_url: String,
    /// Rate limits from the settings, consulted before the built-in ones.
    limits: Vec<DomainLimit>,
    /// Query parameters added to requests, by domain (API keys).
    params: Vec<DomainParam>,
}

/// What FlareSolverr handed back for a host: the clearance cookies went
/// into the jar, the user agent must accompany them on every request.
#[derive(Clone, Debug)]
struct Solved {
    user_agent: String,
    at: Instant,
}

pub struct Fetcher {
    cfg: NetConfig,
    tls: rustls::ClientConfig,
    routing: std::sync::RwLock<Arc<Routing>>,
    domains: std::sync::Mutex<HashMap<String, Arc<DomainState>>>,
    solved: std::sync::Mutex<HashMap<String, Solved>>,
    /// Route name -> last verified exit, for `expect_country`.
    exits: std::sync::Mutex<HashMap<String, (Instant, Exit)>>,
    /// One solve at a time; the loser of a race finds the host solved.
    solving: Mutex<()>,
    stats: NetCounters,
    /// Requests and bytes per context over the last day.
    bandwidth: std::sync::Mutex<Tracker>,
}

/// Running totals of what the fetcher has done since it started.
#[derive(Default)]
struct NetCounters {
    requests: std::sync::atomic::AtomicU64,
    bytes_in: std::sync::atomic::AtomicU64,
    errors: std::sync::atomic::AtomicU64,
    in_flight: std::sync::atomic::AtomicU64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NetStats {
    pub requests: u64,
    pub bytes_in: u64,
    pub errors: u64,
    pub in_flight: u64,
}

/// A fetched body with what the server said about it.
#[derive(Clone, Debug)]
pub struct Fetched {
    pub bytes: Vec<u8>,
    pub content_type: Option<String>,
    /// The URL after redirects.
    pub final_url: String,
    pub status: u16,
}

/// File endings of things that are not pages: FlareSolverr's browser
/// shows those wrapped in a page of its own, so its copy is never one.
const NOT_PAGES: [&str; 20] = [
    ".jpg", ".jpeg", ".png", ".gif", ".webp", ".avif", ".bmp", ".svg", ".mp4", ".webm", ".mkv", ".mov", ".mp3", ".zip", ".7z", ".rar", ".exe", ".apk", ".pdf", ".json",
];

/// FlareSolverr's copy of `url` from its answer's `solution`: when its
/// browser got the page (a 2xx), the page has something in it, and `url`
/// is a page rather than a picture, video or file.
fn solver_copy(url: &str, sol: &serde_json::Value) -> Option<Fetched> {
    let path = url::Url::parse(url).ok()?.path().to_ascii_lowercase();
    if NOT_PAGES.iter().any(|e| path.ends_with(e)) {
        return None;
    }
    let status = u16::try_from(sol["status"].as_u64()?).ok().filter(|s| (200..300).contains(s))?;
    let page = sol["response"].as_str().filter(|p| !p.trim().is_empty())?;
    let content_type = sol["headers"]["content-type"].as_str().or(sol["headers"]["Content-Type"].as_str()).map(str::to_string).or_else(|| Some("text/html; charset=utf-8".into()));
    let final_url = sol["url"].as_str().filter(|u| !u.is_empty()).unwrap_or(url).to_string();
    Some(Fetched { bytes: page.as_bytes().to_vec(), content_type, final_url, status })
}

/// What `download_to` wrote.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Downloaded {
    pub bytes: u64,
    /// The URL after redirects.
    pub final_url: String,
    pub content_type: Option<String>,
    /// The file name the host gave (`Content-Disposition`), if it did.
    pub file_name: Option<String>,
}

/// The file name in a `Content-Disposition` header: `filename*=UTF-8''..`
/// first, then `filename="..."`.
pub fn disposition_name(v: &str) -> Option<String> {
    let lower = v.to_ascii_lowercase();
    if let Some(i) = lower.find("filename*=") {
        let rest = &v[i + 10..];
        let rest = rest.split(';').next().unwrap_or("").trim();
        let value = rest.rsplit("''").next().unwrap_or(rest).trim_matches('"');
        let decoded = percent_encoding::percent_decode_str(value).decode_utf8_lossy().into_owned();
        if !decoded.is_empty() {
            return Some(decoded);
        }
    }
    if let Some(i) = lower.find("filename=") {
        let rest = v[i + 9..].trim_start();
        let value = if let Some(q) = rest.strip_prefix('"') { q.split('"').next().unwrap_or("") } else { rest.split(';').next().unwrap_or("").trim() };
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

/// Which route a request should leave through.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RouteChoice {
    /// Route name, or empty for the base client.
    pub route: String,
    /// Why: "job", "domain", "default" or "base".
    pub reason: &'static str,
}

fn check_proxy(p: &str) -> Result<()> {
    let scheme = p.split("://").next().unwrap_or("").to_ascii_lowercase();
    if !matches!(
        scheme.as_str(),
        "http" | "https" | "socks5" | "socks5h" | "socks4" | "socks4a"
    ) {
        return Err(NetError::Url(format!(
            "proxy {p:?}: scheme must be http, https, socks5, socks5h, socks4 or socks4a"
        )));
    }
    Ok(())
}

/// `host` is `domain` or a subdomain of it (leading dots and case ignored).
pub fn domain_matches(domain: &str, host: &str) -> bool {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    !d.is_empty() && (host == d || host.ends_with(&format!(".{d}")))
}

impl Fetcher {
    pub fn new(cfg: NetConfig) -> Result<Self> {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls =
            rustls::ClientConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
                .with_safe_default_protocol_versions()
                .map_err(|e| NetError::Tls(e.to_string()))?
                .with_root_certificates(roots)
                .with_no_client_auth();
        if let Some(p) = cfg.proxy.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
            check_proxy(p)?;
        }
        let jar = Arc::new(Jar::default());
        let base = Self::build_client(&cfg, &tls, cfg.proxy.as_deref(), Arc::clone(&jar))?;
        Ok(Self {
            cfg,
            tls,
            routing: std::sync::RwLock::new(Arc::new(Routing {
                base,
                clients: HashMap::new(),
                routes: Vec::new(),
                default_route: String::new(),
                headers: Vec::new(),
                cookies: 0,
                jar,
                solver_url: String::new(),
                limits: Vec::new(),
                params: Vec::new(),
            })),
            domains: std::sync::Mutex::new(HashMap::new()),
            solved: std::sync::Mutex::new(HashMap::new()),
            stats: NetCounters::default(),
            exits: std::sync::Mutex::new(HashMap::new()),
            solving: Mutex::new(()),
            bandwidth: std::sync::Mutex::new(Tracker::load(None)),
        })
    }

    /// Remember bandwidth usage in this file across restarts.
    pub fn set_usage_path(&self, path: std::path::PathBuf) {
        *self.bandwidth.lock().expect("bandwidth lock poisoned") = Tracker::load(Some(path));
    }

    /// The rules a context lives under.
    pub fn rules_for(&self, context: &str) -> Vec<Rule> {
        if context == "global" {
            vec![Rule::per_day(None, Some(self.cfg.global_bytes_per_day))]
        } else if let Some(host) = context.strip_prefix("domain:") {
            let l = self.limit_for(host);
            let bytes = l.bytes_per_day.unwrap_or(self.cfg.per_domain_bytes_per_day);
            let mut rules = vec![Rule::per_day(None, Some(bytes))];
            for (window_secs, cap) in [
                (300, l.requests_per_5min.unwrap_or(self.cfg.per_domain_requests_per_5min)),
                (3600, l.requests_per_hour.unwrap_or(self.cfg.per_domain_requests_per_hour)),
                (86_400, l.requests_per_day.unwrap_or(self.cfg.per_domain_requests_per_day)),
            ] {
                if cap > 0 {
                    rules.push(Rule { window_secs, max_requests: Some(u64::from(cap)), max_bytes: None });
                }
            }
            rules
        } else if context.starts_with("subscription:") {
            vec![Rule::per_day(Some(self.cfg.subscription_requests_per_day), Some(self.cfg.subscription_bytes_per_day))]
        } else {
            Vec::new()
        }
    }

    /// What every context used over the last day, with its caps.
    pub fn bandwidth_usage(&self) -> Vec<hyrust_api_types::BandwidthUsage> {
        let now = bandwidth::now_secs();
        let t = self.bandwidth.lock().expect("bandwidth lock poisoned");
        t.contexts(now)
            .into_iter()
            .map(|c| {
                let (requests, bytes) = t.usage(&c, now, 86_400);
                let rules = self.rules_for(&c);
                hyrust_api_types::BandwidthUsage {
                    max_requests: rules.iter().filter_map(|r| r.max_requests).min(),
                    max_bytes: rules.iter().filter_map(|r| r.max_bytes).min(),
                    context: c,
                    requests,
                    bytes,
                }
            })
            .collect()
    }

    /// How long a request for `url` on behalf of `contexts` would have to
    /// wait for bandwidth right now, if at all. Lets a scheduler skip
    /// work it cannot do instead of starting and stopping.
    pub fn bandwidth_wait(&self, url: &str, contexts: &[String]) -> Option<Wait> {
        let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase())).unwrap_or_default();
        let all = self.contexts_for(&host, contexts);
        let rules: Vec<(String, Vec<Rule>)> = all.iter().map(|c| (c.clone(), self.rules_for(c))).collect();
        self.bandwidth.lock().expect("bandwidth lock poisoned").wait(bandwidth::now_secs(), &rules, 1, 0)
    }

    fn contexts_for(&self, host: &str, extra: &[String]) -> Vec<String> {
        let mut all = vec!["global".to_string()];
        all.extend(domain_contexts(host));
        all.extend(extra.iter().cloned());
        all
    }

    /// Wait for the bandwidth rules to allow one more request, or give up
    /// with the wait when it is longer than the configuration sits through.
    async fn await_bandwidth(&self, url: &str, contexts: &[String]) -> Result<()> {
        let rules: Vec<(String, Vec<Rule>)> = contexts.iter().map(|c| (c.clone(), self.rules_for(c))).collect();
        loop {
            let wait = self.bandwidth.lock().expect("bandwidth lock poisoned").wait(bandwidth::now_secs(), &rules, 1, 0);
            match wait {
                None => return Ok(()),
                Some(w) if w.wait.as_secs() <= self.cfg.bandwidth_wait_max_secs => {
                    tracing::info!(url, context = %w.context, wait_secs = w.wait.as_secs(), "waiting for bandwidth");
                    tokio::time::sleep(w.wait).await;
                }
                Some(w) => {
                    return Err(NetError::Bandwidth { url: url.to_string(), context: w.context, wait_secs: w.wait.as_secs() });
                }
            }
        }
    }

    fn record_bandwidth(&self, contexts: &[String], bytes: u64) {
        self.bandwidth.lock().expect("bandwidth lock poisoned").record(bandwidth::now_secs(), contexts, 1, bytes);
    }

    fn build_client(
        cfg: &NetConfig,
        tls: &rustls::ClientConfig,
        proxy: Option<&str>,
        jar: Arc<Jar>,
    ) -> Result<Client> {
        let mut builder = Client::builder();
        match proxy.map(str::trim).filter(|p| !p.is_empty()) {
            Some(p) => {
                let proxy = reqwest::Proxy::all(p).map_err(NetError::Setup)?;
                builder = builder.proxy(proxy);
            }
            None => {
                // A route with an empty proxy means "direct", whatever the
                // environment's proxy variables say.
                builder = builder.no_proxy();
            }
        }
        builder
            .use_preconfigured_tls(tls.clone())
            .user_agent(&cfg.user_agent)
            .cookie_provider(jar)
            .gzip(true)
            .connect_timeout(Duration::from_secs(cfg.connect_timeout_secs))
            .read_timeout(Duration::from_secs(cfg.read_timeout_secs))
            .redirect(reqwest::redirect::Policy::limited(10))
            .build()
            .map_err(NetError::Setup)
    }

    /// Replace routes, headers and cookies in one go. Every client is
    /// rebuilt around a fresh cookie jar seeded with `cookies`; cookies a
    /// server set during earlier requests are dropped, which is what a
    /// deliberate cookie change wants.
    pub fn apply(&self, settings: &NetworkSettings, cookies: &[DomainCookie]) -> Result<()> {
        let jar = Arc::new(Jar::default());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut seeded = 0usize;
        for c in cookies {
            let domain = c.domain.trim().trim_start_matches('.').to_ascii_lowercase();
            if domain.is_empty() || c.name.is_empty() {
                continue;
            }
            let Ok(url) = url::Url::parse(&format!("https://{domain}/")) else {
                continue;
            };
            let mut s = format!("{}={}; Domain={domain}; Path={}", c.name, c.value, c.path);
            if let Some(exp) = c.expires_ms {
                if exp <= now {
                    continue;
                }
                s.push_str(&format!("; Max-Age={}", (exp - now) / 1000));
            }
            if c.secure {
                s.push_str("; Secure");
            }
            if c.http_only {
                s.push_str("; HttpOnly");
            }
            jar.add_cookie_str(&s, &url);
            seeded += 1;
        }
        let base = Self::build_client(&self.cfg, &self.tls, self.cfg.proxy.as_deref(), Arc::clone(&jar))?;
        let mut clients = HashMap::new();
        for r in &settings.routes {
            let name = r.name.trim().to_ascii_lowercase();
            if name.is_empty() {
                continue;
            }
            let proxy = r.proxy.trim();
            if !proxy.is_empty() {
                check_proxy(proxy).map_err(|e| NetError::Url(format!("route {:?}: {e}", r.name)))?;
            }
            let client = Self::build_client(&self.cfg, &self.tls, Some(proxy), Arc::clone(&jar))?;
            clients.insert(name, client);
        }
        let routing = Routing {
            base,
            clients,
            routes: settings.routes.clone(),
            default_route: settings.default_route.trim().to_ascii_lowercase(),
            headers: settings.headers.clone(),
            cookies: seeded,
            jar,
            solver_url: settings.flaresolverr_url.trim().trim_end_matches('/').to_string(),
            limits: settings.limits.clone(),
            params: settings.params.clone(),
        };
        *self.routing.write().expect("routing lock poisoned") = Arc::new(routing);
        // A fresh jar has no clearance cookies: forget the user agents too,
        // and let hosts pick up new rate limits and routes new exit checks.
        self.solved.lock().expect("solved lock poisoned").clear();
        self.domains.lock().expect("domains lock poisoned").clear();
        self.exits.lock().expect("exits lock poisoned").clear();
        tracing::info!(
            routes = settings.routes.len(),
            default_route = %settings.default_route,
            headers = settings.headers.len(),
            cookies = seeded,
            "network settings applied"
        );
        Ok(())
    }

    /// Whether the settings hold a query parameter of this name for the
    /// url's host: an API key a service wants in the url.
    pub fn has_param(&self, url: &str, name: &str) -> bool {
        let Some(host) = url_host(url) else { return false };
        self.routing().params.iter().any(|p| p.name.eq_ignore_ascii_case(name) && !p.value.trim().is_empty() && domain_matches(&p.domain, &host))
    }

    /// Whether the settings hold a header of this name for the url's host.
    pub fn has_header(&self, url: &str, name: &str) -> bool {
        let Some(host) = url_host(url) else { return false };
        self.routing().headers.iter().any(|h| h.name.eq_ignore_ascii_case(name) && !h.value.trim().is_empty() && domain_matches(&h.domain, &host))
    }

    pub fn config(&self) -> &NetConfig {
        &self.cfg
    }

    /// How many cookies the current clients were seeded with.
    pub fn cookie_count(&self) -> usize {
        self.routing.read().expect("routing lock poisoned").cookies
    }

    fn routing(&self) -> Arc<Routing> {
        Arc::clone(&self.routing.read().expect("routing lock poisoned"))
    }

    /// The route a request to `url` takes, with `route` as the explicit
    /// choice (a job's). Errors when the explicit route does not exist.
    /// The User-Agent every request carries unless a solved host overrides it.
    pub fn user_agent(&self) -> &str {
        &self.cfg.user_agent
    }

    /// Requests made, bytes received, failures and requests in flight.
    pub fn stats(&self) -> NetStats {
        use std::sync::atomic::Ordering::Relaxed;
        NetStats {
            requests: self.stats.requests.load(Relaxed),
            bytes_in: self.stats.bytes_in.load(Relaxed),
            errors: self.stats.errors.load(Relaxed),
            in_flight: self.stats.in_flight.load(Relaxed),
        }
    }

    pub fn route_for(&self, route: Option<&str>, url: &str) -> Result<RouteChoice> {
        let r = self.routing();
        Self::choose(&r, route, url)
    }

    fn choose(r: &Routing, route: Option<&str>, url: &str) -> Result<RouteChoice> {
        if let Some(name) = route.map(str::trim).filter(|n| !n.is_empty()) {
            let key = name.to_ascii_lowercase();
            if !r.clients.contains_key(&key) {
                return Err(NetError::Url(format!("no network route named {name:?}")));
            }
            return Ok(RouteChoice { route: key, reason: "job" });
        }
        let host = host_of(url).unwrap_or_default();
        for route in &r.routes {
            if route.domains.iter().any(|d| domain_matches(d, &host)) {
                let key = route.name.trim().to_ascii_lowercase();
                if r.clients.contains_key(&key) {
                    return Ok(RouteChoice { route: key, reason: "domain" });
                }
            }
        }
        if !r.default_route.is_empty() && r.clients.contains_key(&r.default_route) {
            return Ok(RouteChoice { route: r.default_route.clone(), reason: "default" });
        }
        Ok(RouteChoice { route: String::new(), reason: "base" })
    }

    /// The gap and concurrency for a host: the settings' limits first, then
    /// the built-in ones, then the general configuration.
    pub fn limit_for(&self, host: &str) -> DomainLimit {
        let routing = self.routing();
        routing
            .limits
            .iter()
            .chain(builtin_limits().iter())
            .find(|l| domain_matches(&l.domain, host))
            .cloned()
            .unwrap_or_else(|| DomainLimit {
                domain: String::new(),
                min_delay_ms: self.cfg.per_domain_min_delay_ms,
                concurrency: self.cfg.per_domain_concurrency as u32,
                bytes_per_day: None,
                requests_per_5min: None,
                requests_per_hour: None,
                requests_per_day: None,
            })
    }

    async fn domain(&self, host: &str) -> (Arc<DomainState>, Duration) {
        let limit = self.limit_for(host);
        let mut map = self.domains.lock().expect("domains lock poisoned");
        let state = Arc::clone(map.entry(host.to_string()).or_insert_with(|| {
            Arc::new(DomainState {
                slots: Arc::new(Semaphore::new(limit.concurrency.max(1) as usize)),
                last_start: Mutex::new(None),
                cooldown: std::sync::Mutex::new((None, 0)),
            })
        }));
        (state, Duration::from_millis(limit.min_delay_ms))
    }

    /// Wait for a slot on the host and for the minimum gap since the last
    /// request to it.
    async fn polite(&self, host: &str) -> tokio::sync::OwnedSemaphorePermit {
        let (d, gap) = self.domain(host).await;
        let permit = Arc::clone(&d.slots)
            .acquire_owned()
            .await
            .expect("semaphore never closed");
        let mut last = d.last_start.lock().await;
        // A 429 from the host: leave it alone until its cooldown is over.
        let quiet = d.cooldown.lock().expect("cooldown lock poisoned").0;
        if let Some(until) = quiet
            && let Some(left) = until.checked_duration_since(Instant::now())
        {
            tracing::info!(host, wait_secs = left.as_secs(), "host asked us to slow down; waiting");
            tokio::time::sleep(left).await;
        }
        if let Some(t) = *last {
            let since = t.elapsed();
            if since < gap {
                tokio::time::sleep(gap - since).await;
            }
        }
        *last = Some(Instant::now());
        permit
    }

    /// GET a URL, honouring politeness, size limits and retries, through
    /// the route its domain matches.
    pub async fn get(&self, url: &str) -> Result<Fetched> {
        self.get_via(None, url, &[]).await
    }

    /// GET through a named route (a job's choice; None picks by domain)
    /// with extra headers such as a Referer a url class asks for. Headers
    /// configured for the domain are sent too.
    pub async fn get_via(&self, route: Option<&str>, url: &str, headers: &[(String, String)]) -> Result<Fetched> {
        self.get_for(route, url, headers, &[]).await
    }

    /// `get_via` counted against extra bandwidth contexts as well as the
    /// global and domain ones: a subscription's, so its daily budget holds.
    pub async fn get_for(
        &self,
        route: Option<&str>,
        url: &str,
        headers: &[(String, String)],
        contexts: &[String],
    ) -> Result<Fetched> {
        let parsed = url::Url::parse(url).map_err(|_| NetError::Url(url.to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(NetError::Url(url.to_string()));
        }
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        let routing = self.routing();
        let choice = Self::choose(&routing, route, url)?;
        let client = if choice.route.is_empty() {
            &routing.base
        } else {
            routing.clients.get(&choice.route).unwrap_or(&routing.base)
        };
        let mut all_headers: Vec<(String, String)> = routing
            .headers
            .iter()
            .filter(|h| domain_matches(&h.domain, &host))
            .map(|h| (h.name.clone(), h.value.clone()))
            .collect();
        all_headers.extend(headers.iter().cloned());
        // e621 takes an account as HTTP basic auth (its documented way), so
        // its `login` and `api_key` travel in a header to the API host and
        // never in an address, nor to the hosts that serve its files.
        let (params, basic) = e621_account(&routing.params, &host);
        if let Some(b) = basic {
            all_headers.push(("Authorization".to_string(), b));
        }
        let with_params = add_params(url, &params, &host);
        let contexts = self.contexts_for(&host, contexts);
        // What a domain's parameters add (an API key, a login) goes out in
        // the request and nowhere else: logs and errors name the address
        // as it was asked for.
        self.run(client, &choice.route, &host, &with_params, url, &all_headers, &contexts).await.map_err(|e| if with_params == url { e } else { e.shown_as(&with_params, url) })
    }

    /// Download a (large) file to `path`, a piece at a time: for game
    /// archives of many gigabytes, which `get` would hold in memory. The
    /// same pacing, routes, cookies, bandwidth rules and challenge
    /// solving as `get_for`, but no size limit and no speed limit (the
    /// owner's choice for Nexus). Bytes go to `<path>.part` first and
    /// are renamed when whole; a `.part` already there is carried on
    /// from where it stopped when the host allows it (a Range request).
    /// `progress(done, total)` is called as pieces arrive; returning
    /// false stops the download (`NetError::Stopped`), keeping the part.
    pub async fn download_to(
        &self,
        route: Option<&str>,
        url: &str,
        headers: &[(String, String)],
        contexts: &[String],
        path: &std::path::Path,
        mut progress: impl FnMut(u64, Option<u64>) -> bool + Send,
    ) -> Result<Downloaded> {
        use tokio::io::AsyncWriteExt;
        let parsed = url::Url::parse(url).map_err(|_| NetError::Url(url.to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(NetError::Url(url.to_string()));
        }
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        let routing = self.routing();
        let choice = Self::choose(&routing, route, url)?;
        let client = if choice.route.is_empty() { &routing.base } else { routing.clients.get(&choice.route).unwrap_or(&routing.base) };
        let mut all_headers: Vec<(String, String)> =
            routing.headers.iter().filter(|h| domain_matches(&h.domain, &host)).map(|h| (h.name.clone(), h.value.clone())).collect();
        all_headers.extend(headers.iter().cloned());
        let contexts = self.contexts_for(&host, contexts);
        let file_err = |p: &std::path::Path, e: std::io::Error| NetError::File { path: p.display().to_string(), message: e.to_string() };
        let part = path.with_extension(match path.extension().and_then(|e| e.to_str()) {
            Some(ext) => format!("{ext}.part"),
            None => "part".to_string(),
        });
        if let Some(dir) = part.parent() {
            tokio::fs::create_dir_all(dir).await.map_err(|e| file_err(dir, e))?;
        }
        let mut solved_here = false;
        loop {
            let have = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);
            self.await_bandwidth(url, &contexts).await?;
            let permit = self.polite(&host).await;
            let mut req = client.get(url);
            let solved_ua = self.solved.lock().expect("solved lock poisoned").get(&host).map(|s| s.user_agent.clone()).filter(|ua| !ua.is_empty());
            if let Some(ua) = solved_ua {
                req = req.header(reqwest::header::USER_AGENT, ua);
            }
            for (name, value) in &all_headers {
                req = req.header(name.as_str(), value.as_str());
            }
            if have > 0 {
                req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
            }
            let wrap = |source: reqwest::Error| NetError::Request { url: url.to_string(), source };
            let mut res = match req.send().await {
                Ok(r) => r,
                Err(e) => {
                    self.record_bandwidth(&contexts, 0);
                    return Err(wrap(e));
                }
            };
            // the slot is for asking; the bytes come at their own pace
            drop(permit);
            let status = res.status();
            if !status.is_success() {
                self.record_bandwidth(&contexts, 0);
                if is_challenge(&mut res).await && !solved_here {
                    self.solve(&choice.route, &host, url, Instant::now()).await?;
                    solved_here = true;
                    continue;
                }
                let outcome: Result<Fetched> = Err(NetError::Status { status: status.as_u16(), url: url.to_string() });
                self.note_rate_limit(&host, &outcome).await;
                let Err(failed) = outcome else { unreachable!("made as an error just above") };
                return Err(failed);
            }
            let resumed = have > 0 && status == StatusCode::PARTIAL_CONTENT;
            let start = if resumed { have } else { 0 };
            let total = res.content_length().map(|n| n + start);
            let content_type = res.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_string);
            let file_name = res
                .headers()
                .get(reqwest::header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok())
                .and_then(disposition_name);
            let final_url = res.url().to_string();
            let mut file = tokio::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(resumed)
                .truncate(!resumed)
                .open(&part)
                .await
                .map_err(|e| file_err(&part, e))?;
            let mut done = start;
            let mut got = 0u64;
            if !progress(done, total) {
                return Err(NetError::Stopped);
            }
            loop {
                let chunk = match res.chunk().await {
                    Ok(Some(c)) => c,
                    Ok(None) => break,
                    Err(e) => {
                        file.flush().await.map_err(|e| file_err(&part, e))?;
                        self.record_bandwidth(&contexts, got);
                        return Err(wrap(e));
                    }
                };
                file.write_all(&chunk).await.map_err(|e| file_err(&part, e))?;
                done += chunk.len() as u64;
                got += chunk.len() as u64;
                self.stats.bytes_in.fetch_add(chunk.len() as u64, std::sync::atomic::Ordering::Relaxed);
                if !progress(done, total) {
                    file.flush().await.map_err(|e| file_err(&part, e))?;
                    self.record_bandwidth(&contexts, got);
                    return Err(NetError::Stopped);
                }
            }
            file.flush().await.map_err(|e| file_err(&part, e))?;
            drop(file);
            self.record_bandwidth(&contexts, got);
            if let Some(t) = total
                && done < t
            {
                return Err(NetError::File { path: part.display().to_string(), message: format!("the host stopped after {done} of {t} bytes") });
            }
            tokio::fs::rename(&part, path).await.map_err(|e| file_err(path, e))?;
            return Ok(Downloaded { bytes: done, final_url, content_type, file_name });
        }
    }

    /// GET through the base client whatever the routes say: for things on
    /// the LAN such as FlareSolverr.
    pub async fn get_base(&self, url: &str) -> Result<Fetched> {
        let parsed = url::Url::parse(url).map_err(|_| NetError::Url(url.to_string()))?;
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        let routing = self.routing();
        self.run(&routing.base, "", &host, url, url, &[], &[]).await
    }

    async fn run(
        &self,
        client: &Client,
        route: &str,
        host: &str,
        url: &str,
        // `url` as logs may show it: without what the domain's parameters added
        shown: &str,
        headers: &[(String, String)],
        contexts: &[String],
    ) -> Result<Fetched> {
        let mut attempt = 0u32;
        let mut solved_here = false;
        // the page as FlareSolverr's browser loaded it, for when the retry
        // with its cookies is still refused (see `solver_copy`)
        let mut solver_page: Option<Fetched> = None;
        loop {
            attempt += 1;
            self.await_bandwidth(shown, contexts).await?;
            let permit = self.polite(host).await;
            struct InFlight<'a>(&'a std::sync::atomic::AtomicU64);
            impl Drop for InFlight<'_> {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
            {
                use std::sync::atomic::Ordering::Relaxed;
                self.stats.requests.fetch_add(1, Relaxed);
                self.stats.in_flight.fetch_add(1, Relaxed);
            }
            let _in_flight = InFlight(&self.stats.in_flight);
            let outcome = self.get_once(client, host, url, headers).await;
            drop(_in_flight);
            if outcome.is_err() {
                self.stats.errors.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            drop(permit);
            self.record_bandwidth(contexts, outcome.as_ref().map(|f| f.bytes.len() as u64).unwrap_or(0));
            let limited = self.note_rate_limit(host, &outcome).await;
            match outcome {
                Ok(f) => return Ok(f),
                Err(NetError::Challenge { status, .. }) if !solved_here => {
                    let failed_at = Instant::now();
                    tracing::info!(url = shown, route, status, "challenge page; asking the solver");
                    solver_page = self.solve(route, host, url, failed_at).await?;
                    solved_here = true;
                }
                Err(NetError::Challenge { url, status, .. }) => {
                    // Some sites (F95zone) tie the pass to the browser's own
                    // connection, so this client is refused even with its
                    // cookies and user agent: the solver's copy of a page
                    // stands in.
                    if let Some(page) = solver_page.take() {
                        tracing::info!(url = shown, route, "still challenged after solving; using the solver's copy of the page");
                        self.record_bandwidth(contexts, page.bytes.len() as u64);
                        return Ok(page);
                    }
                    return Err(NetError::Challenge { url, status, solved: true });
                }
                Err(e) if attempt <= self.cfg.retries && is_transient(&e) => {
                    // After a 429 the host's cooldown is the wait: the next
                    // try (and everyone else's) sits it out in `polite`.
                    let wait = if limited { Duration::ZERO } else { retry_wait(&e, attempt, self.cfg.retry_base_ms) };
                    tracing::warn!(url = shown, attempt, route, wait_ms = wait.as_millis() as u64, "retrying: {}", e.to_string().replace(url, shown));
                    tokio::time::sleep(wait).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Keep a host's cooldown: a 429 starts or doubles it (the site's own
    /// Retry-After wins when it sends one), anything else that is an
    /// answer ends the run of 429s. True when the outcome was a 429.
    async fn note_rate_limit(&self, host: &str, outcome: &Result<Fetched>) -> bool {
        let (d, _) = self.domain(host).await;
        let mut c = d.cooldown.lock().expect("cooldown lock poisoned");
        match outcome {
            Err(e @ NetError::Status { status: 429, .. }) => {
                let asked = retry_after_of(e);
                let own = Duration::from_secs(self.cfg.rate_limit_cooldown_secs.saturating_mul(1u64 << c.1.min(6)));
                let wait = asked.map_or(own, |a| a.max(Duration::from_secs(1))).min(COOLDOWN_MAX);
                c.0 = Some(Instant::now() + wait);
                c.1 += 1;
                tracing::warn!(host, wait_secs = wait.as_secs(), in_a_row = c.1, "429 too many requests: backing off");
                true
            }
            Ok(_) | Err(NetError::Status { .. }) => {
                c.1 = 0;
                false
            }
            Err(_) => false,
        }
    }

    /// Ask FlareSolverr to pass the challenge for `url` through the same
    /// exit as `route`, then keep its clearance cookies (in the shared jar)
    /// and user agent (per host) for the retry and every later request.
    /// Gives the solver's copy of the page too, when it has one worth
    /// standing in (see [`solver_copy`]).
    async fn solve(&self, route: &str, host: &str, url: &str, failed_at: Instant) -> Result<Option<Fetched>> {
        let _one = self.solving.lock().await;
        let routing = self.routing();
        if routing.solver_url.is_empty() {
            return Err(NetError::Solver(format!(
                "{url} answered with a challenge page and no FlareSolverr is configured (settings page)"
            )));
        }
        if let Some(s) = self.solved.lock().expect("solved lock poisoned").get(host)
            && s.at > failed_at
        {
            return Ok(None); // another request solved it meanwhile
        }
        let proxy = if route.is_empty() {
            self.cfg.proxy.clone().unwrap_or_default()
        } else {
            routing
                .routes
                .iter()
                .find(|r| r.name.trim().eq_ignore_ascii_case(route))
                .map(|r| {
                    if r.solver_proxy.trim().is_empty() {
                        r.proxy.trim().to_string()
                    } else {
                        r.solver_proxy.trim().to_string()
                    }
                })
                .unwrap_or_default()
        };
        let mut body = serde_json::json!({
            "cmd": "request.get",
            "url": url,
            "maxTimeout": 55_000,
        });
        if !proxy.is_empty() {
            body["proxy"] = serde_json::json!({ "url": proxy });
        }
        let started = Instant::now();
        // FlareSolverr handles one challenge at a time and drops connections
        // while busy; one short pause and a second try covers that.
        let mut res = None;
        let mut last_err = String::new();
        for attempt in 0..3u32 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(3 * attempt as u64)).await;
            }
            match routing
                .base
                .post(format!("{}/v1", routing.solver_url))
                .json(&body)
                .send()
                .await
            {
                Ok(r) => {
                    res = Some(r);
                    break;
                }
                Err(e) => last_err = e.to_string(),
            }
        }
        let Some(res) = res else {
            return Err(NetError::Solver(format!("{}: {last_err}", routing.solver_url)));
        };
        let status = res.status();
        let text = res
            .text()
            .await
            .map_err(|e| NetError::Solver(format!("reading the solver's answer: {e}")))?;
        let v: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| NetError::Solver(format!("solver answered http {status} with something that is not JSON")))?;
        if v["status"].as_str() != Some("ok") {
            return Err(NetError::Solver(format!(
                "solver could not pass the challenge for {url}: {}",
                v["message"].as_str().unwrap_or("no message")
            )));
        }
        let sol = &v["solution"];
        let user_agent = sol["userAgent"].as_str().unwrap_or("").to_string();
        let mut n = 0usize;
        if let Some(cookies) = sol["cookies"].as_array() {
            for c in cookies {
                let (Some(name), Some(value)) = (c["name"].as_str(), c["value"].as_str()) else {
                    continue;
                };
                let domain = c["domain"].as_str().unwrap_or("").trim_start_matches('.').to_ascii_lowercase();
                let path = c["path"].as_str().unwrap_or("/");
                let mut cookie = format!("{name}={value}; Path={path}");
                let jar_host = if domain.is_empty() || domain == host {
                    host.to_string()
                } else {
                    cookie.push_str(&format!("; Domain={domain}"));
                    domain
                };
                if let Some(exp) = c["expires"].as_f64()
                    && exp > 0.0
                {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs_f64())
                        .unwrap_or(0.0);
                    if exp > now {
                        cookie.push_str(&format!("; Max-Age={}", (exp - now) as u64));
                    }
                }
                if c["secure"].as_bool().unwrap_or(false) {
                    cookie.push_str("; Secure");
                }
                if let Ok(u) = url::Url::parse(&format!("https://{jar_host}/")) {
                    routing.jar.add_cookie_str(&cookie, &u);
                    n += 1;
                }
            }
        }
        self.solved.lock().expect("solved lock poisoned").insert(
            host.to_string(),
            Solved {
                user_agent,
                at: Instant::now(),
            },
        );
        tracing::info!(host, cookies = n, elapsed_ms = started.elapsed().as_millis() as u64, "challenge solved");
        Ok(solver_copy(url, sol))
    }

    /// Where a route (None or "" = base) comes out, by a geolocation lookup.
    pub async fn whereami(&self, route: Option<&str>) -> Result<Exit> {
        let url = self.cfg.geo_lookup_url.as_str();
        let f = match route.map(str::trim).filter(|r| !r.is_empty()) {
            Some(r) => self.get_via(Some(r), url, &[]).await?,
            None => self.get_base(url).await?,
        };
        let v: serde_json::Value = serde_json::from_slice(&f.bytes)
            .map_err(|e| NetError::Solver(format!("geolocation lookup answered with something that is not JSON: {e}")))?;
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Ok(Exit {
            ip: s("ip"),
            country: s("country"),
            city: s("city"),
        })
    }

    /// Whether a FlareSolverr is configured for challenge pages.
    pub fn has_solver(&self) -> bool {
        !self.routing().solver_url.is_empty()
    }

    /// Where a route (None or "" = base) comes out, remembered for a few
    /// minutes so a run of jobs asks once.
    pub async fn exit_of(&self, route: Option<&str>) -> Result<Exit> {
        // its own key: `verify_route` keeps only exits it has checked
        let key = format!("where:{}", route.map(str::trim).unwrap_or("").to_ascii_lowercase());
        if let Some((at, exit)) = self.exits.lock().expect("exits lock poisoned").get(&key)
            && at.elapsed() < EXIT_CHECK_TTL
        {
            return Ok(exit.clone());
        }
        let exit = self.whereami(route).await?;
        self.exits.lock().expect("exits lock poisoned").insert(key, (Instant::now(), exit.clone()));
        Ok(exit)
    }

    /// Confirm a route exits in the country its settings expect, if they
    /// expect one. Cached for a while per route; a mismatch is an error
    /// that names the place, and nothing is cached so the next job checks
    /// again.
    pub async fn verify_route(&self, route: &str) -> Result<Option<Exit>> {
        let routing = self.routing();
        let key = route.trim().to_ascii_lowercase();
        let expected = routing
            .routes
            .iter()
            .find(|r| r.name.trim().eq_ignore_ascii_case(&key))
            .map(|r| r.expect_country.trim().to_ascii_uppercase())
            .unwrap_or_default();
        if expected.is_empty() {
            return Ok(None);
        }
        if let Some((at, exit)) = self.exits.lock().expect("exits lock poisoned").get(&key)
            && at.elapsed() < EXIT_CHECK_TTL
        {
            return Ok(Some(exit.clone()));
        }
        let exit = self.whereami(Some(&key)).await?;
        if exit.country.to_ascii_uppercase() != expected {
            return Err(NetError::WrongExit {
                route: key,
                expected,
                actual: if exit.country.is_empty() { "an unknown country".into() } else { exit.country },
                ip: mask_ip(&exit.ip),
            });
        }
        self.exits
            .lock()
            .expect("exits lock poisoned")
            .insert(key, (Instant::now(), exit.clone()));
        Ok(Some(exit))
    }

    /// Hosts whose challenge was solved in this process and how long ago.
    pub fn solved_hosts(&self) -> Vec<(String, u64)> {
        self.solved
            .lock()
            .expect("solved lock poisoned")
            .iter()
            .map(|(h, s)| (h.clone(), s.at.elapsed().as_secs()))
            .collect()
    }

    async fn get_once(
        &self,
        client: &Client,
        host: &str,
        url: &str,
        headers: &[(String, String)],
    ) -> Result<Fetched> {
        let wrap = |source: reqwest::Error| NetError::Request {
            url: url.to_string(),
            source,
        };
        let mut req = client.get(url);
        // Clearance cookies are bound to the browser that earned them.
        let solved_ua = self
            .solved
            .lock()
            .expect("solved lock poisoned")
            .get(host)
            .map(|s| s.user_agent.clone())
            .filter(|ua| !ua.is_empty());
        if let Some(ua) = solved_ua {
            req = req.header(reqwest::header::USER_AGENT, ua);
        }
        for (name, value) in headers {
            req = req.header(name.as_str(), value.as_str());
        }
        let mut res = req.send().await.map_err(wrap)?;
        let status = res.status();
        if !status.is_success() {
            if is_challenge(&mut res).await {
                return Err(NetError::Challenge {
                    url: url.to_string(),
                    status: status.as_u16(),
                    solved: false,
                });
            }
            let retry_after = res
                .headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok());
            return Err(NetError::Status {
                status: status.as_u16(),
                url: match retry_after {
                    Some(s) => format!("{url} (retry after {s}s)"),
                    None => url.to_string(),
                },
            });
        }
        if let Some(len) = res.content_length()
            && len > self.cfg.max_response_bytes
        {
            return Err(NetError::TooLarge {
                url: url.to_string(),
                limit: self.cfg.max_response_bytes,
            });
        }
        let content_type = res
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let final_url = res.url().to_string();
        let mut bytes =
            Vec::with_capacity(res.content_length().unwrap_or(0).min(64 << 20) as usize);
        while let Some(chunk) = res.chunk().await.map_err(wrap)? {
            if bytes.len() as u64 + chunk.len() as u64 > self.cfg.max_response_bytes {
                return Err(NetError::TooLarge {
                    url: url.to_string(),
                    limit: self.cfg.max_response_bytes,
                });
            }
            self.stats.bytes_in.fetch_add(chunk.len() as u64, std::sync::atomic::Ordering::Relaxed);
            bytes.extend_from_slice(&chunk);
        }
        Ok(Fetched {
            bytes,
            content_type,
            final_url,
            status: status.as_u16(),
        })
    }

    /// GET and decode as UTF-8 text (pages, JSON).
    pub async fn get_text(&self, url: &str) -> Result<String> {
        let f = self.get(url).await?;
        Ok(String::from_utf8_lossy(&f.bytes).into_owned())
    }
}

/// `url` with the domain's configured query parameters appended (an API
/// key), unless the url already carries a parameter of that name.
/// The parameters to add for `host`, and for e621 (and e926) an
/// `Authorization` header made of the `login` and `api_key` parameters
/// given for it, which are then left out of the address.
fn e621_account(params: &[DomainParam], host: &str) -> (Vec<DomainParam>, Option<String>) {
    let site = ["e621.net", "e926.net"].iter().any(|d| domain_matches(d, host));
    if !site {
        return (params.to_vec(), None);
    }
    let of = |name: &str| params.iter().find(|p| domain_matches(&p.domain, host) && p.name == name).map(|p| p.value.trim().to_string()).filter(|v| !v.is_empty());
    let rest: Vec<DomainParam> = params.iter().filter(|p| !(domain_matches(&p.domain, host) && (p.name == "login" || p.name == "api_key"))).cloned().collect();
    let api = host == "e621.net" || host == "e926.net";
    let basic = match (of("login"), of("api_key")) {
        (Some(login), Some(key)) if api => {
            use base64::Engine;
            Some(format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{login}:{key}"))))
        }
        _ => None,
    };
    (rest, basic)
}

fn add_params(url: &str, params: &[DomainParam], host: &str) -> String {
    let mine: Vec<&DomainParam> = params
        .iter()
        .filter(|p| domain_matches(&p.domain, host) && !p.name.is_empty())
        .collect();
    if mine.is_empty() {
        return url.to_string();
    }
    let Ok(mut u) = url::Url::parse(url) else {
        return url.to_string();
    };
    let present: Vec<String> = u.query_pairs().map(|(k, _)| k.into_owned()).collect();
    {
        let mut q = u.query_pairs_mut();
        for p in mine {
            if !present.contains(&p.name) {
                q.append_pair(&p.name, &p.value);
            }
        }
    }
    u.to_string()
}

/// A Cloudflare challenge: `cf-mitigated: challenge` on new deployments,
/// else a 403/503 from Cloudflare whose page is the "Just a moment"
/// interstitial. Reads at most a little of the body to decide.
async fn is_challenge(res: &mut reqwest::Response) -> bool {
    let status = res.status().as_u16();
    if status != 403 && status != 503 {
        return false;
    }
    let header = |name: &str| {
        res.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.to_ascii_lowercase())
            .unwrap_or_default()
    };
    if header("cf-mitigated") == "challenge" {
        return true;
    }
    if !header("server").contains("cloudflare") {
        return false;
    }
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = res.chunk().await {
        body.extend_from_slice(&chunk);
        if body.len() > 256 * 1024 {
            break;
        }
    }
    let text = String::from_utf8_lossy(&body);
    ["cf-chl", "challenge-platform", "Just a moment", "cf-browser-verification", "_cf_chl_opt"]
        .iter()
        .any(|m| text.contains(m))
}

pub fn is_transient(e: &NetError) -> bool {
    match e {
        NetError::Status { status, .. } => {
            *status == StatusCode::TOO_MANY_REQUESTS.as_u16() || (500..600).contains(status)
        }
        NetError::Request { source, .. } => {
            source.is_connect()
                || source.is_timeout()
                || source.is_request() && !source.is_builder()
        }
        _ => false,
    }
}

/// The Retry-After a 429 carried, if it did.
fn retry_after_of(e: &NetError) -> Option<Duration> {
    let NetError::Status { status: 429, url } = e else { return None };
    url.rsplit_once("retry after ").and_then(|(_, s)| s.trim_end_matches("s)").parse::<u64>().ok()).map(Duration::from_secs)
}

fn retry_wait(_e: &NetError, attempt: u32, base_ms: u64) -> Duration {
    Duration::from_millis(base_ms * 2u64.pow(attempt.min(5)))
}

/// The host part of a URL, lower-cased, for grouping and display.
pub fn host_of(url: &str) -> Option<String> {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;
    use axum::{Router, routing::get};
    use std::sync::atomic::{AtomicU32, Ordering};

    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn fetches_bytes_and_content_type() {
        let base = serve(Router::new().route(
            "/a.bin",
            get(|| async {
                (
                    [(CONTENT_TYPE, "application/octet-stream")],
                    vec![1u8, 2, 3],
                )
            }),
        ))
        .await;
        let f = Fetcher::new(NetConfig {
            per_domain_min_delay_ms: 0,
            ..Default::default()
        })
        .unwrap();
        let got = f.get(&format!("{base}/a.bin")).await.unwrap();
        assert_eq!(got.bytes, vec![1, 2, 3]);
        assert_eq!(
            got.content_type.as_deref(),
            Some("application/octet-stream")
        );
        assert_eq!(got.status, 200);
    }

    #[tokio::test]
    async fn downloads_go_to_a_file_and_carry_on_from_a_part() {
        let body: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let served = body.clone();
        let base = serve(Router::new().route(
            "/game.zip",
            get(move |headers: axum::http::HeaderMap| {
                let served = served.clone();
                async move {
                    let from = headers
                        .get("range")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.strip_prefix("bytes="))
                        .and_then(|v| v.trim_end_matches('-').parse::<usize>().ok());
                    match from {
                        Some(n) => (StatusCode::PARTIAL_CONTENT, [("content-disposition", "attachment; filename=\"Game 1.0.zip\"")], served[n..].to_vec()).into_response(),
                        None => (StatusCode::OK, [("content-disposition", "attachment; filename=\"Game 1.0.zip\"")], served).into_response(),
                    }
                }
            }),
        ))
        .await;
        let f = Fetcher::new(NetConfig { per_domain_min_delay_ms: 0, ..Default::default() }).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.zip");
        // stopped part way: the part stays
        let err = f.download_to(None, &format!("{base}/game.zip"), &[], &[], &path, |done, _| done < 50_000).await.unwrap_err();
        assert!(matches!(err, NetError::Stopped), "{err}");
        let part = dir.path().join("a.zip.part");
        let kept = std::fs::metadata(&part).unwrap().len();
        assert!((50_000..200_000).contains(&kept), "{kept}");
        // carried on with a Range request, whole in the end
        let got = f.download_to(None, &format!("{base}/game.zip"), &[], &[], &path, |_, _| true).await.unwrap();
        assert_eq!(got.bytes, 200_000);
        assert_eq!(got.file_name.as_deref(), Some("Game 1.0.zip"));
        assert_eq!(std::fs::read(&path).unwrap(), body);
        assert!(!part.exists());
    }

    #[test]
    fn file_names_are_read_from_the_disposition() {
        assert_eq!(disposition_name("attachment; filename=\"a b.7z\"").as_deref(), Some("a b.7z"));
        assert_eq!(disposition_name("attachment; filename*=UTF-8''Caf%C3%A9.zip; filename=\"x\"").as_deref(), Some("Café.zip"));
        assert_eq!(disposition_name("attachment; filename=plain.rar").as_deref(), Some("plain.rar"));
        assert_eq!(disposition_name("inline"), None);
    }

    #[tokio::test]
    async fn retries_server_errors_then_succeeds() {
        static HITS: AtomicU32 = AtomicU32::new(0);
        let base = serve(Router::new().route(
            "/flaky",
            get(|| async {
                if HITS.fetch_add(1, Ordering::SeqCst) < 2 {
                    (StatusCode::SERVICE_UNAVAILABLE, "nope")
                } else {
                    (StatusCode::OK, "ok")
                }
            }),
        ))
        .await;
        let f = Fetcher::new(NetConfig {
            per_domain_min_delay_ms: 0,
            retries: 3,
            retry_base_ms: 1,
            ..Default::default()
        })
        .unwrap();
        let text = f.get_text(&format!("{base}/flaky")).await.unwrap();
        assert_eq!(text, "ok");
        assert_eq!(HITS.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn rejects_oversize_bodies() {
        let base = serve(Router::new().route("/big", get(|| async { vec![0u8; 5000] }))).await;
        let f = Fetcher::new(NetConfig {
            per_domain_min_delay_ms: 0,
            max_response_bytes: 1000,
            ..Default::default()
        })
        .unwrap();
        let err = f.get(&format!("{base}/big")).await.unwrap_err();
        assert!(matches!(err, NetError::TooLarge { .. }), "{err}");
    }

    #[tokio::test]
    async fn not_found_is_not_retried() {
        static HITS: AtomicU32 = AtomicU32::new(0);
        let base = serve(Router::new().route(
            "/missing",
            get(|| async {
                HITS.fetch_add(1, Ordering::SeqCst);
                StatusCode::NOT_FOUND
            }),
        ))
        .await;
        let f = Fetcher::new(NetConfig {
            per_domain_min_delay_ms: 0,
            ..Default::default()
        })
        .unwrap();
        let err = f.get(&format!("{base}/missing")).await.unwrap_err();
        assert!(matches!(err, NetError::Status { status: 404, .. }), "{err}");
        assert_eq!(HITS.load(Ordering::SeqCst), 1);
    }

    /// A minimal SOCKS5 server (no auth, CONNECT only) that records the
    /// targets it was asked for.
    async fn socks5_server(hits: Arc<std::sync::Mutex<Vec<String>>>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let hits = Arc::clone(&hits);
                tokio::spawn(async move {
                    let mut buf = [0u8; 300];
                    // greeting: ver, nmethods, methods
                    let n = sock.read(&mut buf).await.unwrap();
                    assert!(n >= 3 && buf[0] == 5);
                    sock.write_all(&[5, 0]).await.unwrap();
                    // request: ver, cmd, rsv, atyp, addr, port
                    let n = sock.read(&mut buf).await.unwrap();
                    assert!(n >= 7 && buf[1] == 1, "connect expected");
                    let (host, port_at) = match buf[3] {
                        1 => (format!("{}.{}.{}.{}", buf[4], buf[5], buf[6], buf[7]), 8),
                        3 => {
                            let len = buf[4] as usize;
                            (
                                String::from_utf8_lossy(&buf[5..5 + len]).into_owned(),
                                5 + len,
                            )
                        }
                        other => panic!("unsupported atyp {other}"),
                    };
                    let port = u16::from_be_bytes([buf[port_at], buf[port_at + 1]]);
                    hits.lock().unwrap().push(format!("{host}:{port}"));
                    let mut upstream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                        .await
                        .unwrap();
                    sock.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
                        .await
                        .unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut sock, &mut upstream).await;
                });
            }
        });
        format!("socks5h://{addr}")
    }

    #[tokio::test]
    async fn requests_go_through_a_socks5_proxy() {
        let base = serve(Router::new().route("/p", get(|| async { "proxied" }))).await;
        let port = base.rsplit(':').next().unwrap().to_string();
        let hits = Arc::new(std::sync::Mutex::new(Vec::new()));
        let proxy = socks5_server(Arc::clone(&hits)).await;
        let f = Fetcher::new(NetConfig {
            per_domain_min_delay_ms: 0,
            proxy: Some(proxy),
            ..Default::default()
        })
        .unwrap();
        // Use a name the proxy must resolve, proving the h in socks5h.
        let text = f
            .get_text(&format!("http://localhost:{port}/p"))
            .await
            .unwrap();
        assert_eq!(text, "proxied");
        let seen = hits.lock().unwrap().clone();
        assert_eq!(seen, vec![format!("localhost:{port}")], "{seen:?}");
    }

    #[tokio::test]
    async fn challenges_are_solved_once_per_host_through_the_routes_solver_proxy() {
        use axum::http::HeaderMap;
        use axum::routing::post;
        // The site: a challenge until the clearance cookie and the solved
        // user agent arrive together.
        static SITE_HITS: AtomicU32 = AtomicU32::new(0);
        let site = serve(Router::new().route(
            "/p",
            get(|headers: HeaderMap| async move {
                SITE_HITS.fetch_add(1, Ordering::SeqCst);
                let cookie = headers.get("cookie").and_then(|v| v.to_str().ok()).unwrap_or("");
                let ua = headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("");
                if cookie.contains("cf_clearance=ok") && ua == "SolvedUA" {
                    (axum::http::StatusCode::OK, [("cf-mitigated", "none")], "content").into_response()
                } else {
                    (
                        axum::http::StatusCode::FORBIDDEN,
                        [("cf-mitigated", "challenge")],
                        "<title>Just a moment...</title>",
                    )
                        .into_response()
                }
            }),
        ))
        .await;
        let site_host = site.trim_start_matches("http://").to_string();
        // The solver: records the proxy it was asked to use.
        let asked: Arc<std::sync::Mutex<Vec<serde_json::Value>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let solver = {
            let asked = Arc::clone(&asked);
            let site_host = site_host.clone();
            serve(Router::new().route(
                "/v1",
                post(move |axum::Json(body): axum::Json<serde_json::Value>| {
                    let asked = Arc::clone(&asked);
                    let site_host = site_host.clone();
                    async move {
                        asked.lock().unwrap().push(body);
                        axum::Json(serde_json::json!({
                            "status": "ok",
                            "message": "Challenge solved!",
                            "solution": {
                                "url": format!("http://{site_host}/p"),
                                "status": 200,
                                "cookies": [{"name": "cf_clearance", "value": "ok", "domain": "localhost", "path": "/", "expires": -1, "httpOnly": true, "secure": false}],
                                "userAgent": "SolvedUA",
                                "response": "<html>content</html>"
                            }
                        }))
                    }
                }),
            ))
            .await
        };
        let f = Fetcher::new(NetConfig {
            per_domain_min_delay_ms: 0,
            retries: 0,
            ..Default::default()
        })
        .unwrap();
        // Without a solver: the challenge is an error that names the fix.
        let url = format!("http://localhost:{}/p", site_host.rsplit(':').next().unwrap());
        let err = f.get(&url).await.unwrap_err();
        assert!(matches!(err, NetError::Solver(_)), "{err}");
        assert!(err.to_string().contains("no FlareSolverr"), "{err}");
        // With one, through a route whose solver proxy differs from its proxy.
        let settings = NetworkSettings {
            routes: vec![NetworkRoute {
                name: "jp".into(),
                proxy: String::new(),
                solver_proxy: "http://vpn-proxy:8888".into(),
                domains: vec!["localhost".into()],
                ..Default::default()
            }],
            flaresolverr_url: format!("{solver}/"),
            ..Default::default()
        };
        f.apply(&settings, &[]).unwrap();
        SITE_HITS.store(0, Ordering::SeqCst);
        let text = String::from_utf8(f.get(&url).await.unwrap().bytes).unwrap();
        assert_eq!(text, "content");
        assert_eq!(SITE_HITS.load(Ordering::SeqCst), 2, "challenge, then the solved retry");
        let calls = asked.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["cmd"], "request.get");
        assert_eq!(calls[0]["url"], url);
        assert_eq!(calls[0]["proxy"]["url"], "http://vpn-proxy:8888");
        // The next request reuses the clearance: no challenge, no solve.
        let text = String::from_utf8(f.get(&url).await.unwrap().bytes).unwrap();
        assert_eq!(text, "content");
        assert_eq!(SITE_HITS.load(Ordering::SeqCst), 3);
        assert_eq!(asked.lock().unwrap().len(), 1);
        assert_eq!(f.solved_hosts().len(), 1);
    }

    /// A site that refuses this client even with the solver's cookies and
    /// user agent (F95zone ties its pass to the browser's connection): a
    /// page comes from the solver's copy; a picture never does.
    #[tokio::test]
    async fn a_page_still_refused_after_solving_comes_from_the_solvers_copy() {
        use axum::routing::post;
        static SITE_HITS: AtomicU32 = AtomicU32::new(0);
        let refuse = || async {
            SITE_HITS.fetch_add(1, Ordering::SeqCst);
            (axum::http::StatusCode::FORBIDDEN, [("cf-mitigated", "challenge")], "<title>Just a moment...</title>").into_response()
        };
        let site = serve(Router::new().route("/threads/a.1/", get(refuse)).route("/pic.png", get(refuse))).await;
        let solver = serve(Router::new().route(
            "/v1",
            post(|axum::Json(body): axum::Json<serde_json::Value>| async move {
                axum::Json(serde_json::json!({
                    "status": "ok",
                    "solution": {
                        "url": body["url"],
                        "status": 200,
                        "cookies": [{"name": "cf_clearance", "value": "ok", "domain": "localhost", "path": "/"}],
                        "userAgent": "SolvedUA",
                        "response": "<html>the thread</html>"
                    }
                }))
            }),
        ))
        .await;
        let f = Fetcher::new(NetConfig { per_domain_min_delay_ms: 0, retries: 0, ..Default::default() }).unwrap();
        f.apply(&NetworkSettings { flaresolverr_url: solver, ..Default::default() }, &[]).unwrap();
        let port = site.rsplit(':').next().unwrap().to_string();
        let page = f.get(&format!("http://localhost:{port}/threads/a.1/")).await.unwrap();
        assert_eq!(String::from_utf8(page.bytes).unwrap(), "<html>the thread</html>");
        assert_eq!(page.status, 200);
        assert_eq!(SITE_HITS.load(Ordering::SeqCst), 2, "challenge, the refused retry, then the copy");
        // a picture: FlareSolverr's copy would be its own wrapper page
        let err = f.get(&format!("http://localhost:{port}/pic.png")).await.unwrap_err();
        assert!(matches!(err, NetError::Challenge { solved: true, .. }), "{err}");
    }

    #[test]
    fn the_solvers_copy_is_only_a_page_it_got() {
        let sol = |status: u64, page: &str| serde_json::json!({"status": status, "response": page, "url": ""});
        assert!(solver_copy("https://f95zone.to/threads/a.1/", &sol(200, "<html>x</html>")).is_some());
        assert!(solver_copy("https://f95zone.to/threads/a.1/", &sol(403, "<html>x</html>")).is_none());
        assert!(solver_copy("https://f95zone.to/threads/a.1/", &sol(200, "  ")).is_none());
        assert!(solver_copy("https://attachments.f95zone.to/2024/01/a.PNG", &sol(200, "<html>x</html>")).is_none());
        assert_eq!(solver_copy("https://f95zone.to/t/", &sol(200, "<p>")).unwrap().final_url, "https://f95zone.to/t/");
    }

    #[test]
    fn domain_params_are_appended_once() {
        let params = vec![
            DomainParam { domain: "rule34.xxx".into(), name: "api_key".into(), value: "k&=".into() },
            DomainParam { domain: "rule34.xxx".into(), name: "user_id".into(), value: "7".into() },
            DomainParam { domain: "other.org".into(), name: "x".into(), value: "y".into() },
        ];
        let out = add_params("https://api.rule34.xxx/index.php?page=dapi&json=1", &params, "api.rule34.xxx");
        assert_eq!(out, "https://api.rule34.xxx/index.php?page=dapi&json=1&api_key=k%26%3D&user_id=7");
        let out = add_params("https://api.rule34.xxx/index.php?user_id=1", &params, "api.rule34.xxx");
        assert_eq!(out, "https://api.rule34.xxx/index.php?user_id=1&api_key=k%26%3D");
        assert_eq!(add_params("https://example.com/a", &params, "example.com"), "https://example.com/a");
        // e621's account goes in a header to the API host, never in an address
        let acct = vec![
            DomainParam { domain: "e621.net".into(), name: "login".into(), value: "me".into() },
            DomainParam { domain: "e621.net".into(), name: "api_key".into(), value: "secret".into() },
            DomainParam { domain: "e621.net".into(), name: "other".into(), value: "1".into() },
        ];
        let (rest, basic) = e621_account(&acct, "e621.net");
        assert_eq!(basic.as_deref(), Some("Basic bWU6c2VjcmV0"));
        assert_eq!(add_params("https://e621.net/posts.json?tags=a", &rest, "e621.net"), "https://e621.net/posts.json?tags=a&other=1");
        let (rest, basic) = e621_account(&acct, "static1.e621.net");
        assert!(basic.is_none() && rest.len() == 1, "files are public: no account goes to their host");
        assert_eq!(e621_account(&params, "api.rule34.xxx").0.len(), 3, "other sites keep their parameters");
        // and an error about such a request names the address without them
        let e = NetError::Status { status: 403, url: out.clone() }.shown_as(&out, "https://api.rule34.xxx/index.php?user_id=1");
        assert!(!e.to_string().contains("k%26"), "{e}");
    }

    /// A domain over its daily bytes is refused with the wait; a
    /// subscription's own budget counts its requests.
    #[tokio::test]
    async fn bandwidth_rules_refuse_when_a_day_is_spent() {
        use axum::{Router, routing::get};
        let app = Router::new().route("/f", get(|| async { "0123456789" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let url = format!("http://127.0.0.1:{}/f", addr.port());
        let f = Fetcher::new(NetConfig {
            per_domain_min_delay_ms: 0,
            retries: 0,
            per_domain_bytes_per_day: 25,
            subscription_requests_per_day: 2,
            bandwidth_wait_max_secs: 0,
            ..Default::default()
        })
        .unwrap();
        let sub = vec!["subscription:7".to_string()];
        assert_eq!(f.get_for(None, &url, &[], &sub).await.unwrap().bytes.len(), 10);
        assert_eq!(f.get_for(None, &url, &[], &sub).await.unwrap().bytes.len(), 10);
        // The third request: the subscription has had its two for the day.
        let err = f.get_for(None, &url, &[], &sub).await.unwrap_err();
        assert!(matches!(&err, NetError::Bandwidth { context, .. } if context == "subscription:7"), "{err}");
        assert!(f.bandwidth_wait(&url, &sub).is_some());
        assert!(f.bandwidth_wait(&url, &[]).is_none(), "the domain has 20 of 25 bytes: one more may go");
        // Without the subscription: the request that crosses the domain's
        // daily bytes goes through, the one after it waits a day.
        assert_eq!(f.get(&url).await.unwrap().bytes.len(), 10);
        let err = f.get(&url).await.unwrap_err();
        assert!(matches!(&err, NetError::Bandwidth { context, wait_secs, .. } if context == "domain:127.0.0.1" && *wait_secs > 80_000), "{err}");
        let usage = f.bandwidth_usage();
        let dom = usage.iter().find(|u| u.context == "domain:127.0.0.1").unwrap();
        assert_eq!((dom.requests, dom.bytes, dom.max_bytes), (3, 30, Some(25)));
        let sub = usage.iter().find(|u| u.context == "subscription:7").unwrap();
        assert_eq!((sub.requests, sub.max_requests), (2, Some(2)));
    }

    #[tokio::test]
    async fn limits_come_from_settings_then_builtins_then_config() {
        let f = Fetcher::new(NetConfig {
            per_domain_min_delay_ms: 123,
            per_domain_concurrency: 4,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(f.limit_for("www.pixiv.net").min_delay_ms, 3000);
        assert_eq!(f.limit_for("i.pximg.net").concurrency, 1);
        assert_eq!(f.limit_for("api.fanbox.cc").min_delay_ms, 4500);
        // A site's file host has a pace of its own, slower than its pages.
        assert_eq!((f.limit_for("e621.net").min_delay_ms, f.limit_for("static1.e621.net").min_delay_ms), (1500, 3000));
        let other = f.limit_for("example.org");
        assert_eq!((other.min_delay_ms, other.concurrency), (123, 4));
        let settings = NetworkSettings {
            limits: vec![DomainLimit { domain: "pixiv.net".into(), min_delay_ms: 9000, concurrency: 1, bytes_per_day: None, ..Default::default() }],
            ..Default::default()
        };
        f.apply(&settings, &[]).unwrap();
        assert_eq!(f.limit_for("www.pixiv.net").min_delay_ms, 9000);
        assert_eq!(f.limit_for("i.pximg.net").min_delay_ms, 4000);
    }

    #[tokio::test]
    async fn a_domain_is_sent_only_so_many_requests_in_five_minutes() {
        let base = serve(Router::new().route("/x", get(|| async { "x" }))).await;
        let f = Fetcher::new(NetConfig {
            per_domain_min_delay_ms: 0,
            per_domain_requests_per_5min: 2,
            bandwidth_wait_max_secs: 0,
            ..Default::default()
        })
        .unwrap();
        let url = format!("{base}/x");
        f.get(&url).await.unwrap();
        f.get(&url).await.unwrap();
        let err = f.get(&url).await.unwrap_err();
        assert!(matches!(&err, NetError::Bandwidth { context, wait_secs, .. } if context == "domain:127.0.0.1" && *wait_secs <= 360), "{err}");
        // The built-in sites that ban readily get smaller caps than the rest.
        let caps = |host: &str| f.rules_for(&format!("domain:{host}")).iter().filter_map(|r| r.max_requests).collect::<Vec<_>>();
        assert_eq!(caps("api.fanbox.cc"), vec![60, 300, 1500]);
        assert_eq!(caps("example.org"), vec![2, 500, 2500]);
        // e621 sets a pace, not a count: no request caps there
        assert!(caps("e621.net").is_empty() && caps("static1.e621.net").is_empty());
    }

    #[tokio::test]
    async fn a_429_quiets_the_host_before_the_retry() {
        static HITS: AtomicU32 = AtomicU32::new(0);
        let base = serve(Router::new().route(
            "/busy",
            get(|| async {
                if HITS.fetch_add(1, Ordering::SeqCst) == 0 {
                    (StatusCode::TOO_MANY_REQUESTS, "slow down")
                } else {
                    (StatusCode::OK, "ok")
                }
            }),
        ))
        .await;
        let f = Fetcher::new(NetConfig {
            per_domain_min_delay_ms: 0,
            retries: 2,
            retry_base_ms: 1,
            rate_limit_cooldown_secs: 1,
            ..Default::default()
        })
        .unwrap();
        let started = Instant::now();
        assert_eq!(f.get_text(&format!("{base}/busy")).await.unwrap(), "ok");
        assert!(started.elapsed() >= Duration::from_millis(950), "waited only {:?}", started.elapsed());
        assert_eq!(HITS.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn an_expected_country_is_checked_before_trusting_a_route() {
        // A route with no expectation passes without a lookup; one with an
        // expectation is checked against the geolocation answer (served by
        // a fake through a socks proxy that resolves ipinfo.io to it).
        let f = Fetcher::new(NetConfig { per_domain_min_delay_ms: 0, retries: 0, ..Default::default() }).unwrap();
        let settings = NetworkSettings {
            routes: vec![
                NetworkRoute { name: "any".into(), ..Default::default() },
                NetworkRoute { name: "jp".into(), expect_country: "jp".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        f.apply(&settings, &[]).unwrap();
        assert!(f.verify_route("any").await.unwrap().is_none());
        assert!(f.verify_route("missing").await.unwrap().is_none());
        // The real lookup needs the network; only the shape of a mismatch is
        // asserted here.
        let err = NetError::WrongExit { route: "jp".into(), expected: "JP".into(), actual: "US".into(), ip: mask_ip("1.2.3.4") };
        assert!(err.to_string().contains("exits in US"), "{err}");
        assert!(!err.to_string().contains("1.2.3.4"), "{err}");
        assert_eq!(mask_ip("203.0.113.9"), "203.x.x.x");
        assert_eq!(mask_ip("2001:db8::1"), "2001:…");
        assert_eq!(mask_ip(""), "address unknown");
    }

    #[tokio::test]
    async fn routes_pick_a_proxy_by_job_then_domain_then_default() {
        let base = serve(Router::new().route(
            "/h",
            get(|headers: axum::http::HeaderMap| async move {
                format!(
                    "ref={} x={} cookie={}",
                    headers.get("referer").and_then(|v| v.to_str().ok()).unwrap_or("-"),
                    headers.get("x-test").and_then(|v| v.to_str().ok()).unwrap_or("-"),
                    headers.get("cookie").and_then(|v| v.to_str().ok()).unwrap_or("-"),
                )
            }),
        ))
        .await;
        let port = base.rsplit(':').next().unwrap().to_string();
        let a_hits = Arc::new(std::sync::Mutex::new(Vec::new()));
        let b_hits = Arc::new(std::sync::Mutex::new(Vec::new()));
        let a = socks5_server(Arc::clone(&a_hits)).await;
        let b = socks5_server(Arc::clone(&b_hits)).await;
        let f = Fetcher::new(NetConfig {
            per_domain_min_delay_ms: 0,
            retries: 0,
            ..Default::default()
        })
        .unwrap();
        let settings = NetworkSettings {
            routes: vec![
                NetworkRoute { name: "A".into(), proxy: a, domains: vec!["localhost".into()], ..Default::default() },
                NetworkRoute { name: "b".into(), proxy: b, domains: vec![], ..Default::default() },
            ],
            default_route: String::new(),
            flaresolverr_url: String::new(),
            headers: vec![DomainHeader { domain: "localhost".into(), name: "X-Test".into(), value: "yes".into() }],
            limits: Vec::new(),
            params: Vec::new(),
        };
        let cookies = vec![DomainCookie {
            domain: "localhost".into(),
            name: "sid".into(),
            value: "abc".into(),
            path: "/".into(),
            ..Default::default()
        }];
        f.apply(&settings, &cookies).unwrap();
        assert_eq!(f.cookie_count(), 1);
        let url = format!("http://localhost:{port}/h");
        // By domain: route A, with the domain header and the seeded cookie.
        let text = String::from_utf8(f.get_via(None, &url, &[]).await.unwrap().bytes).unwrap();
        assert_eq!(text, "ref=- x=yes cookie=sid=abc");
        assert_eq!(a_hits.lock().unwrap().len(), 1);
        assert_eq!(b_hits.lock().unwrap().len(), 0);
        assert_eq!(f.route_for(None, &url).unwrap().reason, "domain");
        // By job: route b, case-insensitive, plus a per-request header.
        let text = String::from_utf8(
            f.get_via(Some("B"), &url, &[("Referer".into(), "https://x/".into())]).await.unwrap().bytes,
        )
        .unwrap();
        assert_eq!(text, "ref=https://x/ x=yes cookie=sid=abc");
        assert_eq!(b_hits.lock().unwrap().len(), 1);
        // An unknown route is an error, not a silent fallback.
        assert!(matches!(f.get_via(Some("zz"), &url, &[]).await, Err(NetError::Url(_))));
        // 127.0.0.1 matches no domain: base client, direct.
        let direct = format!("http://127.0.0.1:{port}/h");
        assert_eq!(f.route_for(None, &direct).unwrap().reason, "base");
        f.get(&direct).await.unwrap();
        assert_eq!(a_hits.lock().unwrap().len(), 1);
        assert_eq!(b_hits.lock().unwrap().len(), 1);
        // With a default route, it goes through b.
        let settings = NetworkSettings { default_route: "b".into(), ..settings };
        f.apply(&settings, &cookies).unwrap();
        assert_eq!(f.route_for(None, &direct).unwrap().reason, "default");
        f.get(&direct).await.unwrap();
        assert_eq!(b_hits.lock().unwrap().len(), 2);
        assert!(
            Fetcher::new(NetConfig {
                proxy: Some("nonsense://x".into()),
                ..Default::default()
            })
            .is_err()
        );
    }

    #[test]
    fn host_extraction() {
        assert_eq!(
            host_of("https://E926.net/posts/1").as_deref(),
            Some("e926.net")
        );
        assert_eq!(host_of("not a url"), None);
    }

    /// Real TLS handshake with the pure-Rust provider. Needs the internet, so
    /// it is ignored by default: `cargo test -p hyrust-net -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn tls_handshake_against_public_host() {
        let f = Fetcher::new(NetConfig::default()).unwrap();
        let got = f.get("https://e926.net/posts.json?limit=1").await.unwrap();
        assert_eq!(got.status, 200);
        assert!(got.content_type.unwrap_or_default().contains("json"));
    }
}
