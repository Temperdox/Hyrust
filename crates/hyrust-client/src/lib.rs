//! Blocking Rust client for the native API.
//!
//! Plain HTTP for now; terminate TLS at a reverse proxy if the daemon is
//! exposed beyond the LAN. Every method maps to one endpoint and returns the
//! shared wire types from `hyrust-api-types`.

use std::io::Write;
use std::time::Duration;

use hyrust_api_types::*;
use reqwest::blocking::{Client as Http, RequestBuilder};
use reqwest::header::AUTHORIZATION;
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error("api error {status}: {message}")]
    Api { status: u16, message: String },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("invalid server url {0:?}")]
    Url(String),
    #[error("no such file {0:?}")]
    NoSuchFile(String),
    #[error("HYRUST_TLS_FINGERPRINT must be 64 hex digits (a SHA-256), got {0:?}")]
    Fingerprint(String),
}

pub type Result<T> = std::result::Result<T, ClientError>;

#[derive(Clone)]
pub struct Client {
    base: String,
    key: Option<String>,
    http: Http,
    /// Sent as `Hyrust-Client`, so the daemon knows an agent from a person.
    agent: Option<String>,
}

impl Client {
    /// `server` is the daemon's root, e.g. `http://127.0.0.1:8787`. For a
    /// daemon with a self-signed certificate, set `HYRUST_TLS_FINGERPRINT`
    /// to the SHA-256 it logs at startup; see [`Client::with_fingerprint`].
    pub fn new(server: &str, key: Option<&str>) -> Result<Self> {
        let pin = std::env::var("HYRUST_TLS_FINGERPRINT").ok().filter(|f| !f.trim().is_empty());
        Self::with_fingerprint(server, key, pin.as_deref())
    }

    /// Like [`Client::new`], trusting exactly the server certificate whose
    /// SHA-256 is `fingerprint` (hex, colons and case ignored) instead of the
    /// usual certificate authorities. Host names are not checked: the
    /// fingerprint names the one certificate, wherever it is reached.
    pub fn with_fingerprint(server: &str, key: Option<&str>, fingerprint: Option<&str>) -> Result<Self> {
        let trimmed = server.trim().trim_end_matches('/');
        if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
            return Err(ClientError::Url(server.to_string()));
        }
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            // Another thread may win the race; either way a provider is set.
            let _ = rustls::crypto::CryptoProvider::install_default(rustls_rustcrypto::provider());
        }
        let mut builder = Http::builder().timeout(Duration::from_secs(600));
        if let Some(fp) = fingerprint {
            builder = builder.use_preconfigured_tls(pinned::config(fp)?);
        }
        let http = builder.build()?;
        Ok(Self {
            base: format!("{trimmed}/api/v1"),
            key: key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty()),
            http,
            agent: None,
        })
    }

    /// Name this client to the daemon (`hyrust-mcp/0.1.0`): tag edits from
    /// an MCP client are recorded as applied by an AI.
    pub fn with_agent(mut self, agent: &str) -> Self {
        self.agent = Some(agent.to_string());
        self
    }

    pub fn server(&self) -> &str {
        self.base.trim_end_matches("/api/v1")
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    fn auth(&self, rb: RequestBuilder) -> RequestBuilder {
        let rb = match &self.agent {
            Some(a) => rb.header("hyrust-client", a.as_str()),
            None => rb,
        };
        match &self.key {
            Some(k) => rb.header(AUTHORIZATION, format!("Bearer {k}")),
            None => rb,
        }
    }

    fn check(res: reqwest::blocking::Response) -> Result<reqwest::blocking::Response> {
        let status = res.status();
        if status.is_success() {
            return Ok(res);
        }
        let text = res.text().unwrap_or_default();
        let message = serde_json::from_str::<ErrorResponse>(&text)
            .map(|e| e.error)
            .unwrap_or(text);
        Err(ClientError::Api {
            status: status.as_u16(),
            message,
        })
    }

    fn get_json<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<T> {
        let res = self
            .auth(self.http.get(self.url(path)).query(query))
            .send()?;
        Ok(Self::check(res)?.json()?)
    }

    fn get_bytes(&self, path: &str) -> Result<Vec<u8>> {
        let res = self.auth(self.http.get(self.url(path))).send()?;
        Ok(Self::check(res)?.bytes()?.to_vec())
    }

    fn post_json<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        let res = self
            .auth(self.http.post(self.url(path)).json(body))
            .send()?;
        Ok(Self::check(res)?.json()?)
    }

    fn put_json<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        let res = self
            .auth(self.http.put(self.url(path)).json(body))
            .send()?;
        Ok(Self::check(res)?.json()?)
    }

    fn delete_json<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let res = self.auth(self.http.delete(self.url(path))).send()?;
        Ok(Self::check(res)?.json()?)
    }

    fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let res = self.auth(self.http.post(self.url(path))).send()?;
        Ok(Self::check(res)?.json()?)
    }

    // Pages

    /// Every page in tab order, without their file orders.
    pub fn pages(&self) -> Result<Vec<PageInfo>> {
        self.get_json("/pages", &[])
    }

    /// One page with its full order.
    pub fn page(&self, id: &str) -> Result<PageInfo> {
        self.get_json(&format!("/pages/{id}"), &[])
    }

    /// Create or replace a page. `client` names the writer in the change
    /// event so it can skip its own echo.
    pub fn put_page(&self, id: &str, body: &PageBody, client: Option<&str>) -> Result<PageInfo> {
        self.put_json(&format!("/pages/{id}{}", client_query(client)), body)
    }

    /// Move files next to `anchor` in the newest-first order by editing
    /// their import times.
    pub fn arrange(&self, ids: &[u32], anchor: u32, place: Place) -> Result<ArrangeResponse> {
        self.post_json(
            "/files/arrange",
            &ArrangeBody {
                ids: ids.to_vec(),
                anchor,
                place,
            },
        )
    }

    pub fn delete_page(&self, id: &str, client: Option<&str>) -> Result<DeletedResponse> {
        self.delete_json(&format!("/pages/{id}{}", client_query(client)))
    }

    /// A page's files in the page's order.
    pub fn page_files(&self, id: &str, offset: usize, limit: usize) -> Result<PageFilesResponse> {
        self.get_json(
            &format!("/pages/{id}/files"),
            &[("offset", offset.to_string()), ("limit", limit.to_string())],
        )
    }

    pub fn activity(&self, days: u32) -> Result<LibraryActivity> {
        self.get_json("/stats/activity", &[("days", days.to_string())])
    }

    // Basics

    pub fn version(&self) -> Result<VersionInfo> {
        self.get_json("/version", &[])
    }

    pub fn verify(&self) -> Result<VerifyResponse> {
        self.get_json("/verify", &[])
    }

    pub fn services(&self) -> Result<Vec<ServiceInfo>> {
        self.get_json("/services", &[])
    }

    pub fn stats(&self) -> Result<LibraryStats> {
        self.get_json("/stats", &[])
    }

    // Search and files

    pub fn search(&self, req: &SearchRequest) -> Result<SearchResponse> {
        self.post_json("/search", req)
    }

    /// Summaries for ids in the given order; unknown ids are dropped.
    pub fn summaries(&self, ids: &[u32]) -> Result<Vec<FileSummary>> {
        self.post_json("/files/summaries", &SummariesBody { ids: ids.to_vec() })
    }

    pub fn detail(&self, id: u32) -> Result<FileDetail> {
        self.get_json(&format!("/files/{id}"), &[])
    }

    pub fn detail_by_hash(&self, sha256: &str) -> Result<FileDetail> {
        self.get_json(&format!("/files/by-hash/{sha256}"), &[])
    }

    /// Turn a SHA256 or a numeric id into an id.
    pub fn resolve(&self, reference: &str) -> Result<u32> {
        let r = reference.trim();
        if r.len() == 64 {
            return Ok(self.detail_by_hash(r)?.summary.id);
        }
        r.parse::<u32>()
            .map_err(|_| ClientError::NoSuchFile(reference.to_string()))
    }

    pub fn resolve_all(&self, references: &[String]) -> Result<Vec<u32>> {
        references.iter().map(|r| self.resolve(r)).collect()
    }

    pub fn thumbnail(&self, id: u32) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/files/{id}/thumbnail"))
    }

    /// Stream the file's bytes into `out`. Returns the byte count.
    pub fn content(&self, id: u32, out: &mut dyn Write) -> Result<u64> {
        let res = self
            .auth(self.http.get(self.url(&format!("/files/{id}/content"))))
            .send()?;
        let mut res = Self::check(res)?;
        Ok(res.copy_to(out)?)
    }

    pub fn similar(&self, id: u32, distance: u32, limit: usize) -> Result<Vec<SimilarHit>> {
        self.get_json(
            &format!("/files/{id}/similar"),
            &[
                ("distance", distance.to_string()),
                ("limit", limit.to_string()),
            ],
        )
    }

    pub fn duplicates(&self, distance: u32, limit: usize) -> Result<DuplicatesResponse> {
        self.get_json(
            "/duplicates",
            &[
                ("distance", distance.to_string()),
                ("limit", limit.to_string()),
            ],
        )
    }

    pub fn edit_tags(&self, id: u32, body: &TagEditBody) -> Result<TagEditResponse> {
        self.post_json(&format!("/files/{id}/tags"), body)
    }

    fn ids_action(
        &self,
        path: &str,
        ids: &[u32],
        reason: Option<&str>,
    ) -> Result<AffectedResponse> {
        self.post_json(
            path,
            &IdsBody {
                ids: ids.to_vec(),
                reason: reason.map(str::to_string),
                confirm: false,
            },
        )
    }

    pub fn archive(&self, ids: &[u32]) -> Result<AffectedResponse> {
        self.ids_action("/files/archive", ids, None)
    }

    pub fn inbox(&self, ids: &[u32]) -> Result<AffectedResponse> {
        self.ids_action("/files/inbox", ids, None)
    }

    pub fn trash(&self, ids: &[u32], reason: Option<&str>) -> Result<AffectedResponse> {
        self.ids_action("/files/trash", ids, reason)
    }

    pub fn restore(&self, ids: &[u32]) -> Result<AffectedResponse> {
        self.ids_action("/files/restore", ids, None)
    }

    pub fn purge(&self, ids: &[u32]) -> Result<PurgeReport> {
        self.post_json(
            "/files/purge",
            &IdsBody {
                ids: ids.to_vec(),
                reason: None,
                confirm: true,
            },
        )
    }

    /// Remove files as if never imported; see `POST /files/discard`.
    pub fn network(&self) -> Result<NetworkInfo> {
        self.get_json("/network", &[])
    }

    pub fn set_network(&self, settings: &NetworkSettings) -> Result<NetworkSettings> {
        self.put_json("/network", settings)
    }

    pub fn put_cookies(&self, body: &CookiesBody) -> Result<Vec<DomainCookie>> {
        self.post_json("/network/cookies", body)
    }

    pub fn delete_cookies(&self, domain: &str, name: Option<&str>) -> Result<AffectedResponse> {
        // Domains and cookie names are plain ASCII tokens; no encoding needed.
        let mut path = format!("/network/cookies/{domain}");
        if let Some(n) = name {
            path.push_str(&format!("?name={n}"));
        }
        self.delete_json(&path)
    }

    pub fn test_route(&self, name: &str) -> Result<RouteTest> {
        self.post_json(&format!("/network/routes/{name}/test"), &serde_json::json!({}))
    }

    pub fn test_solver(&self) -> Result<SolverTest> {
        self.post_json("/network/solver/test", &serde_json::json!({}))
    }

    pub fn discard(&self, ids: &[u32]) -> Result<PurgeReport> {
        self.post_json(
            "/files/discard",
            &IdsBody {
                ids: ids.to_vec(),
                reason: None,
                confirm: true,
            },
        )
    }

    // Import

    pub fn import_paths(&self, body: &ImportBody) -> Result<ImportPathsResponse> {
        self.post_json("/import/paths", body)
    }

    pub fn upload(&self, bytes: Vec<u8>, opts: &UploadQuery) -> Result<UploadResponse> {
        let mut query: Vec<(&str, String)> =
            opts.tags.iter().map(|t| ("tags", t.clone())).collect();
        if let Some(s) = &opts.tag_service {
            query.push(("tag_service", s.clone()));
        }
        if opts.archived {
            query.push(("archived", "true".into()));
        }
        if opts.allow_deleted {
            query.push(("allow_deleted", "true".into()));
        }
        let res = self
            .auth(
                self.http
                    .post(self.url("/import/upload"))
                    .query(&query)
                    .body(bytes),
            )
            .send()?;
        Ok(Self::check(res)?.json()?)
    }

    // Tags

    pub fn autocomplete(
        &self,
        prefix: &str,
        service: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AutocompleteHit>> {
        let mut query = vec![("prefix", prefix.to_string()), ("limit", limit.to_string())];
        if let Some(s) = service {
            query.push(("service", s.to_string()));
        }
        self.get_json("/tags/autocomplete", &query)
    }

    // Administration

    pub fn access_keys(&self) -> Result<Vec<AccessKeyInfo>> {
        self.get_json("/access-keys", &[])
    }

    pub fn create_key(&self, body: &CreateKeyBody) -> Result<CreateKeyResponse> {
        self.post_json("/access-keys", body)
    }

    pub fn revoke_key(&self, key_or_prefix: &str) -> Result<RevokeResponse> {
        let res = self
            .auth(
                self.http
                    .delete(self.url(&format!("/access-keys/{key_or_prefix}"))),
            )
            .send()?;
        Ok(Self::check(res)?.json()?)
    }

    pub fn rebuild_index(&self) -> Result<RebuildResponse> {
        self.post_empty("/rebuild-index")
    }

    /// Tags over a set of files with per-file counts.
    pub fn tags_summary(&self, body: &TagsSummaryBody) -> Result<Vec<TagCount>> {
        self.post_json("/files/tags-summary", body)
    }

    /// One tag edit over many files.
    pub fn edit_tags_many(&self, body: &TagsBatchBody) -> Result<TagEditResponse> {
        self.post_json("/files/tags", body)
    }

    /// The tagging rules that hold this key.
    pub fn my_tagging_rules(&self) -> Result<hyrust_api_types::TaggingRules> {
        self.get_json("/tagging-rules/mine", &[])
    }

    // Background jobs

    pub fn jobs(&self) -> Result<Vec<JobInfo>> {
        self.get_json("/jobs", &[])
    }

    /// Raise a notice in every open app (needs the manage popups permission).
    pub fn notify(&self, body: &hyrust_api_types::NoticeBody) -> Result<hyrust_api_types::NoticeInfo> {
        self.post_json("/notices", body)
    }

    /// Every kept notice, newest first.
    pub fn notices(&self) -> Result<Vec<hyrust_api_types::NoticeInfo>> {
        self.get_json("/notices", &[])
    }

    pub fn mark_notices_read(&self, ids: &[u64], all: bool) -> Result<AffectedResponse> {
        self.post_json("/notices/read", &hyrust_api_types::NoticesReadBody { ids: ids.to_vec(), all })
    }

    pub fn delete_notice(&self, id: u64) -> Result<DeletedResponse> {
        self.delete_json(&format!("/notices/{id}"))
    }

    pub fn create_job(&self, body: &CreateJobBody) -> Result<JobInfo> {
        self.post_json("/jobs", body)
    }

    pub fn job(&self, id: u64) -> Result<JobInfo> {
        self.get_json(&format!("/jobs/{id}"), &[])
    }

    pub fn job_items(
        &self,
        id: u64,
        offset: u32,
        limit: usize,
        status: Option<&str>,
    ) -> Result<JobItemsResponse> {
        let mut q = vec![("offset", offset.to_string()), ("limit", limit.to_string())];
        if let Some(s) = status {
            q.push(("status", s.to_string()));
        }
        self.get_json(&format!("/jobs/{id}/items"), &q)
    }

    pub fn job_log(&self, id: u64, after: u32, limit: usize) -> Result<Vec<JobLogLineInfo>> {
        self.get_json(
            &format!("/jobs/{id}/log"),
            &[("after", after.to_string()), ("limit", limit.to_string())],
        )
    }

    /// `action` is `pause`, `resume` or `cancel`.
    pub fn job_action(&self, id: u64, action: &str) -> Result<JobInfo> {
        self.post_empty(&format!("/jobs/{id}/{action}"))
    }

    pub fn delete_job(&self, id: u64) -> Result<DeletedResponse> {
        self.delete_json(&format!("/jobs/{id}"))
    }

    // Downloader definitions

    pub fn downloaders(&self) -> Result<DownloadersInfo> {
        self.get_json("/downloaders", &[])
    }

    // Subscriptions

    pub fn subscriptions(&self) -> Result<Vec<SubscriptionInfo>> {
        self.get_json("/subscriptions", &[])
    }

    pub fn create_subscription(&self, body: &SubscriptionBody) -> Result<SubscriptionInfo> {
        self.post_json("/subscriptions", body)
    }

    pub fn update_subscription(
        &self,
        id: u64,
        body: &SubscriptionBody,
    ) -> Result<SubscriptionInfo> {
        let res = self
            .auth(
                self.http
                    .put(self.url(&format!("/subscriptions/{id}")))
                    .json(body),
            )
            .send()?;
        Ok(Self::check(res)?.json()?)
    }

    pub fn subscription(&self, id: u64) -> Result<SubscriptionInfo> {
        self.get_json(&format!("/subscriptions/{id}"), &[])
    }

    pub fn delete_subscription(&self, id: u64) -> Result<DeletedResponse> {
        self.delete_json(&format!("/subscriptions/{id}"))
    }

    /// `action` is `run`, `pause` or `resume`.
    pub fn subscription_action(&self, id: u64, action: &str) -> Result<SubscriptionInfo> {
        self.post_empty(&format!("/subscriptions/{id}/{action}"))
    }

    pub fn import_downloaders(&self, json: &str) -> Result<ImportDownloadersResponse> {
        self.post_json(
            "/downloaders/import",
            &ImportDownloadersBody {
                json: json.to_string(),
            },
        )
    }
}

fn client_query(client: Option<&str>) -> String {
    match client {
        Some(c) => format!(
            "?client={}",
            c.chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect::<String>()
        ),
        None => String::new(),
    }
}

/// Trusting one certificate by its fingerprint, for daemons with a
/// self-signed certificate.
mod pinned {
    use std::sync::Arc;

    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::crypto::CryptoProvider;
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::{DigitallySignedStruct, SignatureScheme};
    use sha2::{Digest, Sha256};

    use crate::{ClientError, Result};

    pub fn parse(fp: &str) -> Result<[u8; 32]> {
        let hex: String = fp.chars().filter(|c| *c != ':' && !c.is_whitespace()).collect();
        let bytes: Option<Vec<u8>> = (hex.len() == 64)
            .then(|| {
                hex.as_bytes()
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&[h, l]| Some(((h as char).to_digit(16)? * 16 + (l as char).to_digit(16)?) as u8))
                    .collect()
            })
            .flatten();
        bytes
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .ok_or_else(|| ClientError::Fingerprint(fp.to_string()))
    }

    pub fn config(fp: &str) -> Result<rustls::ClientConfig> {
        let provider = Arc::new(rustls_rustcrypto::provider());
        let verifier = Arc::new(Pinned {
            sha256: parse(fp)?,
            provider: Arc::clone(&provider),
        });
        Ok(rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| ClientError::Fingerprint(e.to_string()))?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth())
    }

    /// Accepts the one certificate whose SHA-256 matches, and checks that the
    /// server holds its key (the handshake signatures) like any other.
    #[derive(Debug)]
    struct Pinned {
        sha256: [u8; 32],
        provider: Arc<CryptoProvider>,
    }

    impl ServerCertVerifier for Pinned {
        fn verify_server_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _server_name: &ServerName<'_>,
            _ocsp: &[u8],
            _now: UnixTime,
        ) -> std::result::Result<ServerCertVerified, rustls::Error> {
            if Sha256::digest(end_entity.as_ref()).as_slice() == self.sha256 {
                Ok(ServerCertVerified::assertion())
            } else {
                Err(rustls::Error::InvalidCertificate(
                    rustls::CertificateError::ApplicationVerificationFailure,
                ))
            }
        }

        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.provider.signature_verification_algorithms.supported_schemes()
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn fingerprints_parse_with_or_without_colons() {
            let hex = "ab".repeat(32);
            assert_eq!(super::parse(&hex).unwrap(), [0xab; 32]);
            let colons = vec!["AB"; 32].join(":");
            assert_eq!(super::parse(&colons).unwrap(), [0xab; 32]);
            assert!(super::parse("abcd").is_err());
            assert!(super::parse(&"zz".repeat(32)).is_err());
        }
    }
}
