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

pub mod booru;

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

#[derive(serde::Deserialize)]
struct IdsAnswer {
    ids: Vec<u64>,
}

#[derive(serde::Deserialize)]
struct ResumedAnswer {
    resumed: u64,
}

/// One thing read from the server's event stream ([`Client::events`]).
#[derive(Clone, Debug)]
pub enum ServerEvent {
    /// The stream is open.
    Hello,
    /// A keep-alive: nothing happened, the line is still open.
    Alive,
    /// The reader fell behind, or the stream was opened again: what is
    /// shown should be asked for again.
    Resync,
    Change(Box<LibraryEvent>),
}

/// Who a credential is, as `/auth/me` answers.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Me {
    /// `session` (an account), `key`, `guest`, or `local` (a daemon on this
    /// computer that asks for no sign-in).
    pub kind: String,
    pub name: String,
    pub role: String,
    #[serde(default)]
    pub permissions: Vec<String>,
}

#[derive(Clone)]
pub struct Client {
    /// Shared by the client's clones: [`Client::switch_to`] moves them all.
    base: std::sync::Arc<std::sync::RwLock<String>>,
    key: Option<String>,
    http: Http,
    /// Sent as `Hyrust-Client`, so the daemon knows an agent from a person.
    agent: Option<String>,
    /// How long each request may take, if less than the usual ten minutes.
    within: Option<Duration>,
}

/// Certificates trusted by their fingerprint, by the server they are for
/// (`trust`): what a program hosting its own HTTPS server with a
/// self-signed certificate tells every client it makes after.
static TRUSTED: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// `scheme://host:port` of an address, lower case, the port written out.
fn origin(server: &str) -> String {
    let s = server.trim().to_ascii_lowercase();
    let (scheme, rest) = s.split_once("://").unwrap_or(("http", s.as_str()));
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // a port is after the last colon, unless that colon is inside [ipv6]
    let has_port = host.rsplit_once(':').is_some_and(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && !host.ends_with(']'));
    if has_port {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}:{}", if scheme == "https" { 443 } else { 80 })
    }
}

/// Trust the certificate whose SHA-256 is `fingerprint` for `server` (its
/// scheme, host and port), in every [`Client::new`] from now on; a new
/// fingerprint for the same server replaces the old. `None` forgets it.
pub fn trust(server: &str, fingerprint: Option<&str>) {
    let at = origin(server);
    let mut list = TRUSTED.lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|(o, _)| *o != at);
    if let Some(fp) = fingerprint.map(str::trim).filter(|f| !f.is_empty()) {
        list.push((at, fp.to_string()));
    }
}

fn trusted(server: &str) -> Option<String> {
    let at = origin(server);
    TRUSTED.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(o, _)| *o == at).map(|(_, f)| f.clone())
}

/// A path segment with everything but unreserved characters escaped.
fn segment(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

impl Client {
    /// `server` is the daemon's root, e.g. `http://127.0.0.1:8787`. For a
    /// daemon with a self-signed certificate: one [`trust`]ed for this
    /// server, else `HYRUST_TLS_FINGERPRINT` (the SHA-256 it logs at
    /// startup); see [`Client::with_fingerprint`].
    pub fn new(server: &str, key: Option<&str>) -> Result<Self> {
        let pin = trusted(server).or_else(|| std::env::var("HYRUST_TLS_FINGERPRINT").ok().filter(|f| !f.trim().is_empty()));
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
            base: std::sync::Arc::new(std::sync::RwLock::new(format!("{trimmed}/api/v1"))),
            key: key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty()),
            http,
            agent: None,
            within: None,
        })
    }

    /// Name this client to the daemon (`hyrust-mcp/0.1.0`): tag edits from
    /// an MCP client are recorded as applied by an AI.
    pub fn with_agent(mut self, agent: &str) -> Self {
        self.agent = Some(agent.to_string());
        self
    }

    /// The file's bytes from `start` to its end, to be read as they
    /// arrive (a range request): what a player reads a file through
    /// without fetching the whole of it first.
    pub fn content_from(&self, id: u32, start: u64) -> Result<Box<dyn std::io::Read + Send>> {
        self.bytes_from(&format!("/files/{id}/content"), start)
    }

    /// The bytes at `path` from `start` on, as they come (a range request;
    /// a server that ignores ranges is read past the start).
    pub fn bytes_from(&self, path: &str, start: u64) -> Result<Box<dyn std::io::Read + Send>> {
        let res = self
            .auth(self.http.get(self.url(path)).header(reqwest::header::RANGE, format!("bytes={start}-")))
            .send()?;
        let whole = res.status() == reqwest::StatusCode::OK;
        let mut res = Self::check(res)?;
        if whole && start > 0 {
            // a server that does not do ranges sent it all: read past what was not asked for
            std::io::copy(&mut std::io::Read::take(&mut res, start), &mut std::io::sink())?;
        }
        Ok(Box::new(res))
    }

    pub fn server(&self) -> String {
        self.base().trim_end_matches("/api/v1").to_string()
    }

    fn base(&self) -> String {
        self.base.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn set_base(&self, base: String) {
        *self.base.write().unwrap_or_else(|p| p.into_inner()) = base;
    }

    /// Send this client's requests, and every clone's, to `server` from
    /// now on: the same server at another address (its home network one,
    /// the usual one having stopped answering, and back).
    pub fn switch_to(&self, server: &str) -> Result<()> {
        let trimmed = server.trim().trim_end_matches('/');
        if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
            return Err(ClientError::Url(server.to_string()));
        }
        self.set_base(format!("{trimmed}/api/v1"));
        Ok(())
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base(), path)
    }

    /// The same client, its requests given up after `d`: for a press the
    /// person waits on, which should fail and say so rather than hang
    /// (a connection a server restart left dead once kept a delete
    /// waiting, unseen, for the full ten minutes).
    pub fn within(&self, d: Duration) -> Self {
        Self { within: Some(d), ..self.clone() }
    }

    fn auth(&self, rb: RequestBuilder) -> RequestBuilder {
        let rb = match self.within {
            Some(d) => rb.timeout(d),
            None => rb,
        };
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

    // Vellum, the stories app

    pub fn stories(&self, search: &hyrust_api_types::StorySearch) -> Result<hyrust_api_types::StoryList> {
        self.post_json("/vellum/search", search)
    }

    /// A story to read, with its reader look laid together.
    pub fn story(&self, id: u64) -> Result<hyrust_api_types::StoryToRead> {
        self.get_json(&format!("/vellum/stories/{id}"), &[])
    }

    pub fn chapter_text(&self, story: u64, chapter: u64) -> Result<hyrust_api_types::ChapterText> {
        self.get_json(&format!("/vellum/stories/{story}/chapters/{chapter}"), &[])
    }

    pub fn similar_stories(&self, id: u64, limit: usize) -> Result<Vec<hyrust_api_types::StoryCard>> {
        self.get_json(&format!("/vellum/stories/{id}/similar"), &[("limit", limit.to_string())])
    }

    pub fn edit_story(&self, id: u64, body: &hyrust_api_types::StoryBody, client: Option<&str>) -> Result<hyrust_api_types::Story> {
        let res = self.auth(self.http.patch(self.url(&format!("/vellum/stories/{id}{}", client_query(client)))).json(body)).send()?;
        Ok(Self::check(res)?.json()?)
    }

    pub fn delete_story(&self, id: u64) -> Result<DeletedResponse> {
        self.delete_json(&format!("/vellum/stories/{id}"))
    }

    pub fn delete_story_chapter(&self, story: u64, chapter: u64) -> Result<hyrust_api_types::Story> {
        self.delete_json(&format!("/vellum/stories/{story}/chapters/{chapter}"))
    }

    pub fn merge_stories(&self, into: u64, from: u64) -> Result<hyrust_api_types::Story> {
        self.post_json("/vellum/merge", &hyrust_api_types::StoryMergeBody { into, from })
    }

    /// A series' stories in this order (ones not named after).
    pub fn order_series(&self, series: &str, order: &[u64]) -> Result<serde_json::Value> {
        self.post_json("/vellum/series/order", &serde_json::json!({ "series": series, "order": order }))
    }

    pub fn story_tags(&self, like: &str, limit: usize) -> Result<Vec<hyrust_api_types::GameTag>> {
        self.get_json("/vellum/tags", &[("like", like.to_string()), ("limit", limit.to_string())])
    }

    /// A tag renamed on every story (onto one that exists: merged); how many changed.
    pub fn rename_story_tag(&self, from: &str, to: &str) -> Result<serde_json::Value> {
        self.post_json("/vellum/tags/rename", &hyrust_api_types::StoryTagRename { from: from.to_string(), to: to.to_string() })
    }

    pub fn remove_story_tag(&self, tag: &str) -> Result<serde_json::Value> {
        self.post_json("/vellum/tags/remove", &serde_json::json!({ "tag": tag }))
    }

    pub fn story_authors(&self) -> Result<Vec<hyrust_api_types::StoryAuthor>> {
        self.get_json("/vellum/authors", &[])
    }

    pub fn author_avatar(&self, name: &str) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/vellum/authors/{}/avatar", segment(name)))
    }

    pub fn reader_look(&self) -> Result<hyrust_api_types::ReaderLook> {
        self.get_json("/vellum/look", &[])
    }

    pub fn set_reader_look(&self, look: &hyrust_api_types::ReaderLook) -> Result<hyrust_api_types::ReaderLook> {
        self.put_json("/vellum/look", look)
    }

    pub fn set_author_look(&self, author: &str, look: &hyrust_api_types::ReaderLook) -> Result<hyrust_api_types::ReaderLook> {
        self.put_json(&format!("/vellum/authors/{}/look", segment(author)), look)
    }

    pub fn clear_reader_looks(&self) -> Result<serde_json::Value> {
        self.post_json("/vellum/looks/clear", &serde_json::json!({}))
    }

    /// A story's chapters all replaced by a file's text.
    pub fn story_file(&self, id: u64, bytes: &[u8], mime: &str, name: &str) -> Result<hyrust_api_types::Story> {
        let b64 = base64_of(bytes);
        self.put_json(&format!("/vellum/stories/{id}/file"), &serde_json::json!({ "file_b64": b64, "file_mime": mime, "file_name": name }))
    }

    pub fn import_vellum(&self, body: &hyrust_api_types::VellumImportBody) -> Result<hyrust_api_types::VellumImport> {
        self.post_json("/vellum/import", body)
    }

    // Nexus, the game library

    pub fn games(&self, search: &hyrust_api_types::GameSearch) -> Result<hyrust_api_types::GameList> {
        self.post_json("/nexus/search", search)
    }

    pub fn game(&self, id: u64) -> Result<hyrust_api_types::Game> {
        self.get_json(&format!("/nexus/games/{id}"), &[])
    }

    /// Where a game's files are in the game library, and whether they are there.
    pub fn game_place(&self, id: u64) -> Result<hyrust_api_types::GameFolder> {
        self.get_json(&format!("/nexus/games/{id}/place"), &[])
    }

    pub fn add_game(&self, body: &hyrust_api_types::GameBody) -> Result<hyrust_api_types::Game> {
        self.post_json("/nexus/games", body)
    }

    pub fn edit_game(&self, id: u64, body: &hyrust_api_types::GameBody, client: Option<&str>) -> Result<hyrust_api_types::Game> {
        let res = self.auth(self.http.patch(self.url(&format!("/nexus/games/{id}{}", client_query(client)))).json(body)).send()?;
        Ok(Self::check(res)?.json()?)
    }

    pub fn delete_game(&self, id: u64, bad: bool) -> Result<DeletedResponse> {
        self.delete_json(&format!("/nexus/games/{id}{}", if bad { "?bad=true" } else { "" }))
    }

    /// Mark a deleted game as bad (it is then not added again), or not.
    pub fn mark_deleted_game(&self, id: u64, bad: bool) -> Result<DeletedResponse> {
        self.put_json(&format!("/nexus/deleted/{id}"), &hyrust_api_types::DeletedGameBody { bad })
    }

    /// The games deleted from Nexus, as remembered, the last deleted first.
    pub fn deleted_games(&self) -> Result<Vec<hyrust_api_types::DeletedGame>> {
        self.get_json("/nexus/deleted", &[])
    }

    /// Forget that a game was deleted (by the id it had).
    pub fn forget_deleted_game(&self, id: u64) -> Result<DeletedResponse> {
        self.delete_json(&format!("/nexus/deleted/{id}"))
    }

    /// A new cover for a game, from a picture's bytes.
    pub fn set_game_cover(&self, id: u64, bytes: Vec<u8>) -> Result<hyrust_api_types::Game> {
        let res = self.auth(self.http.put(self.url(&format!("/nexus/games/{id}/cover"))).body(bytes)).send()?;
        Ok(Self::check(res)?.json()?)
    }

    /// A new banner (the wide picture across the top of its page) for a
    /// game, from a picture's bytes.
    pub fn set_game_banner(&self, id: u64, bytes: Vec<u8>) -> Result<hyrust_api_types::Game> {
        let res = self.auth(self.http.put(self.url(&format!("/nexus/games/{id}/banner"))).body(bytes)).send()?;
        Ok(Self::check(res)?.json()?)
    }

    /// A game added from its page's address, and its page read.
    pub fn add_game_from_url(&self, url: &str, again: bool) -> Result<hyrust_api_types::GameFromUrl> {
        self.post_json("/nexus/games/from-url", &hyrust_api_types::GameFromUrlBody { url: url.to_string(), again })
    }

    /// Every picture kept for a game, newest first, by name.
    pub fn game_pictures(&self, id: u64) -> Result<Vec<String>> {
        self.get_json(&format!("/nexus/games/{id}/pictures"), &[])
    }

    /// A game's cover or banner set from a kept picture or a web address.
    pub fn set_game_picture_from(&self, id: u64, body: &hyrust_api_types::GamePictureBody) -> Result<hyrust_api_types::Game> {
        self.post_json(&format!("/nexus/games/{id}/picture"), body)
    }

    /// A picture added to a game's gallery.
    pub fn add_game_screenshot(&self, id: u64, bytes: Vec<u8>) -> Result<hyrust_api_types::Game> {
        let res = self.auth(self.http.put(self.url(&format!("/nexus/games/{id}/screenshots"))).body(bytes)).send()?;
        Ok(Self::check(res)?.json()?)
    }

    /// A picture taken out of a game's gallery.
    pub fn remove_game_screenshot(&self, id: u64, name: &str) -> Result<hyrust_api_types::Game> {
        let res = self.auth(self.http.delete(self.url(&format!("/nexus/games/{id}/screenshots/{}", segment(name))))).send()?;
        Ok(Self::check(res)?.json()?)
    }

    /// Tags on games, most used first, narrowed to those like `like`.
    /// Nexus's collections and how many games each has.
    pub fn game_collections(&self) -> Result<Vec<hyrust_api_types::GameCollection>> {
        self.get_json("/nexus/collections", &[])
    }

    /// Make a collection with no game in it yet; answers with them all.
    pub fn create_game_collection(&self, name: &str) -> Result<Vec<hyrust_api_types::GameCollection>> {
        self.post_json("/nexus/collections", &hyrust_api_types::GameCollectionBody { name: name.to_string() })
    }

    /// Delete a collection (its games stay); answers with those left.
    pub fn delete_game_collection(&self, name: &str) -> Result<Vec<hyrust_api_types::GameCollection>> {
        self.post_json("/nexus/collections/remove", &hyrust_api_types::GameCollectionBody { name: name.to_string() })
    }

    /// Put games in a collection, or take them out; answers with them all.
    pub fn collect_games(&self, name: &str, ids: &[u64], add: bool) -> Result<Vec<hyrust_api_types::GameCollection>> {
        self.post_json("/nexus/collections/games", &hyrust_api_types::GameCollectionGames { name: name.to_string(), ids: ids.to_vec(), add })
    }

    pub fn game_tags(&self, like: &str, limit: usize) -> Result<Vec<hyrust_api_types::GameTag>> {
        self.get_json("/nexus/tags", &[("like", like.to_string()), ("limit", limit.to_string())])
    }

    /// A cover or screenshot Nexus keeps, by its name.
    pub fn game_image(&self, name: &str) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/nexus/images/{name}"))
    }

    /// Who, on the booru, sees the game library and which marks.
    pub fn nexus_sharing(&self) -> Result<hyrust_api_types::NexusSharing> {
        self.get_json("/nexus/sharing", &[])
    }

    pub fn set_nexus_sharing(&self, body: &hyrust_api_types::NexusSharing) -> Result<hyrust_api_types::NexusSharing> {
        self.put_json("/nexus/sharing", body)
    }

    /// Approved accounts whose name has `like` in it, to name in the
    /// sharing lists.
    pub fn nexus_people(&self, like: &str) -> Result<Vec<hyrust_api_types::Person>> {
        self.get_json("/nexus/people", &[("like", like.to_string())])
    }

    /// Which of these source pages a game here has already.
    pub fn games_having(&self, urls: &[String]) -> Result<Vec<String>> {
        self.post_json("/nexus/games/have", &urls)
    }

    /// Keep a game from someone else's library in this one.
    pub fn take_game(&self, game: &hyrust_api_types::SharedGame) -> Result<hyrust_api_types::TakenGame> {
        self.post_json("/nexus/games/take", game)
    }

    pub fn import_gamevault(&self, body: &hyrust_api_types::GameVaultImportBody) -> Result<hyrust_api_types::GameVaultImport> {
        self.post_json("/nexus/import/gamevault", body)
    }

    pub fn nexus_settings(&self) -> Result<hyrust_api_types::NexusSettings> {
        self.get_json("/nexus/settings", &[])
    }

    pub fn set_nexus_settings(&self, body: &hyrust_api_types::NexusSettings) -> Result<hyrust_api_types::NexusSettings> {
        self.put_json("/nexus/settings", body)
    }

    /// Read these games' sites for new releases (every game with a site
    /// when empty).
    pub fn nexus_check(&self, games: Vec<u64>) -> Result<hyrust_api_types::NexusTask> {
        self.post_json("/nexus/check", &hyrust_api_types::NexusCheckBody { games, refetch: false })
    }

    /// Re-read these games' source pages and refresh metadata, cover, banner,
    /// and screenshots.
    pub fn nexus_refetch(&self, games: Vec<u64>) -> Result<hyrust_api_types::NexusTask> {
        self.post_json("/nexus/check", &hyrust_api_types::NexusCheckBody { games, refetch: true })
    }

    pub fn nexus_tasks(&self) -> Result<hyrust_api_types::NexusTasks> {
        self.get_json("/nexus/tasks", &[])
    }

    /// `pause`, `resume`, `cancel` or `first`.
    pub fn nexus_task(&self, id: u64, what: &str) -> Result<Option<hyrust_api_types::NexusTask>> {
        self.post_empty(&format!("/nexus/tasks/{id}/{}", segment(what)))
    }

    pub fn remove_nexus_task(&self, id: u64) -> Result<DeletedResponse> {
        self.delete_json(&format!("/nexus/tasks/{id}"))
    }

    /// Fetch one of a release's links to the NAS.
    pub fn nexus_download(&self, game: u64, version: &str, url: &str) -> Result<hyrust_api_types::NexusTask> {
        self.post_json(&format!("/nexus/games/{game}/download"), &hyrust_api_types::NexusDownloadBody { version: version.to_string(), url: url.to_string() })
    }

    /// One of a game's archives, from `start` on, as it comes.
    pub fn game_archive_from(&self, game: u64, name: &str, start: u64) -> Result<Box<dyn std::io::Read + Send>> {
        self.long().bytes_from(&format!("/nexus/games/{game}/archives/{}", segment(name)), start)
    }

    /// Give the server a file as one of the game's archives: `kind` is
    /// `release`, `saves` or `your-copy`. Streamed from `body` (`len` bytes).
    #[allow(clippy::too_many_arguments)]
    pub fn put_game_archive(&self, game: u64, name: &str, version: &str, kind: &str, from: &str, body: impl std::io::Read + Send + 'static, len: u64) -> Result<hyrust_api_types::Game> {
        let req = self
            .http
            .put(self.url(&format!("/nexus/games/{game}/archives")))
            .query(&[("name", name), ("version", version), ("kind", kind), ("from", from)])
            .body(reqwest::blocking::Body::sized(body, len));
        let res = self.long().auth(req).send()?;
        Ok(Self::check(res)?.json()?)
    }

    pub fn delete_game_archive(&self, game: u64, name: &str) -> Result<hyrust_api_types::Game> {
        self.delete_json(&format!("/nexus/games/{game}/archives/{}", segment(name)))
    }

    /// Where the game is installed on this PC (`None`: uninstalled).
    pub fn set_game_install(&self, game: u64, body: &hyrust_api_types::GameInstallBody) -> Result<hyrust_api_types::Game> {
        self.put_json(&format!("/nexus/games/{game}/install"), body)
    }

    pub fn game_played(&self, game: u64, seconds: u64) -> Result<hyrust_api_types::Game> {
        self.post_json(&format!("/nexus/games/{game}/played"), &hyrust_api_types::GamePlayedBody { seconds })
    }

    /// The game's folder in the game library on the server, file by file.
    pub fn game_folder(&self, game: u64) -> Result<Vec<hyrust_api_types::GameFolderFile>> {
        self.get_json(&format!("/nexus/games/{game}/folder"), &[])
    }

    /// One file of that folder (its path as the list gave it), from `start` on.
    pub fn game_folder_file_from(&self, game: u64, path: &str, start: u64) -> Result<Box<dyn std::io::Read + Send>> {
        let rel: Vec<String> = path.split('/').map(segment).collect();
        self.long().bytes_from(&format!("/nexus/games/{game}/folder/{}", rel.join("/")), start)
    }

    /// Upload a framed multi-file bundle (`HYRF01\0\0`) directly into the game's NAS library folder.
    pub fn put_game_folder(&self, game: u64, version: &str, replace: bool, body: impl std::io::Read + Send + 'static, len: u64) -> Result<hyrust_api_types::Game> {
        let rep = if replace { "true" } else { "false" };
        let req = self
            .http
            .put(self.url(&format!("/nexus/games/{game}/folder")))
            .query(&[("version", version), ("replace", rep)])
            .body(reqwest::blocking::Body::sized(body, len));
        let res = self.long().auth(req).send()?;
        Ok(Self::check(res)?.json()?)
    }

    /// The same client for a transfer of many gigabytes: a day before it is
    /// given up, not the usual ten minutes.
    fn long(&self) -> Self {
        self.within(Duration::from_secs(24 * 3600))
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

    // Accounts

    /// Sign in to an account; gives the session token, which is the
    /// credential to make the next client with.
    pub fn login(&self, name: &str, password: &str) -> Result<String> {
        #[derive(serde::Deserialize)]
        struct Reply {
            token: String,
        }
        let body = serde_json::json!({ "name": name, "password": password });
        Ok(self.post_json::<_, Reply>("/auth/login", &body)?.token)
    }

    /// [`Self::login`], telling the server what is signing in ("Hyrust app
    /// on the study computer"), for the account's list of devices.
    pub fn login_from(&self, name: &str, password: &str, device: &str) -> Result<String> {
        #[derive(serde::Deserialize)]
        struct Reply {
            token: String,
        }
        let body = serde_json::json!({ "name": name, "password": password, "device": device });
        Ok(self.post_json::<_, Reply>("/auth/login", &body)?.token)
    }

    /// A forgotten password: the account's name and its recovery code set
    /// a new one. Gives the recovery code that replaces the one used.
    /// Make an account (`/auth/signup`), with an invite code if one is
    /// given. True when it waits for a moderator's approval.
    pub fn sign_up(&self, name: &str, password: &str, invite: Option<&str>) -> Result<bool> {
        #[derive(serde::Deserialize)]
        struct Reply {
            #[serde(default)]
            pending: bool,
        }
        let body = serde_json::json!({ "name": name, "password": password, "invite": invite });
        Ok(self.post_json::<_, Reply>("/auth/signup", &body)?.pending)
    }

    pub fn recover(&self, name: &str, code: &str, password: &str) -> Result<String> {
        #[derive(serde::Deserialize)]
        struct Reply {
            recovery_code: String,
        }
        let body = serde_json::json!({ "name": name, "code": code, "password": password });
        Ok(self.post_json::<_, Reply>("/auth/recover", &body)?.recovery_code)
    }

    /// A new recovery code for the signed-in account (its password is
    /// asked for again). It replaces the last and is given this once.
    pub fn new_recovery_code(&self, password: &str) -> Result<String> {
        #[derive(serde::Deserialize)]
        struct Reply {
            recovery_code: String,
        }
        Ok(self.post_json::<_, Reply>("/auth/recovery-code", &serde_json::json!({ "password": password }))?.recovery_code)
    }

    /// Change the signed-in account's password. Every other session of
    /// the account ends; this one stays.
    pub fn change_password(&self, old: &str, new: &str) -> Result<()> {
        let res = self.auth(self.http.post(self.url("/auth/password")).json(&serde_json::json!({ "old": old, "new": new }))).send()?;
        Self::check(res).map(|_| ())
    }

    /// Where the signed-in account is signed in.
    pub fn sessions(&self) -> Result<Vec<hyrust_api_types::SessionInfo>> {
        self.get_json("/auth/sessions", &[])
    }

    /// Sign one of the account's devices out, by the id its list gives.
    pub fn end_session(&self, id: &str) -> Result<()> {
        let res = self.auth(self.http.delete(self.url(&format!("/auth/sessions/{id}")))).send()?;
        Self::check(res).map(|_| ())
    }

    /// Sign the account out everywhere but here. Gives how many ended.
    pub fn end_other_sessions(&self) -> Result<u64> {
        #[derive(serde::Deserialize)]
        struct Reply {
            ended: u64,
        }
        Ok(self.post_empty::<Reply>("/auth/sessions/end-others")?.ended)
    }

    /// End this client's session on the server. An access key stays valid.
    pub fn logout(&self) -> Result<()> {
        let res = self.auth(self.http.post(self.url("/auth/logout"))).send()?;
        Self::check(res).map(|_| ())
    }

    pub fn me(&self) -> Result<Me> {
        self.get_json("/auth/me", &[])
    }

    // Accounts: who signs in, who is kept out, and the codes that let people in

    /// A request that answers nothing worth reading.
    fn done(&self, request: RequestBuilder) -> Result<()> {
        Self::check(self.auth(request).send()?).map(|_| ())
    }

    /// How signing in works here, as `/auth/config` answers (`has_owner`
    /// among it).
    pub fn auth_config(&self) -> Result<serde_json::Value> {
        self.get_json("/auth/config", &[])
    }

    /// Make an account that owns a library which has no owner yet.
    pub fn claim_owner(&self, name: &str, password: &str) -> Result<()> {
        self.done(self.http.post(self.url("/auth/claim-owner")).json(&serde_json::json!({ "name": name, "password": password })))
    }

    pub fn account_settings(&self) -> Result<AccountSettings> {
        self.get_json("/accounts/settings", &[])
    }

    pub fn set_account_settings(&self, body: &AccountSettings) -> Result<AccountSettings> {
        self.put_json("/accounts/settings", body)
    }

    pub fn users(&self) -> Result<Vec<UserInfo>> {
        self.get_json("/users", &[])
    }

    pub fn create_user(&self, name: &str, password: &str, role: Role) -> Result<()> {
        self.done(self.http.post(self.url("/users")).json(&serde_json::json!({ "name": name, "password": password, "role": role })))
    }

    /// Change an account: any of `role`, `disabled`, `password`.
    pub fn update_user(&self, id: u32, patch: &serde_json::Value) -> Result<()> {
        self.done(self.http.patch(self.url(&format!("/users/{id}"))).json(patch))
    }

    pub fn delete_user(&self, id: u32) -> Result<()> {
        self.done(self.http.delete(self.url(&format!("/users/{id}"))))
    }

    /// Let in somebody whose sign-up waits for approval.
    pub fn approve_user(&self, id: u32) -> Result<()> {
        self.done(self.http.post(self.url(&format!("/users/{id}/approve"))))
    }

    pub fn reject_user(&self, id: u32) -> Result<()> {
        self.done(self.http.post(self.url(&format!("/users/{id}/reject"))))
    }

    /// Make another account the owner; the owner asking becomes an admin.
    pub fn transfer_ownership(&self, id: u32) -> Result<()> {
        self.done(self.http.post(self.url(&format!("/users/{id}/transfer-ownership"))))
    }

    /// The addresses an account connected from lately.
    pub fn user_addresses(&self, id: u32) -> Result<Vec<String>> {
        self.get_json(&format!("/users/{id}/addresses"), &[])
    }

    pub fn invites(&self) -> Result<Vec<InviteInfo>> {
        self.get_json("/invites", &[])
    }

    pub fn create_invite(&self, body: &NewInvite) -> Result<()> {
        self.done(self.http.post(self.url("/invites")).json(body))
    }

    pub fn revoke_invite(&self, code: &str) -> Result<()> {
        self.done(self.http.delete(self.url(&format!("/invites/{code}"))))
    }

    /// Kicks and bans, those over as well.
    pub fn blocks(&self) -> Result<Vec<BlockInfo>> {
        self.get_json("/blocks", &[])
    }

    pub fn create_block(&self, body: &NewBlock) -> Result<()> {
        self.done(self.http.post(self.url("/blocks")).json(body))
    }

    pub fn lift_block(&self, id: u64) -> Result<()> {
        self.done(self.http.delete(self.url(&format!("/blocks/{id}"))))
    }

    // Basics

    pub fn version(&self) -> Result<VersionInfo> {
        self.get_json("/version", &[])
    }

    /// Where the server's listeners are (no sign-in needed). Asked of
    /// the discovery port (`http://host:8780`), the management API or the
    /// booru: all answer at `/api/v1/ports`.
    pub fn ports(&self) -> Result<hyrust_api_types::Ports> {
        self.get_json("/ports", &[])
    }

    /// Whether the management API at `server` holds the proof key given
    /// as `key_hex` (from [`Client::local_addresses`]): asked with a fresh
    /// nonce and no key or token, so nothing secret goes to an address
    /// before it has shown it is the same server.
    pub fn proves(server: &str, key_hex: &str, within: Duration) -> bool {
        let key: Option<Vec<u8>> = (0..key_hex.len()).step_by(2).map(|i| key_hex.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
        let Some(key) = key.filter(|k| k.len() == 32) else { return false };
        let mut raw = [0u8; 16];
        if getrandom::fill(&mut raw).is_err() {
            return false;
        }
        let nonce = hyrust_api_types::to_hex(&raw);
        let Ok(asker) = Client::new(server, None) else { return false };
        let said: Result<hyrust_api_types::ServerProof> = asker.within(within).get_json("/server/prove", &[("nonce", nonce.clone())]);
        let Ok(said) = said else { return false };
        let want = hyrust_api_types::to_hex(&hyrust_api_types::hmac_sha256(&key, format!("{}{nonce}", hyrust_api_types::PROOF_CONTEXT).as_bytes()));
        // compared whole, not stopping at the first difference
        said.proof.len() == want.len() && said.proof.bytes().zip(want.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
    }

    /// Where the management API is on the server's own network, and what
    /// this run of the server calls itself (the owner only).
    pub fn local_addresses(&self) -> Result<hyrust_api_types::LocalAddresses> {
        self.get_json("/server/local", &[])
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

    /// A big picture's smaller copy (`/files/{id}/preview`).
    pub fn preview(&self, id: u32) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/files/{id}/preview"))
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

    /// Replace a file's notes; gives the file as it then is.
    pub fn set_notes(&self, id: u32, notes: Vec<hyrust_api_types::NoteInfo>) -> Result<FileDetail> {
        self.put_json(&format!("/files/{id}/notes"), &hyrust_api_types::NotesBody { notes })
    }

    /// Attach and forget urls on a file; gives the file as it then is.
    pub fn edit_urls(&self, id: u32, add: Vec<String>, remove: Vec<String>) -> Result<FileDetail> {
        self.post_json(&format!("/files/{id}/urls"), &hyrust_api_types::UrlsEditBody { add, remove })
    }

    /// Set a file's rating on one rating service, or clear it with `None`;
    /// gives the file as it then is.
    pub fn set_rating(&self, id: u32, service: &str, value: Option<hyrust_api_types::RatingValue>) -> Result<FileDetail> {
        self.put_json(&format!("/files/{id}/rating"), &hyrust_api_types::RatingBody { service: service.to_string(), value })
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

    /// Download files deleted for good again, from the urls kept for each.
    pub fn download_again(&self, ids: &[u32]) -> Result<hyrust_api_types::DownloadAgain> {
        self.post_json("/files/download-again", &IdsBody { ids: ids.to_vec(), reason: None, confirm: true })
    }

    /// Whether imports and downloads bring back files deleted for good.
    pub fn let_deleted_in(&self, enabled: bool) -> Result<hyrust_api_types::DeletedLetIn> {
        self.put_json("/import/deleted", &hyrust_api_types::DeletedLetIn { enabled })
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
        for (k, v) in [("url", &opts.url), ("page", &opts.page)] {
            if let Some(v) = v {
                query.push((k, v.clone()));
            }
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

    /// [`Self::autocomplete`] over display tags (siblings collapsed onto
    /// their ideal), as a search box offers them.
    pub fn autocomplete_display(&self, prefix: &str, service: Option<&str>, limit: usize) -> Result<Vec<AutocompleteHit>> {
        let mut query = vec![("prefix", prefix.to_string()), ("limit", limit.to_string()), ("display", "true".to_string())];
        if let Some(s) = service {
            query.push(("service", s.to_string()));
        }
        self.get_json("/tags/autocomplete", &query)
    }

    // Administration

    pub fn access_keys(&self) -> Result<Vec<AccessKeyInfo>> {
        self.get_json("/access-keys", &[])
    }

    /// An invite key: an account for someone, and the key they connect with.
    pub fn invite_key(&self, name: &str, role: Role) -> Result<hyrust_api_types::InviteKey> {
        self.post_json("/invite-keys", &hyrust_api_types::NewInviteKey { name: name.to_string(), role: Some(role) })
    }

    /// The picture of the account this connection is (an account's own
    /// session, or a key that belongs to one): the same one the booru
    /// shows, kept once on the server. None for a key of its own, or no
    /// picture.
    pub fn my_picture(&self) -> Result<Option<Vec<u8>>> {
        let me: serde_json::Value = self.get_json("/hybooru/api/me", &[])?;
        let Some(id) = me["user"]["id"].as_u64() else { return Ok(None) };
        match self.get_bytes(&format!("/hybooru/api/users/{id}/avatar")) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(ClientError::Api { status: 404, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn create_key(&self, body: &CreateKeyBody) -> Result<CreateKeyResponse> {
        self.post_json("/access-keys", body)
    }

    /// What a key may see: whose content rules apply to it, and tags of
    /// its own whose files it never sees.
    pub fn set_key_sees(&self, prefix: &str, sees: &hyrust_api_types::Sees) -> Result<Vec<AccessKeyInfo>> {
        self.put_json(&format!("/access-keys/{prefix}/sees"), &hyrust_api_types::SetSeesBody { sees: sees.clone() })
    }

    /// The whole key, to copy again (admins and the owner).
    pub fn reveal_key(&self, prefix: &str) -> Result<String> {
        Ok(self.get_json::<CreateKeyResponse>(&format!("/access-keys/{prefix}/reveal"), &[])?.access_key)
    }

    /// A new key in place of the old one, which stops working.
    pub fn regenerate_key(&self, prefix: &str) -> Result<String> {
        Ok(self.post_empty::<CreateKeyResponse>(&format!("/access-keys/{prefix}/regenerate"))?.access_key)
    }

    /// The companion extension's key, made anew; shown once.
    pub fn make_companion_key(&self) -> Result<String> {
        Ok(self.post_empty::<CreateKeyResponse>("/access-keys/companion")?.access_key)
    }

    /// What a key may do, set anew.
    pub fn set_key_permissions(&self, prefix: &str, permissions: &[Permission]) -> Result<Vec<AccessKeyInfo>> {
        self.put_json(&format!("/access-keys/{prefix}/permissions"), &hyrust_api_types::SetPermissionsBody { permissions: permissions.to_vec() })
    }

    /// The server's recent log (admins and the owner; verbose lines for
    /// the owner alone), and the level it writes at.
    pub fn server_log(&self, limit: usize) -> Result<ServerLog> {
        self.get_json("/server/log", &[("limit", limit.to_string())])
    }

    /// Write the server's log at another of `LOG_LEVELS`.
    pub fn set_log_level(&self, level: &str) -> Result<ServerLog> {
        self.put_json("/server/log/level", &LogLevelBody { level: level.to_string() })
    }

    /// A key from before keys were bots, still standing as staff, becomes
    /// a bot like any other.
    pub fn make_key_bot(&self, prefix: &str) -> Result<Vec<AccessKeyInfo>> {
        self.delete_json(&format!("/access-keys/{prefix}/staff"))
    }

    /// The roles of the library's own making, and the pages there are.
    pub fn roles(&self) -> Result<hyrust_api_types::RolesInfo> {
        self.get_json("/roles", &[])
    }

    /// Make a role (id 0) or change one.
    pub fn save_role(&self, role: &hyrust_api_types::CustomRole) -> Result<hyrust_api_types::CustomRole> {
        self.post_json("/roles", role)
    }

    pub fn delete_role(&self, id: u32) -> Result<()> {
        self.done(self.http.delete(self.url(&format!("/roles/{id}"))))
    }

    /// Give an account a role made here, or take it away.
    pub fn set_custom_role(&self, user: u32, role: Option<u32>) -> Result<UserInfo> {
        self.put_json(&format!("/users/{user}/custom-role"), &hyrust_api_types::SetCustomRoleBody { role })
    }

    /// The roles an account holds, set anew (highest decides).
    pub fn set_roles(&self, user: u32, roles: &[u32]) -> Result<UserInfo> {
        self.put_json(&format!("/users/{user}/roles"), &hyrust_api_types::SetRolesBody { roles: roles.to_vec() })
    }

    /// Every role in a new order, highest first.
    pub fn order_roles(&self, order: &[u32]) -> Result<Vec<CustomRole>> {
        self.put_json("/roles/order", &hyrust_api_types::RoleOrderBody { order: order.to_vec() })
    }

    /// Say who holds a key: which content rules apply to it. (Older: see
    /// `set_key_sees`.)
    pub fn set_key_role(&self, prefix: &str, role: Role) -> Result<Vec<AccessKeyInfo>> {
        self.put_json(&format!("/access-keys/{prefix}/role"), &SetRoleBody { role })
    }

    /// Tags whose files some keys never see.
    pub fn content_rules(&self) -> Result<ContentRules> {
        self.get_json("/content-rules", &[])
    }

    pub fn set_content_rules(&self, body: &ContentRules) -> Result<ContentRules> {
        self.put_json("/content-rules", body)
    }

    /// Files some keys may see but not tag.
    pub fn tagging_rules(&self) -> Result<TaggingRules> {
        self.get_json("/tagging-rules", &[])
    }

    pub fn set_tagging_rules(&self, body: &TaggingRules) -> Result<TaggingRules> {
        self.put_json("/tagging-rules", body)
    }

    /// Count (a dry run) or remove the tags on the files a rule names.
    pub fn clear_ai_tags(&self, body: &ClearAiTagsBody) -> Result<ClearAiTagsResponse> {
        self.post_json("/tagging-rules/clear-ai-tags", body)
    }

    /// Revoke the access key this client connects with: it stops working
    /// everywhere, at once and for good.
    pub fn revoke_own_key(&self) -> Result<RevokeResponse> {
        self.delete_json("/access-keys/current")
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

    /// Dismiss every notice.
    pub fn clear_notices(&self) -> Result<AffectedResponse> {
        self.delete_json("/notices")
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

    /// Read the server's events (`GET /events`) as they come, handing
    /// each to `on` until it answers false or the stream ends. The
    /// stream is one long answer, so this returns only then: call it on
    /// a thread of its own. It ends by itself when the client's time
    /// limit for one request is reached; ask again to go on.
    pub fn events(&self, mut on: impl FnMut(ServerEvent) -> bool) -> Result<()> {
        use std::io::BufRead;
        let res = Self::check(self.auth(self.http.get(self.url("/events")).header(reqwest::header::ACCEPT, "text/event-stream")).send()?)?;
        let (mut name, mut data) = (String::new(), String::new());
        for line in std::io::BufReader::new(res).lines() {
            let line = line?;
            let event = if line.is_empty() {
                // a blank line ends an event
                let event = match name.as_str() {
                    "hello" => Some(ServerEvent::Hello),
                    "resync" => Some(ServerEvent::Resync),
                    _ if data.is_empty() => None,
                    _ => serde_json::from_str::<LibraryEvent>(&data).ok().map(|e| ServerEvent::Change(Box::new(e))),
                };
                name.clear();
                data.clear();
                event
            } else if line.starts_with(':') {
                Some(ServerEvent::Alive)
            } else {
                if let Some(value) = line.strip_prefix("event:") {
                    name = value.trim().to_string();
                } else if let Some(value) = line.strip_prefix("data:") {
                    data.push_str(value.strip_prefix(' ').unwrap_or(value));
                }
                None
            };
            if let Some(event) = event
                && !on(event)
            {
                break;
            }
        }
        Ok(())
    }

    /// The accounts with reported posts waiting. Refused to keys that may
    /// not review.
    pub fn report_users(&self) -> Result<Vec<ReportUser>> {
        self.get_json("/hybooru/api/reports", &[])
    }

    /// What an account reported, narrowed by a tag search when one is given.
    pub fn reported_posts(&self, user: u32, q: &str) -> Result<Vec<ReportedPost>> {
        let query: Vec<(&str, String)> = if q.is_empty() { Vec::new() } else { vec![("q", q.to_string())] };
        self.get_json(&format!("/hybooru/api/reports/{user}"), &query)
    }

    /// Settle reports of an account; gives how many posts it covered.
    pub fn resolve_reports(&self, user: u32, body: &ResolveReportsBody) -> Result<u64> {
        let done: serde_json::Value = self.post_json(&format!("/hybooru/api/reports/{user}/resolve"), body)?;
        Ok(done["files"].as_u64().unwrap_or(0))
    }

    /// Requests that the library subscribe to something: the waiting
    /// ones, or with `all` the decided ones too.
    pub fn sub_requests(&self, all: bool) -> Result<Vec<SubRequestInfo>> {
        let query: Vec<(&str, String)> = if all { vec![("all", "true".to_string())] } else { Vec::new() };
        self.get_json("/hybooru/api/requests", &query)
    }

    pub fn decide_request(&self, id: u64, body: &SubRequestDecision) -> Result<()> {
        self.done(self.http.post(self.url(&format!("/hybooru/api/requests/{id}/decide"))).json(body))
    }

    pub fn delete_request(&self, id: u64) -> Result<()> {
        self.done(self.http.delete(self.url(&format!("/hybooru/api/requests/{id}"))))
    }

    /// Where accounts may come from besides signing up here. The owner's.
    pub fn identity_settings(&self) -> Result<IdentitySettings> {
        self.get_json("/accounts/identity", &[])
    }

    pub fn set_identity_settings(&self, body: &IdentitySettings) -> Result<IdentitySettings> {
        self.put_json("/accounts/identity", body)
    }

    /// The audit log, newest first: what was done to reports, accounts
    /// and requests, and by whom. Refused to keys that may not read it.
    pub fn audit(&self) -> Result<Vec<AuditEntry>> {
        self.get_json("/hybooru/api/audit", &[])
    }

    /// Put back what a line of the audit log did.
    pub fn undo_audit(&self, id: u64) -> Result<()> {
        let res = self.auth(self.http.post(self.url(&format!("/hybooru/api/audit/{id}/undo")))).send()?;
        Self::check(res).map(|_| ())
    }

    // The library: where it is, and changing that (the owner's)

    /// Where the library is, and the import or switch under way if any.
    pub fn setup(&self) -> Result<hyrust_api_types::SetupStatus> {
        self.get_json("/setup", &[])
    }

    /// The new, empty library is kept as it is: no welcome again.
    pub fn setup_welcomed(&self) -> Result<()> {
        self.done(self.http.post(self.url("/setup/welcomed")))
    }

    /// The server's folders under `path` (its drives, for none).
    pub fn folders(&self, path: &str) -> Result<hyrust_api_types::FolderListing> {
        self.get_json("/setup/folders", &[("path", path.to_string())])
    }

    /// What a Hydrus database folder holds, before importing it.
    pub fn check_hydrus(&self, path: &str) -> Result<hyrust_api_types::HydrusCheck> {
        self.get_json("/setup/hydrus", &[("path", path.to_string())])
    }

    /// Move over from the Hydrus database in `db_dir`, into a library in `root`.
    pub fn import_hydrus(&self, db_dir: &str, root: &str) -> Result<hyrust_api_types::SetupTask> {
        self.post_json("/setup/import-hydrus", &hyrust_api_types::ImportHydrusBody { db_dir: db_dir.to_string(), root: root.to_string() })
    }

    /// Switch to the library in a folder, making an empty one if it has none.
    pub fn open_library(&self, root: &str) -> Result<hyrust_api_types::SetupTask> {
        self.post_json("/setup/open", &hyrust_api_types::OpenLibraryBody { root: root.to_string() })
    }

    /// The database backups in a folder, newest first.
    pub fn backups_in(&self, path: &str) -> Result<Vec<hyrust_api_types::BackupEntry>> {
        self.get_json("/setup/backups", &[("path", path.to_string())])
    }

    /// Make a library in `root` from a backup file, and switch to it.
    pub fn restore_backup(&self, backup: &str, root: &str) -> Result<hyrust_api_types::SetupTask> {
        self.post_json("/setup/restore", &hyrust_api_types::RestoreBody { backup: backup.to_string(), root: root.to_string() })
    }

    /// The library's files are in this folder now.
    pub fn set_files_location(&self, files_root: &str) -> Result<hyrust_api_types::SetupTask> {
        self.post_json("/setup/files", &hyrust_api_types::FilesLocationBody { files_root: files_root.to_string(), thumbs_root: None })
    }

    pub fn backup_status(&self) -> Result<hyrust_api_types::BackupStatus> {
        self.get_json("/backup", &[])
    }

    pub fn save_backup_settings(&self, body: &hyrust_api_types::BackupSettingsBody) -> Result<hyrust_api_types::BackupStatus> {
        self.put_json("/backup", body)
    }

    pub fn run_backup(&self) -> Result<hyrust_api_types::BackupStatus> {
        self.post_empty("/backup/run")
    }

    /// Compare the database with the files folder.
    pub fn recover_scan(&self) -> Result<hyrust_api_types::RecoverScan> {
        self.post_empty("/recover/scan")
    }

    /// Queue a job that downloads lost files again from their urls.
    pub fn recover_missing(&self) -> Result<hyrust_api_types::JobInfo> {
        self.post_empty("/recover/missing")
    }

    /// Queue an import of files on disk the database does not know.
    pub fn recover_unknown(&self) -> Result<hyrust_api_types::JobInfo> {
        self.post_empty("/recover/unknown")
    }

    /// The files any of `lines` catches, read with stream mode's syntax.
    pub fn match_files(&self, lines: &[String]) -> Result<Vec<u32>> {
        let found: hyrust_api_types::MatchResponse = self.post_json("/files/match", &hyrust_api_types::MatchRequest { lines: lines.to_vec() })?;
        Ok(found.ids)
    }

    /// How many pairs wait for a decision, and what was decided.
    pub fn duplicate_stats(&self) -> Result<DuplicateStats> {
        self.get_json("/duplicates/stats", &[])
    }

    /// Pairs waiting for a decision, nearest first.
    pub fn duplicate_pairs(&self, offset: usize, limit: usize) -> Result<DuplicatePairsResponse> {
        self.get_json("/duplicates/pairs", &[("offset", offset.to_string()), ("limit", limit.to_string())])
    }

    /// Compare every perceptual hash with every other and queue the pairs
    /// within the distance.
    pub fn search_duplicates(&self, distance: u32) -> Result<DuplicateSearchResponse> {
        self.post_json("/duplicates/search", &DuplicateSearchBody { distance })
    }

    pub fn decide_duplicate(&self, body: &DuplicateDecisionBody) -> Result<()> {
        self.done(self.http.post(self.url("/duplicates/decide")).json(body))
    }

    /// Settle waiting pairs by the weights (or, dry, say what would be).
    pub fn batch_duplicates(&self, policy: &BatchPolicy) -> Result<BatchResult> {
        self.post_json("/duplicates/batch", policy)
    }

    /// Whether downloads are tagged with the site they came from.
    pub fn source_tags(&self) -> Result<SourceTags> {
        self.get_json("/source-tags", &[])
    }

    pub fn set_source_tags(&self, enabled: bool) -> Result<SourceTags> {
        self.put_json("/source-tags", &serde_json::json!({ "enabled": enabled }))
    }

    /// Sites whose files already in the library lack their source tag.
    pub fn source_tags_missing(&self) -> Result<SourceTagsMissing> {
        self.get_json("/source-tags/missing", &[])
    }

    /// Give the files of these sites their source tag.
    pub fn apply_source_tags(&self, sites: &[String]) -> Result<SourceTagsApplied> {
        self.post_json("/source-tags/apply", &serde_json::json!({ "sites": sites }))
    }

    /// The siblings and parents of a tag service (none: the first).
    pub fn tag_rules(&self, service: Option<&str>) -> Result<TagRules> {
        let query: Vec<(&str, String)> = service.map(|s| ("service", s.to_string())).into_iter().collect();
        self.get_json("/tags/rules", &query)
    }

    pub fn set_tag_rules(&self, service: Option<&str>, body: &TagRulesBody) -> Result<TagRules> {
        let query: Vec<(&str, String)> = service.map(|s| ("service", s.to_string())).into_iter().collect();
        let res = self.auth(self.http.put(self.url("/tags/rules")).query(&query).json(body)).send()?;
        Ok(Self::check(res)?.json()?)
    }

    /// How far the quality scan is and what it found.
    pub fn quality_stats(&self) -> Result<QualityStats> {
        self.get_json("/quality", &[])
    }

    /// Start the quality scan over the files not looked at yet, or, with
    /// `again`, over every file from nothing.
    pub fn quality_scan(&self, again: bool) -> Result<QualityStats> {
        self.post_json("/quality/scan", &serde_json::json!({ "again": again }))
    }

    pub fn quality_stop(&self) -> Result<QualityStats> {
        self.delete_json("/quality/scan")
    }

    /// What the daemon is doing right now: traffic, clients, jobs, store.
    pub fn status(&self) -> Result<DaemonStatus> {
        self.get_json("/status", &[])
    }

    /// When the daemon was running over the last 90 days. A daemon from
    /// before this was kept answers 404.
    pub fn uptime(&self) -> Result<UptimeReport> {
        self.get_json("/uptime", &[])
    }

    /// The subscriptions "pause all" paused and nobody has changed since.
    pub fn subscriptions_paused_together(&self) -> Result<Vec<u64>> {
        Ok(self.get_json::<IdsAnswer>("/subscriptions/paused-together", &[])?.ids)
    }

    /// Pause every running subscription; the server remembers which they
    /// were. Gives their ids.
    pub fn pause_all_subscriptions(&self) -> Result<Vec<u64>> {
        Ok(self.post_empty::<IdsAnswer>("/subscriptions/pause-all")?.ids)
    }

    /// Resume the ones "pause all" paused. Gives how many.
    pub fn resume_all_subscriptions(&self) -> Result<u64> {
        Ok(self.post_empty::<ResumedAnswer>("/subscriptions/resume-all")?.resumed)
    }

    /// Check a subscription now: every query, or the one at `query`.
    pub fn subscription_run(&self, id: u64, query: Option<usize>) -> Result<SubscriptionInfo> {
        let mut request = self.http.post(self.url(&format!("/subscriptions/{id}/run")));
        if let Some(at) = query {
            request = request.query(&[("query", at.to_string())]);
        }
        Ok(Self::check(self.auth(request).send()?)?.json()?)
    }

    /// Take failed checks off the "needs attention" list: the one that
    /// started at `started_ms`, or all of the subscription's.
    pub fn clear_subscription_failures(&self, id: u64, started_ms: Option<u64>) -> Result<SubscriptionInfo> {
        let mut request = self.http.post(self.url(&format!("/subscriptions/{id}/clear-failures")));
        if let Some(at) = started_ms {
            request = request.query(&[("started_ms", at.to_string())]);
        }
        Ok(Self::check(self.auth(request).send()?)?.json()?)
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

/// Standard base64, padded.
fn base64_of(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= c.len() { char::from(A[((n >> (18 - 6 * i)) & 63) as usize]) } else { '=' });
        }
    }
    out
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

#[cfg(test)]
mod switch_tests {
    use super::Client;
    use super::booru::Booru;

    #[test]
    fn switching_one_copy_moves_them_all() {
        let a = Client::new("https://nas.example.ts.net", Some("k")).unwrap();
        let (b, c) = (a.clone(), a.within(std::time::Duration::from_secs(3)));
        b.switch_to("http://10.0.0.5:8787/").unwrap();
        assert_eq!((a.server(), c.server()), ("http://10.0.0.5:8787".to_string(), "http://10.0.0.5:8787".to_string()));
        assert!(a.switch_to("10.0.0.5").is_err());
        assert_eq!(a.server(), "http://10.0.0.5:8787");
        // a client made apart is not moved
        let d = Client::new("https://nas.example.ts.net", Some("k")).unwrap();
        assert_eq!(d.server(), "https://nas.example.ts.net");
        let booru = Booru::new("https://booru.example.ts.net", None).unwrap();
        booru.within(std::time::Duration::from_secs(3)).switch_to("http://10.0.0.5:8872").unwrap();
        assert_eq!(booru.server(), "http://10.0.0.5:8872");
    }
}

#[cfg(test)]
mod trust_tests {
    #[test]
    fn one_origin_however_the_address_is_written() {
        assert_eq!(super::origin("https://127.0.0.1:8787/"), "https://127.0.0.1:8787");
        assert_eq!(super::origin("HTTPS://Nas:8787/api/v1"), "https://nas:8787");
        assert_eq!(super::origin("https://nas"), "https://nas:443");
        assert_eq!(super::origin("http://[::1]"), "http://[::1]:80");
        assert_eq!(super::origin("http://[::1]:8872"), "http://[::1]:8872");
    }

    #[test]
    fn a_trusted_certificate_is_for_its_own_server_only() {
        let fp = "ab".repeat(32);
        super::trust("https://127.0.0.1:18999", Some(&fp));
        assert_eq!(super::trusted("https://127.0.0.1:18999/"), Some(fp.clone()));
        assert_eq!(super::trusted("https://127.0.0.1:18998"), None);
        assert_eq!(super::trusted("http://127.0.0.1:18999"), None);
        assert!(super::Client::new("https://127.0.0.1:18999", None).is_ok());
        super::trust("https://127.0.0.1:18999", None);
        assert_eq!(super::trusted("https://127.0.0.1:18999"), None);
    }
}
