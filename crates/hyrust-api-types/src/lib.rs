//! Request and response types of the native API, version 1.
//!
//! One definition serves the server (`hyrust-api`), the library that produces
//! the values, the Rust client (`hyrust-client`), and later the TypeScript
//! bindings. Everything here is plain data with `serde` on both sides and no
//! I/O, so this crate stays tiny and can be depended on by anything.

use std::path::PathBuf;

use hyrust_core::{
    DuplicateGroup, UserSource, UserStatus};
/// What a rating is, for those who build a [`RatingBody`] or read a
/// [`RatingInfo`] without `hyrust-core` of their own.
pub use hyrust_core::{JobItemStatus, JobKind, JobState, LogLevel, Permission, RatingValue, Role};
use serde::{Deserialize, Serialize};

pub const API_VERSION: u32 = 1;

// Basics

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct VersionInfo {
    pub api_version: u32,
    pub hyrust_version: String,
    /// The port this server's booru listens on, when it serves one: a
    /// client that knows the management address finds the booru without
    /// being told (same host, this port).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub booru_port: Option<u16>,
}

/// The default port of a server's discovery listener, which answers only
/// [`Ports`]: an app given a bare name asks there where everything is.
pub const DISCOVERY_PORT: u16 = 8780;

/// Where a server's listeners are (`GET /api/v1/ports`, no sign-in): on
/// its discovery port, its management API, and its booru. `None` for a
/// listener that is off. `https`: they are served over HTTPS.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Ports {
    pub api_version: u32,
    #[serde(default)]
    pub hyrust: Option<u16>,
    #[serde(default)]
    pub booru: Option<u16>,
    #[serde(default)]
    pub hydrus: Option<u16>,
    #[serde(default)]
    pub https: bool,
    /// Where the management API and the booru are reached from outside,
    /// when the owner says (`--public-url`, `--booru-public-url`): behind a
    /// proxy or a Tailscale sidecar each has an address of its own, which
    /// the ports cannot tell. Tried after the name the server was reached by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hyrust_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub booru_url: Option<String>,
}

/// `GET /api/v1/server/local` (the owner only): where the management API
/// is on the server's own network, for an app that reaches it from
/// further away (Tailscale, a domain) to keep as a way in should that
/// route fail. `instance` is different every time the server starts: an
/// app asks both addresses and compares it, so a local address that
/// answers is known to be this same server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct LocalAddresses {
    pub instance: String,
    /// Whole addresses, `http://10.0.0.5:8787`.
    #[serde(default)]
    pub addresses: Vec<String>,
    /// The key the server proves itself with (hex): a home network address
    /// is asked to prove it (`GET /api/v1/server/prove`) before anything
    /// secret is sent there.
    #[serde(default)]
    pub proof_key: String,
}

/// `GET /api/v1/server/prove?nonce=…` (open): HMAC-SHA256 under the
/// server's proof key of `hyrust-server-proof:` and the nonce, in hex.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ServerProof {
    pub proof: String,
}

/// What a server's proof is made over: this, then the nonce.
pub const PROOF_CONTEXT: &str = "hyrust-server-proof:";

/// HMAC-SHA256 (RFC 2104) of `message` under `key`, as the server proves
/// itself with and the app checks it. Here so both use the one.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let pad = |with: u8| block.map(|b| b ^ with);
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(message).finalize();
    Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize().into()
}

/// Lower-case hex.
pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct VerifyResponse {
    pub name: String,
    pub permissions: Vec<Permission>,
    /// An account's role; a key of its own is a bot.
    #[serde(default)]
    pub role: Role,
    /// What the caller may see.
    #[serde(default)]
    pub sees: Sees,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ErrorResponse {
    pub error: String,
    pub status: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct AffectedResponse {
    pub affected: u64,
}

// Services and files

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ServiceInfo {
    pub id: u16,
    pub kind: String,
    pub name: String,
    pub key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FileSummary {
    pub id: u32,
    pub sha256: String,
    pub mime: String,
    pub mime_name: String,
    pub extension: String,
    pub size: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<u64>,
    pub num_frames: Option<u32>,
    pub has_audio: Option<bool>,
    pub import_time_ms: u64,
    pub inbox: bool,
    pub has_thumbnail: bool,
    /// Tags in the "creator" namespace, shown as the thumbnail banner.
    #[serde(default)]
    pub creators: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ServiceTags {
    pub service_id: u16,
    pub service_name: String,
    /// Storage tags: what the file was given.
    pub tags: Vec<String>,
    /// Display tags: siblings collapsed onto their ideal, parents added.
    #[serde(default)]
    pub display: Vec<String>,
    /// Storage tags an AI applied (through the MCP server or a client that
    /// says so), as opposed to a person.
    #[serde(default)]
    pub ai: Vec<String>,
}

/// The sibling and parent rules one tag service holds.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TagRules {
    pub service: u16,
    pub service_name: String,
    /// [bad, good]: files tagged `bad` show and search as `good`.
    pub siblings: Vec<[String; 2]>,
    /// [child, parent]: files tagged `child` also show and search as `parent`.
    pub parents: Vec<[String; 2]>,
    /// Tag services whose rules apply to this one (itself by default).
    pub sources: Vec<u16>,
}

/// Replace a tag service's rules.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TagRulesBody {
    #[serde(default)]
    pub siblings: Vec<[String; 2]>,
    #[serde(default)]
    pub parents: Vec<[String; 2]>,
    /// Empty: the service's own rules only.
    #[serde(default)]
    pub sources: Vec<u16>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NoteInfo {
    pub name: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct RatingInfo {
    pub service_id: u16,
    pub service_name: String,
    pub value: RatingValue,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DomainInfo {
    pub service_id: u16,
    pub service_name: String,
    pub since_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DeletionInfo {
    pub service_id: u16,
    pub service_name: String,
    pub deleted_at_ms: u64,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FileDetail {
    #[serde(flatten)]
    pub summary: FileSummary,
    pub md5: Option<String>,
    pub sha1: Option<String>,
    pub blake3: Option<String>,
    pub modified_time_ms: Option<u64>,
    pub tags: Vec<ServiceTags>,
    pub urls: Vec<String>,
    pub notes: Vec<NoteInfo>,
    pub ratings: Vec<RatingInfo>,
    pub domains: Vec<DomainInfo>,
    pub deleted_from: Vec<DeletionInfo>,
    pub phashes: Vec<String>,
    pub duplicate_group: Option<DuplicateGroup>,
}

// Search

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum SortField {
    #[default]
    ImportTime,
    Size,
    Width,
    Height,
    Duration,
    NumFrames,
    Id,
    Random,
}

impl SortField {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "import_time" | "imported" | "import" | "time" => SortField::ImportTime,
            "size" => SortField::Size,
            "width" => SortField::Width,
            "height" => SortField::Height,
            "duration" => SortField::Duration,
            "num_frames" | "frames" => SortField::NumFrames,
            "id" => SortField::Id,
            "random" => SortField::Random,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            SortField::ImportTime => "import_time",
            SortField::Size => "size",
            SortField::Width => "width",
            SortField::Height => "height",
            SortField::Duration => "duration",
            SortField::NumFrames => "num_frames",
            SortField::Id => "id",
            SortField::Random => "random",
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_limit() -> usize {
    100
}

/// Which side of the inbox a search covers. It sits beside the terms, not
/// in them, so a page called inbox stays the inbox when its terms are
/// cleared: the terms narrow within the scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "lowercase")]
pub enum InboxScope {
    #[default]
    All,
    Inbox,
    Archive,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SearchRequest {
    /// Inbox, archive or both, on top of the terms.
    #[serde(default)]
    pub scope: InboxScope,
    #[serde(default)]
    pub terms: Vec<String>,
    /// Service id, key or name. Defaults to "my files".
    pub file_domain: Option<String>,
    /// Service id, key or name. Defaults to "my tags".
    pub tag_domain: Option<String>,
    #[serde(default)]
    pub sort: SortField,
    #[serde(default = "default_true")]
    pub descending: bool,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// Seed for random ordering so pages stay stable.
    pub seed: Option<u64>,
    /// Return ids but no summaries: cheap when a client only needs membership
    /// or order, e.g. a manually ordered page reconciling with its search.
    #[serde(default)]
    pub ids_only: bool,
}

/// Body of `POST /files/summaries`: summaries for ids in the given order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SummariesBody {
    pub ids: Vec<u32>,
}

impl Default for SearchRequest {
    fn default() -> Self {
        Self {
            scope: InboxScope::All,
            terms: Vec::new(),
            file_domain: None,
            tag_domain: None,
            sort: SortField::ImportTime,
            descending: true,
            offset: 0,
            limit: default_limit(),
            seed: None,
            ids_only: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SearchResult {
    pub total: u64,
    pub offset: usize,
    pub limit: usize,
    pub ids: Vec<u32>,
    pub elapsed_us: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SearchResponse {
    #[serde(flatten)]
    pub result: SearchResult,
    pub files: Vec<FileSummary>,
}

// Import

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum ImportStatus {
    Added,
    AlreadyPresent,
    /// Previously deleted and re-admitted because the caller allowed it.
    Restored,
    /// Previously deleted; left out.
    SkippedDeleted,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ImportResult {
    pub id: u32,
    pub sha256: String,
    pub mime: String,
    pub status: ImportStatus,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ImportSummary {
    pub added: u64,
    pub already_present: u64,
    pub restored: u64,
    pub skipped_deleted: u64,
    pub failed: u64,
}

impl ImportSummary {
    pub fn count(&mut self, status: ImportStatus) {
        match status {
            ImportStatus::Added => self.added += 1,
            ImportStatus::AlreadyPresent => self.already_present += 1,
            ImportStatus::Restored => self.restored += 1,
            ImportStatus::SkippedDeleted => self.skipped_deleted += 1,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ImportBody {
    #[serde(default)]
    pub paths: Vec<PathBuf>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub tag_service: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub allow_deleted: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ImportPathResult {
    pub path: PathBuf,
    pub result: Option<ImportResult>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ImportPathsResponse {
    pub summary: ImportSummary,
    pub results: Vec<ImportPathResult>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct UploadQuery {
    #[serde(default)]
    pub tags: Vec<String>,
    pub tag_service: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub allow_deleted: bool,
    /// Where the file was downloaded from (the companion extension, when
    /// the browser fetched it because the server could not): kept as the
    /// file's url, so it is known and not fetched again.
    #[serde(default)]
    pub url: Option<String>,
    /// The page it was on, kept as a url of the file too.
    #[serde(default)]
    pub page: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct UploadResponse {
    pub result: ImportResult,
    pub file: Option<FileSummary>,
}

// Tags

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct AutocompleteHit {
    pub tag: String,
    pub count: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TagEditBody {
    /// Service id, key or name. Defaults to "my tags".
    pub service: Option<String>,
    #[serde(default)]
    pub add: Vec<String>,
    #[serde(default)]
    pub remove: Vec<String>,
    /// "ai" marks the added tags as applied by a model; MCP calls are
    /// marked whatever this says.
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TagEditResponse {
    pub changes: u64,
    /// Files left alone because a tagging rule keeps this caller from
    /// tagging them.
    #[serde(default)]
    pub skipped: u64,
    /// The names of the rules that did.
    #[serde(default)]
    pub skipped_by: Vec<String>,
}

// File operations

/// Replace a file's notes.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NotesBody {
    #[serde(default)]
    pub notes: Vec<NoteInfo>,
}

/// Attach and forget urls on a file.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct UrlsEditBody {
    #[serde(default)]
    pub add: Vec<String>,
    #[serde(default)]
    pub remove: Vec<String>,
}

/// Set (or with `value` null, clear) a file's rating on one rating service.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct RatingBody {
    /// Service id, key or name.
    pub service: String,
    pub value: Option<RatingValue>,
}


/// `POST /files/match`: the files any of `lines` catches, in my files and the
/// trash, read with stream mode's syntax (e621's, each top-level item
/// counting on its own). One request for a whole blur or hide list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct MatchRequest {
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct MatchResponse {
    /// Ascending.
    pub ids: Vec<u32>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct IdsBody {
    pub ids: Vec<u32>,
    pub reason: Option<String>,
    #[serde(default)]
    pub confirm: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct PurgeReport {
    pub purged: Vec<u32>,
    pub not_in_trash: Vec<u32>,
    pub paths_removed: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SimilarHit {
    pub id: u32,
    pub distance: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DuplicatePair {
    pub a: u32,
    pub b: u32,
    pub distance: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DuplicatesResponse {
    pub pairs: Vec<DuplicatePair>,
    pub total: u64,
    pub elapsed_us: u64,
}

// Daemon status

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ApiStatus {
    pub name: String,
    pub bind: Option<String>,
    pub active: bool,
    pub requests: u64,
    pub requests_last_minute: u64,
    pub errors: u64,
}

/// One run of the daemon: from when it started to when it was last
/// known to be going (now, for the run that is answering).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct UptimeRun {
    pub started_ms: u64,
    pub last_ms: u64,
}

/// `GET /uptime`: when the daemon was running over the last 90 days,
/// oldest run first, and the daemon's clock.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct UptimeReport {
    pub now_ms: u64,
    pub runs: Vec<UptimeRun>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DaemonStatus {
    pub version: String,
    pub started_ms: u64,
    pub uptime_secs: u64,
    pub apis: Vec<ApiStatus>,
    /// Open live event streams (web tabs and other listeners).
    pub event_streams: u64,
    /// Distinct keys that made a request in the last five minutes.
    pub keys_active: u64,
    pub keys_total: u64,
    /// Sessions handed out by the Hydrus-compatible API.
    pub compat_sessions: u64,
    /// The downloader's traffic since start.
    pub net_requests: u64,
    pub net_bytes_in: u64,
    pub net_errors: u64,
    pub net_in_flight: u64,
    pub routes: Vec<String>,
    pub solver_configured: bool,
    pub jobs_running: u64,
    pub jobs_queued: u64,
    pub job_workers: u64,
    pub store_bytes: u64,
    pub schema_version: u64,
}

// Duplicate filter

/// A pair waiting for a decision, nearest first.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct PotentialPairInfo {
    pub a: FileSummary,
    pub b: FileSummary,
    pub distance: u32,
    /// Tags on each, over every tag service.
    pub a_tags: u64,
    pub b_tags: u64,
    /// The same split by origin: a person, a downloader, an AI.
    #[serde(default)]
    pub a_origins: TagOrigins,
    #[serde(default)]
    pub b_origins: TagOrigins,
}

/// How a file's tags came to be: typed by a person, parsed by a
/// downloader (the "downloader tags" service), or applied by an AI.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TagOrigins {
    pub manual: u64,
    pub organic: u64,
    pub ai: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DuplicatePairsResponse {
    pub total: u64,
    pub offset: usize,
    pub pairs: Vec<PotentialPairInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum DuplicateDecision {
    /// The same picture: one duplicate group, `king` the best copy.
    Same,
    /// Versions of one work: an alternates group.
    Alternates,
    /// Not related; never offered again.
    FalsePositive,
}

/// Which of the other copy's tags come along when copies merge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum MergeTags {
    #[default]
    All,
    /// Everything except tags an AI applied.
    NonAi,
    None,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DuplicateDecisionBody {
    pub a: u32,
    pub b: u32,
    pub decision: DuplicateDecision,
    /// For `same`: the better copy (defaults to `a`).
    pub king: Option<u32>,
    /// For `same`: copy the other copy's tags and urls onto the king.
    #[serde(default = "default_true")]
    pub merge_content: bool,
    /// Finer control than `merge_content`: which tags, and whether urls.
    #[serde(default)]
    pub merge_tags: Option<MergeTags>,
    #[serde(default)]
    pub merge_urls: Option<bool>,
    /// For `same`: send the other copy to the trash.
    #[serde(default)]
    pub delete_other: bool,
}

/// How much each factor counts when choosing the better copy; 0 ignores it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct VerdictWeights {
    pub resolution: u32,
    pub manual_tags: u32,
    pub organic_tags: u32,
    pub size: u32,
    pub ai_tags: u32,
    pub older: u32,
}

impl Default for VerdictWeights {
    fn default() -> Self {
        Self { resolution: 5, manual_tags: 3, organic_tags: 2, size: 2, ai_tags: 1, older: 1 }
    }
}

/// Settle pending pairs without looking: every pair within the distance
/// whose verdict is at least this sure gets the winner as king.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BatchPolicy {
    #[serde(default)]
    pub weights: VerdictWeights,
    /// 0 to 1: the winner's lead as a share of the weights in play.
    #[serde(default = "default_confidence")]
    pub min_confidence: f64,
    /// The distances to work, one pass each from `min_distance` up to
    /// `max_distance` (0 is pixel-identical hashes): exact copies first,
    /// so a looser pass sees the groups the tighter one made. The same
    /// number in both is a single pass.
    #[serde(default)]
    pub min_distance: u32,
    #[serde(default)]
    pub max_distance: u32,
    #[serde(default)]
    pub merge_tags: MergeTags,
    #[serde(default = "default_true")]
    pub merge_urls: bool,
    /// Send the losing copy to the trash.
    #[serde(default = "default_true")]
    pub delete_other: bool,
    /// At most this many decisions in one run.
    #[serde(default = "default_batch_limit")]
    pub limit: usize,
    /// Report what would happen without doing it.
    #[serde(default)]
    pub dry_run: bool,
}

fn default_confidence() -> f64 {
    0.5
}

fn default_batch_limit() -> usize {
    500
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BatchDecision {
    pub keep: u32,
    pub other: u32,
    pub distance: u32,
    pub confidence: f64,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BatchResult {
    pub considered: u64,
    pub decided: u64,
    pub skipped_even: u64,
    pub skipped_unsure: u64,
    /// Pairs outside the distance range.
    pub skipped_far: u64,
    pub dry_run: bool,
    /// The first decisions, so a dry run can be checked.
    pub sample: Vec<BatchDecision>,
    /// One entry per distance worked, in order.
    #[serde(default)]
    pub passes: Vec<BatchPass>,
    pub elapsed_us: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BatchPass {
    pub distance: u32,
    pub considered: u64,
    pub decided: u64,
    pub skipped_even: u64,
    pub skipped_unsure: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DuplicateSearchBody {
    /// Largest perceptual-hash distance that makes a pair (Hydrus's default is 4).
    #[serde(default = "default_distance")]
    pub distance: u32,
}

fn default_distance() -> u32 {
    4
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DuplicateSearchResponse {
    pub candidates: u64,
    pub added: u64,
    pub elapsed_us: u64,
}

/// How far the quality scan has got.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct QualityStats {
    /// Files in my files.
    pub files: u64,
    /// Of those, how many the scan has looked at.
    pub scanned: u64,
    /// Pictures found enlarged by half again or more.
    pub enlarged: u64,
    pub running: bool,
}

/// How a fingerprint map is built: which pictures count, how they are
/// split into quality tiers, and which tags get the detailed fingerprint.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct FingerprintSettings {
    /// Pictures whose short side is under this are left out (px).
    pub min_short_side: u32,
    /// A tag's tier needs this many pictures; below it the tier uses the
    /// tag's average over every tier.
    pub min_group: u32,
    /// How many of the most used tags also get the detailed fingerprint.
    pub detailed_tags: u32,
    /// The best scored part of the pictures that is the high tier (%).
    pub high_percent: f32,
    /// The worst scored part that is the low tier (%); the rest is mid.
    pub low_percent: f32,
}

impl Default for FingerprintSettings {
    fn default() -> Self {
        Self { min_short_side: 512, min_group: 20, detailed_tags: 500, high_percent: 20.0, low_percent: 30.0 }
    }
}

/// A new fingerprint map: its name, the search that picks its pictures and
/// how it is built.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FingerprintBody {
    pub name: String,
    /// Search terms, as on a files page: `source:e621`, `species:dog`.
    pub terms: Vec<String>,
    #[serde(default)]
    pub settings: FingerprintSettings,
    /// What made the fingerprints, for the record: the encoder that made
    /// the vectors and the one that scored the pictures.
    #[serde(default)]
    pub encoder: String,
    #[serde(default)]
    pub scorer: String,
}

/// A fingerprint map and how far it has got.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FingerprintInfo {
    pub id: u64,
    pub name: String,
    pub terms: Vec<String>,
    pub settings: FingerprintSettings,
    pub encoder: String,
    pub scorer: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub created_ms: u64,
    /// `scoring` (pass one: a score and the small vector for each picture),
    /// `detailing` (pass two: the detailed vectors for the top tags) or
    /// `done`.
    pub stage: String,
    /// Pictures in the map, after the size floor.
    pub files: u64,
    /// Of those, scored so far, and passed over (would not decode).
    pub scored: u64,
    pub skipped: u64,
    /// Pictures pass two needs, and how many it has.
    pub detail_files: u64,
    pub detailed: u64,
    /// The lowest score in the high tier and in the mid tier.
    pub high_from: Option<f32>,
    pub mid_from: Option<f32>,
    /// Tags with a fingerprint, and of those, with the detailed one.
    pub tags: u64,
    pub detailed_tags: u64,
}

/// The pictures the builder should do next.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FingerprintNext {
    /// `scoring`, `detailing` or `done`.
    pub stage: String,
    pub files: Vec<FingerprintFile>,
    /// Left in this stage, these included.
    pub left: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FingerprintFile {
    pub id: u32,
    pub sha256: String,
}

/// Pass one's results: each picture's score and its small vector.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FingerprintScores {
    pub items: Vec<FingerprintScore>,
    /// Pictures that would not decode: left out of the map.
    #[serde(default)]
    pub skipped: Vec<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FingerprintScore {
    pub id: u32,
    pub score: f32,
    /// The small vector, as little-endian 16-bit floats in base64.
    pub vector: String,
}

/// One tag in a finished map.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FingerprintTag {
    pub tag: String,
    /// Pictures with the tag, and of those in each tier.
    pub count: u32,
    pub high: u32,
    pub mid: u32,
    pub low: u32,
    /// The tiers with their own fingerprint (the rest use the tag's).
    pub tiers: Vec<String>,
    pub detailed: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DuplicateStats {
    pub pending_pairs: u64,
    pub duplicate_groups: u64,
    pub alternate_groups: u64,
    pub false_positives: u64,
    pub files_with_phash: u64,
}

/// Everything known about one file's relationships.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FileRelationships {
    pub id: u32,
    pub king: u32,
    /// Other members of its duplicate group.
    pub duplicates: Vec<u32>,
    pub alternates: Vec<u32>,
    pub false_positives: Vec<u32>,
    pub potentials: Vec<u32>,
}

// Library

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DomainCount {
    pub service: ServiceInfo,
    pub files: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct MimeCount {
    pub mime: String,
    pub name: String,
    pub files: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct LibraryStats {
    /// Files the library holds: in a local file domain or the trash.
    pub files: u64,
    /// Files in a local file domain (not the trash) still in the inbox.
    pub inbox: u64,
    /// Files in a local file domain (not the trash) and out of the inbox.
    pub archive: u64,
    /// Every file record, including files deleted for good. Hydrus keeps
    /// those so a deleted file is not downloaded again, and so do we.
    pub known_files: u64,
    pub phashes: u64,
    pub tags: u64,
    pub mapping_events: u64,
    pub urls: u64,
    pub thumbnail_codecs: Vec<String>,
    /// Files deleted for good are let back in while this is on (see
    /// `DeletedLetIn`).
    #[serde(default)]
    pub deleted_let_in: bool,
    pub domains: Vec<DomainCount>,
    pub mimes: Vec<MimeCount>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct RebuildResponse {
    pub events_replayed: u64,
    pub tag_bitmaps: u64,
    pub deleted_tag_bitmaps: u64,
    pub file_tag_lists: u64,
    pub domain_bitmaps: u64,
    pub files_indexed: u64,
    pub elapsed_ms: u64,
}

// Access keys

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct AccessKeyInfo {
    /// First eight hex characters, enough to recognise a key without leaking it.
    pub key_prefix: String,
    pub name: String,
    pub permissions: Vec<Permission>,
    pub created_ms: u64,
    #[serde(default)]
    pub role: Role,
    /// What the key may see (`role` says the same as a role, for older
    /// clients).
    #[serde(default)]
    pub sees: Sees,
    /// A key from before keys were bots that stood as staff then and
    /// still does, as this role, until it is made a bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staff: Option<Role>,
    /// The Hyrust Companion extension's key, made by the server.
    #[serde(default)]
    pub companion: bool,
    /// The account the key acts as (an invite key's person, the owner's
    /// first key), by name; none for a key of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

/// Make an invite key: an account for someone, and the key they connect
/// with. The key is shown once.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NewInviteKey {
    pub name: String,
    /// user (the default), moderator, or admin (the owner only).
    #[serde(default)]
    pub role: Option<Role>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct InviteKey {
    pub user_id: u32,
    pub name: String,
    pub access_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SetRoleBody {
    pub role: Role,
}

/// Whose content rules apply to a key or a role of one's own making.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum SeesLevel {
    /// No content rule applies but one naming the key.
    Everything,
    /// What staff see: the rules for everyone but admins apply.
    Staff,
    /// What users see: the rules for users apply too.
    #[default]
    Users,
    /// What guests see: every rule but one naming other keys.
    Guests,
}

impl SeesLevel {
    /// The role whose content rules these are.
    pub fn role(self) -> Role {
        match self {
            SeesLevel::Everything => Role::Admin,
            SeesLevel::Staff => Role::Moderator,
            SeesLevel::Users => Role::User,
            SeesLevel::Guests => Role::Guest,
        }
    }

    /// What someone with `role` sees.
    pub fn of(role: Role) -> SeesLevel {
        match role {
            Role::Owner | Role::Admin => SeesLevel::Everything,
            Role::Moderator => SeesLevel::Staff,
            Role::User | Role::Bot => SeesLevel::Users,
            Role::Guest | Role::Unverified => SeesLevel::Guests,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SeesLevel::Everything => "everything",
            SeesLevel::Staff => "what staff see",
            SeesLevel::Users => "what users see",
            SeesLevel::Guests => "what guests see",
        }
    }
}

/// What a key, or a role of one's own making, may see: whose content
/// rules apply, and tags of its own whose files it never sees.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Sees {
    #[serde(default)]
    pub level: SeesLevel,
    /// Files carrying any of these tags are hidden too.
    #[serde(default)]
    pub hide: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SetSeesBody {
    pub sees: Sees,
}

/// How much the server writes to its log, least to most. Verbose and
/// everything are the owner's alone, to set and to read: they show the
/// workings an attacker would look for.
pub const LOG_LEVELS: [&str; 5] = ["errors", "warnings", "info", "verbose", "everything"];

/// The first of [`LOG_LEVELS`] that only the owner sets or reads.
pub const OWNER_LOG_LEVEL: usize = 3;

/// The server's recent log, from its memory (the newest last), and the
/// level it writes at.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ServerLog {
    pub level: String,
    pub lines: Vec<String>,
    /// The caller may read and set verbose and everything (the owner).
    pub owner: bool,
}

/// The level the server writes its log at, one of [`LOG_LEVELS`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct LogLevelBody {
    pub level: String,
}

/// What a key may do, set anew.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SetPermissionsBody {
    pub permissions: Vec<Permission>,
}

/// A role of the library's own making, for accounts. It stands at a
/// built-in role's rank (`base`: user, moderator or admin), which decides
/// whom it may manage; what it may do, which pages it may open and what it
/// may see are its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct CustomRole {
    /// 0 for a new one.
    #[serde(default)]
    pub id: u32,
    pub name: String,
    /// Its colour, `#rrggbb`, shown on its holders' names; none: no colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<String>,
    pub base: Role,
    pub permissions: Vec<Permission>,
    /// The booru pages it may open; none: those its rank may.
    #[serde(default)]
    pub pages: Option<Vec<String>>,
    /// What it sees; none: what its rank sees.
    #[serde(default)]
    pub sees: Option<Sees>,
}

/// The roles of one's own making, and what there is to choose from.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct RolesInfo {
    pub roles: Vec<CustomRole>,
    /// The booru's pages: id and name.
    pub pages: Vec<(String, String)>,
    /// Whether the caller may make and change roles.
    pub may_edit: bool,
}

/// Give an account a role of one's own making, or (none) take it away:
/// the account keeps the role's rank as its built-in role.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SetCustomRoleBody {
    #[serde(default)]
    pub role: Option<u32>,
}

// Content rules: tags whose files some keys never see.

/// Who a content rule applies to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum RuleScope {
    /// Users and guests: everyone but staff (moderators, admins, owner).
    Users,
    /// Everyone but admins and the owner.
    NonAdmins,
    /// Guests only: people browsing the booru without signing in.
    Guests,
    /// These keys only, by prefix.
    Keys { prefixes: Vec<String> },
}

/// Files carrying any of these tags (as displayed, so siblings and parents
/// count) are invisible to the keys in scope: searches skip them, and their
/// details, thumbnails and bytes answer not found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ContentRule {
    pub id: u64,
    pub name: String,
    pub tags: Vec<String>,
    pub scope: RuleScope,
}

// Accounts

/// The owner's (and admins') account settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct AccountSettings {
    /// People not signed in may browse the booru (filtered by the content
    /// rules for guests). The management API never opens to guests.
    pub guest_browse: bool,
    /// Anyone may sign up and is a user at once.
    pub signup_open: bool,
    /// Sign-ups wait for a moderator (or above) to approve them.
    pub signup_approval: bool,
    /// A valid invite code makes the account at once, skipping approval.
    pub signup_invites: bool,
    /// How long a sign-in lasts.
    pub session_days: u32,
    /// The least role that may accept or deny requests for a subscription.
    pub request_role: Role,
    /// Accounts that may as well, whatever their role (ids).
    pub request_users: Vec<u32>,
    /// The least role that may review reported posts.
    pub report_role: Role,
    /// Accounts that may as well, whatever their role (ids).
    pub report_users: Vec<u32>,
}

impl Default for AccountSettings {
    fn default() -> Self {
        Self {
            guest_browse: true,
            signup_open: false,
            signup_approval: true,
            signup_invites: true,
            session_days: 30,
            request_role: Role::Moderator,
            request_users: Vec::new(),
            report_role: Role::Moderator,
            report_users: Vec::new(),
        }
    }
}

/// An account with reports waiting to be looked at.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ReportUser {
    pub user: u32,
    pub user_name: String,
    /// Posts it has reported that nobody has dealt with yet.
    pub count: u32,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub newest_ms: u64,
}

/// One post an account reported.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ReportedPost {
    pub file: u32,
    /// What the account wrote, if anything.
    pub reason: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub at_ms: u64,
    /// The file's content hash, for a link to it.
    pub sha256: String,
    pub mime: String,
    /// The tags of the post the account named as the trouble.
    pub tags: Vec<String>,
}

/// What to do with reported posts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "lowercase")]
pub enum ReportAction {
    /// Send the posts to the trash: gone for everyone.
    Remove,
    /// Hide the posts from the account that reported them, and nobody else.
    Blacklist,
    /// Hide every post with the given tags from the account that reported
    /// these, and nobody else; the reports are settled.
    BlockTags,
    /// Leave the posts as they are and clear the reports.
    Dismiss,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ResolveReportsBody {
    pub files: Vec<u32>,
    pub action: ReportAction,
    /// For `BlockTags`: the tags to hide from the account.
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NewReport {
    #[serde(default)]
    pub reason: String,
    /// Which of the post's tags are the trouble: one at least.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// A line of the audit log: what was done, by whom, and whether it can be
/// (or has been) undone.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct AuditEntry {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub at_ms: u64,
    pub actor: String,
    /// What kind of change: `reports`, `accounts`, `requests`.
    pub kind: String,
    pub summary: String,
    pub can_undo: bool,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub undone_ms: Option<u64>,
    pub undone_by: Option<String>,
}

// Presence and messages (an experiment: the shapes may change)

/// What someone chose to show of themselves. `Auto`: online while they
/// use the server, away after a while, offline once they have gone.
/// `Invisible`: offline to everyone else, whatever they are doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "lowercase")]
pub enum PresenceChoice {
    #[default]
    Auto,
    Away,
    Busy,
    Invisible,
}

/// How someone is, as others see it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "lowercase")]
pub enum PresenceStatus {
    Online,
    Away,
    Busy,
    #[default]
    Offline,
}

/// One account's presence (`GET /api/presence`). `last_seen_ms` is none
/// for someone invisible, or never seen.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct PresenceInfo {
    pub user_id: u32,
    pub name: String,
    pub status: PresenceStatus,
    /// A few words they set ("back at six").
    pub note: String,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub last_seen_ms: Option<u64>,
    /// Only in one's own: what one chose.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choice: Option<PresenceChoice>,
}

/// Who may open a booru page: the lowest role (`GET`/`PUT /api/access`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct PageRule {
    pub page: String,
    pub role: Role,
    /// What the page is, from the server; ignored when sent.
    #[serde(default)]
    pub label: String,
}

/// An experiment, on or off for everyone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FeatureRule {
    pub id: String,
    pub on: bool,
    /// Its name and what it does, from the server; ignored when sent.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub about: String,
}

/// Which roles open which booru pages, which experiments are on, and the
/// lowest role that may change these (admin or owner).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct AccessRules {
    pub pages: Vec<PageRule>,
    pub features: Vec<FeatureRule>,
    pub editors: Role,
}

/// The rules, and what they mean for whoever asked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct AccessInfo {
    pub rules: AccessRules,
    /// The pages they may open.
    pub open: Vec<String>,
    /// Whether they may change the rules.
    pub may_edit: bool,
}

/// `PUT /api/me/presence`: what to change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct PresencePatch {
    pub choice: Option<PresenceChoice>,
    pub note: Option<String>,
}

/// One direct message.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct MessageInfo {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub from: u32,
    pub to: u32,
    pub body: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub sent_ms: u64,
    /// When the one it was sent to read it.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub read_ms: Option<u64>,
}

/// A conversation with someone, as the list of them shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct ConversationInfo {
    pub with: u32,
    pub name: String,
    pub last: Option<MessageInfo>,
    pub unread: u32,
}

/// `POST /api/messages/{user}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NewMessage {
    pub body: String,
}

/// What an account keeps about itself and its view of the booru.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct UserProfile {
    /// A few words about oneself, shown on the user page.
    pub bio: String,
    /// Searches (one per line, the booru's syntax) whose posts this
    /// account does not want to see.
    pub blacklist: Vec<String>,
    /// Searches this account follows: new posts they catch make its feed.
    pub follows: Vec<String>,
    /// When the feed was last looked at.
    pub follows_seen_ms: u64,
    pub has_avatar: bool,
}

/// A change to a profile: what is left out stays.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct ProfilePatch {
    pub bio: Option<String>,
    pub blacklist: Option<Vec<String>>,
    pub follows: Option<Vec<String>>,
    pub follows_seen_ms: Option<u64>,
}

/// An account's named list of files, in the order they were added.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct CollectionInfo {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub owner: u32,
    pub owner_name: String,
    pub name: String,
    pub description: String,
    /// Others may see it (only the files they may see themselves).
    pub public: bool,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub created_ms: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub updated_ms: u64,
    pub files: Vec<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct CollectionBody {
    pub name: Option<String>,
    pub description: Option<String>,
    pub public: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum SubRequestStatus {
    #[default]
    Pending,
    Accepted,
    Denied,
}

/// Someone's request that the library subscribe to something.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SubRequestInfo {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub user: u32,
    pub user_name: String,
    /// The site, as the person named it (a host or a site's name).
    pub site: String,
    /// What to subscribe to there: an artist, a tag, a search.
    pub query: String,
    pub note: String,
    pub status: SubRequestStatus,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub created_ms: u64,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub decided_ms: Option<u64>,
    pub decided_by: Option<String>,
    /// What the decider told the person, if anything.
    pub reply: String,
    /// The subscription made for it, when accepted with one.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub subscription: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct NewSubRequest {
    pub site: String,
    pub query: String,
    pub note: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct SubRequestDecision {
    pub accept: bool,
    pub reply: String,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub subscription: Option<u64>,
}

/// One place an account is signed in: a row of its own "devices" list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SessionInfo {
    /// Names the session for ending it. Not the token: it cannot sign in.
    pub id: String,
    /// What signed in, as it named itself or as its User-Agent said.
    pub device: String,
    /// The address it signed in from, when the server knew it.
    pub address: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub created_ms: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub last_seen_ms: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub expires_ms: u64,
    /// The session that asked for the list.
    pub current: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct UserInfo {
    pub id: u32,
    pub name: String,
    pub role: Role,
    pub status: UserStatus,
    pub source: UserSource,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub created_ms: u64,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub last_login_ms: Option<u64>,
    pub invite: Option<String>,
    pub has_password: bool,
    /// The highest role of the library's own making the account holds,
    /// if any: the one that decides (kept for older apps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_role: Option<u32>,
    /// Every role of the library's own the account holds, highest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_roles: Vec<u32>,
}

/// The roles an account holds, set anew.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SetRolesBody {
    pub roles: Vec<u32>,
}

/// Every role, in its new order, highest first.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct RoleOrderBody {
    pub order: Vec<u32>,
}

/// Keeping someone out: a kick (meant to be short) or a ban. Both end the
/// account's sessions and refuse it, and the addresses named, until the
/// time is up or the block is lifted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "lowercase")]
pub enum BlockKind {
    #[default]
    Kick,
    Ban,
}

/// A kick or ban, as the staff see it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BlockInfo {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub kind: BlockKind,
    /// The account kept out, if the block names one.
    pub user: Option<u32>,
    pub user_name: Option<String>,
    /// Addresses kept out: single addresses or ranges (`203.0.113.0/24`).
    pub addresses: Vec<String>,
    pub reason: String,
    pub by: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub created_ms: u64,
    /// When it ends by itself; none for a permanent one.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub until_ms: Option<u64>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub lifted_ms: Option<u64>,
    pub lifted_by: Option<String>,
    /// Still keeping someone out: not lifted and not run out.
    pub active: bool,
}

/// What to block. An account, addresses, or both.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct NewBlock {
    pub kind: BlockKind,
    pub user: Option<u32>,
    /// Addresses or ranges to keep out as well.
    pub addresses: Vec<String>,
    /// Also keep out the addresses the account has lately connected from.
    pub with_addresses: bool,
    /// How long, in minutes; none for permanent.
    pub minutes: Option<u32>,
    pub reason: String,
}

/// What somebody who is kept out is told.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Blocked {
    pub kind: BlockKind,
    pub reason: String,
    /// When it ends; none for a permanent one.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub until_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct InviteInfo {
    pub code: String,
    pub created_by: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub created_ms: u64,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub expires_ms: Option<u64>,
    pub max_uses: Option<u32>,
    pub uses: u32,
    pub note: String,
    /// Not expired and not used up.
    pub usable: bool,
    /// The accounts that signed up with this code and are still here.
    #[serde(default)]
    pub used_by: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct NewInvite {
    /// None: unlimited.
    pub max_uses: Option<u32>,
    /// None: never expires.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub expires_ms: Option<u64>,
    pub note: String,
}

/// Which groups (from a proxy header or an OpenID Connect claim) make
/// which role. The highest match wins; nobody becomes owner this way.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct RoleMap {
    pub admins: Vec<String>,
    pub moderators: Vec<String>,
    pub users: Vec<String>,
    /// Refuse people in none of the groups above (otherwise they are users).
    pub require_group: bool,
}

/// A reverse proxy that has already signed people in (Authelia,
/// Authentik's forward auth, oauth2-proxy, Tailscale Serve) names them in
/// headers. Only requests from `trusted` addresses are believed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct ProxyIdentity {
    pub enabled: bool,
    /// Addresses or CIDR ranges the proxy connects from.
    pub trusted: Vec<String>,
    pub user_header: String,
    pub groups_header: String,
    pub roles: RoleMap,
}

impl Default for ProxyIdentity {
    fn default() -> Self {
        Self {
            enabled: false,
            trusted: vec!["127.0.0.1".into(), "::1".into()],
            user_header: "Remote-User".into(),
            groups_header: "Remote-Groups".into(),
            roles: RoleMap::default(),
        }
    }
}

/// Sign-in through an OpenID Connect provider (Authentik, Keycloak,
/// Authelia, Zitadel, Google, …).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct OidcIdentity {
    pub enabled: bool,
    /// The provider's issuer URL (its discovery document is read from
    /// `<issuer>/.well-known/openid-configuration`).
    pub issuer: String,
    pub client_id: String,
    /// Write-only: sent empty when read; an empty value on save keeps the
    /// stored one.
    pub client_secret: String,
    /// Read-only: whether a secret is stored.
    pub has_secret: bool,
    pub scopes: String,
    /// Which claim names the account (`preferred_username`, `email`, …).
    pub username_claim: String,
    /// Which claim lists groups or roles.
    pub groups_claim: String,
    pub roles: RoleMap,
    /// The sign-in button's words.
    pub label: String,
    /// How people reach this server (`https://hyrust.example.net`); the
    /// provider sends them back to `<public_url>/api/v1/auth/oidc/callback`,
    /// which is the redirect URI to register with it.
    pub public_url: String,
    /// How people reach the booru (`https://booru.example.net`), when it
    /// offers single sign-on too: register `<booru_url>/auth/oidc/callback`
    /// as a second redirect URI.
    pub booru_url: String,
    /// Extra CA certificates (PEM) for a provider with a private CA.
    pub ca_pem: String,
}

impl Default for OidcIdentity {
    fn default() -> Self {
        Self {
            enabled: false,
            issuer: String::new(),
            client_id: String::new(),
            client_secret: String::new(),
            has_secret: false,
            scopes: "openid profile email groups".into(),
            username_claim: "preferred_username".into(),
            groups_claim: "groups".into(),
            roles: RoleMap::default(),
            label: "Sign in with SSO".into(),
            public_url: String::new(),
            booru_url: String::new(),
            ca_pem: String::new(),
        }
    }
}

/// Another service allowed to push accounts and roles (`POST
/// /accounts/sync`) with the access key whose prefix is given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SyncSource {
    pub name: String,
    pub key_prefix: String,
    /// The highest role it may give (admin at most).
    pub max_role: Role,
}

/// Where accounts may come from besides signing up here. The owner's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct IdentitySettings {
    pub proxy: ProxyIdentity,
    pub oidc: OidcIdentity,
    pub sync: Vec<SyncSource>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SyncUser {
    pub name: String,
    pub role: Role,
    #[serde(default)]
    pub disabled: bool,
    /// In place of the role's permissions (capped by the source's role).
    #[serde(default)]
    pub permissions: Option<Vec<Permission>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SyncRequest {
    /// The source's name as configured.
    pub source: String,
    pub users: Vec<SyncUser>,
    /// Remove this source's accounts that are not in `users`.
    #[serde(default)]
    pub prune: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SyncReport {
    pub created: u32,
    pub updated: u32,
    pub removed: u32,
    /// Names refused, with why.
    pub skipped: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SignupOutcome {
    pub user: UserInfo,
    /// Waiting for approval; signing in works once approved.
    pub pending: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ContentRules {
    #[serde(default)]
    pub rules: Vec<ContentRule>,
}

/// Files the keys in scope may see but not tag: those with a url at one of
/// these sites (`e621.net` covers its subdomains), or carrying any of
/// these tags as displayed. For keeping an AI tagger off files that came
/// tagged, or that were tagged by hand.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TaggingRule {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub sites: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Subscription ids: files a check of one of these brought in.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "Array<number>"))]
    pub subscriptions: Vec<u64>,
    pub scope: RuleScope,
}

/// `POST /tagging-rules/clear-ai-tags`: take the tags a model applied off
/// the files from these sites or carrying these tags. Tags people or
/// downloaders applied stay. With `dry_run` nothing changes and the answer
/// is what would.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ClearAiTagsBody {
    #[serde(default)]
    pub sites: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Subscription ids: files a check of one of these brought in.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "Array<number>"))]
    pub subscriptions: Vec<u64>,
    #[serde(default)]
    pub dry_run: bool,
    /// A tag service (name or id): take every tag in it off the matched
    /// files, whoever applied it, instead of only model-applied tags. For
    /// a tagger that wrote to a service of its own.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub service: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ClearAiTagsResponse {
    /// Matched files with at least one tag to remove.
    pub files: u32,
    /// Tags on them: removed, or that would be.
    pub tags: u32,
}

/// `PUT /import/deleted`: whether imports and downloads started from now on
/// bring back files that were deleted for good. Off, they are left out.
/// Subscriptions never do: they would bring back all that was weeded out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DeletedLetIn {
    pub enabled: bool,
}

/// `POST /files/download-again`: what came of asking for files deleted for
/// good to be downloaded again.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DownloadAgain {
    /// The job that downloads them; none when no file had a link.
    pub job: Option<JobInfo>,
    /// Files with no link kept, so nowhere to download them from.
    pub without_link: u32,
    /// Files that are in the library or its trash, so not downloaded.
    pub still_here: u32,
}

/// Whether downloads are tagged with the site they came from (`source:e621`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SourceTags {
    pub enabled: bool,
}

/// A site whose files already in the library lack its `source:` tag.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SourceTagSite {
    /// As in the tag: `e621` for `source:e621`.
    pub site: String,
    /// Files from it without the tag.
    pub files: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SourceTagsMissing {
    pub sites: Vec<SourceTagSite>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SourceTagsApplyBody {
    /// The sites to tag the files of, as `SourceTagSite::site`.
    pub sites: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SourceTagsApplied {
    /// Files that gained a tag.
    pub files: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TaggingRules {
    #[serde(default)]
    pub rules: Vec<TaggingRule>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct CreateKeyBody {
    pub name: String,
    /// Permission names, Hydrus ids, or "all".
    #[serde(default)]
    pub permissions: Vec<String>,
    /// What it may see, as a role (older clients): admin, moderator or
    /// user (the default). `sees` wins when both are given.
    #[serde(default)]
    pub role: Option<Role>,
    /// What it may see.
    #[serde(default)]
    pub sees: Option<Sees>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct CreateKeyResponse {
    pub access_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct RevokeResponse {
    pub revoked: bool,
}

impl From<&hyrust_core::ServiceRecord> for ServiceInfo {
    fn from(s: &hyrust_core::ServiceRecord) -> Self {
        Self {
            id: s.id.raw(),
            kind: format!("{:?}", s.kind),
            name: s.name.clone(),
            key: hyrust_core::hash::encode_hex(&s.key),
        }
    }
}

// Tag lists over sets of files

/// A tag with how many of the files in question carry it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TagCount {
    pub tag: String,
    pub count: u64,
}

/// Tags of a set of files (a page or a selection), most common first.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TagsSummaryBody {
    pub ids: Vec<u32>,
    /// Tag service id, key or name; omitted or "all" means all known tags.
    pub service: Option<String>,
    pub limit: Option<usize>,
    /// Display tags (siblings collapsed, parents added) rather than the
    /// tags as stored.
    #[serde(default)]
    pub display: bool,
}

/// The same tag edit applied to many files.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TagsBatchBody {
    pub ids: Vec<u32>,
    /// Tag service to write to. Defaults to "my tags".
    pub service: Option<String>,
    #[serde(default)]
    pub add: Vec<String>,
    #[serde(default)]
    pub remove: Vec<String>,
    /// "ai" marks the added tags as applied by a model.
    #[serde(default)]
    pub source: Option<String>,
}

// Background jobs

/// Options shared by the import job kinds; stored as the job's params.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ImportJobParams {
    #[serde(default)]
    pub tags: Vec<String>,
    pub tag_service: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub allow_deleted: bool,
    /// Gallery jobs: the gallery url generator (name or key) and the query.
    pub gug: Option<String>,
    pub query: Option<String>,
    /// Gallery jobs: stop queueing posts after this many (0 = no limit).
    #[serde(default)]
    pub file_limit: u32,
    /// Service parsed tags are written to. Defaults to "downloader tags".
    pub parsed_tag_service: Option<String>,
    /// Subscription checks: which subscription and query this job serves.
    pub subscription: Option<u64>,
    pub query_index: Option<u32>,
    /// Network route (see `NetworkSettings.routes`) every request of this
    /// job leaves through. None: the route matched by domain, else the
    /// default.
    #[serde(default)]
    pub route: Option<String>,
    /// A browser's send of a post page: the files it showed there. They
    /// are taken if the page's downloader cannot get the post (a site
    /// that hides it from anyone not signed in).
    #[serde(default)]
    pub seen_files: Vec<String>,
    /// The page's title, for those files.
    #[serde(default)]
    pub seen_title: Option<String>,
    /// A browser's send that wants the original looked for first: the
    /// image's address, asked of SauceNAO. A post it names on a site with
    /// a downloader is taken in place of what was sent. Cleared once
    /// asked.
    #[serde(default)]
    pub find_original: Option<String>,
    /// The site the browser was on (`x.com`). When no original is found
    /// the files get the tag `source:<site>`.
    #[serde(default)]
    pub seen_site: Option<String>,
}

// Subscriptions

/// One query of a subscription with its check state.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SubscriptionQuery {
    pub text: String,
    /// Shown instead of the text when set.
    #[serde(default)]
    pub name: String,
    /// Extra tags for this query's files, on top of the subscription's.
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Paused by the user: not checked until resumed.
    #[serde(default)]
    pub paused: bool,
    /// Found nothing new for the whole death window: not checked again
    /// until "check now" revives it.
    #[serde(default)]
    pub dead: bool,
    /// Files found in the velocity window, and the window's length, from
    /// which the automatic check period is derived.
    #[serde(default)]
    pub velocity_files: u32,
    #[serde(default)]
    pub velocity_window_secs: u64,
    pub last_check_ms: Option<u64>,
    pub next_check_ms: Option<u64>,
    pub last_job_id: Option<u64>,
    #[serde(default)]
    pub last_new_files: u32,
    /// When a check last added a file.
    #[serde(default)]
    pub last_new_file_ms: Option<u64>,
    #[serde(default)]
    pub last_status: String,
    /// How many post urls this query has seen so far.
    #[serde(default)]
    pub seen: u64,
}

/// A finished or running check, newest first.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SubscriptionRun {
    pub started_ms: u64,
    pub finished_ms: Option<u64>,
    pub query: String,
    pub job_id: u64,
    pub new_files: u32,
    pub status: String,
    /// Why a failed check failed: the job's error, or the first item's.
    #[serde(default)]
    pub error: Option<String>,
    /// A failed check someone has cleared from "needs attention".
    #[serde(default)]
    pub cleared: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SubscriptionInfo {
    pub id: u64,
    pub name: String,
    /// Gallery url generator name or key.
    pub gug: String,
    pub queries: Vec<SubscriptionQuery>,
    pub check_period_secs: u64,
    /// Files to take on a query's first check (0 = all).
    pub initial_file_limit: u32,
    /// Files to take on later checks (0 = all).
    pub periodic_file_limit: u32,
    pub paused: bool,
    /// Tags and import options applied to every file.
    pub params: ImportJobParams,
    pub created_ms: u64,
    pub updated_ms: u64,
    #[serde(default)]
    pub history: Vec<SubscriptionRun>,
}

/// Create or replace a subscription. Queries are matched to existing ones
/// by text so their state survives edits.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SubscriptionBody {
    pub name: String,
    pub gug: String,
    #[serde(default)]
    pub queries: Vec<QueryBody>,
    /// Seconds between checks of each query; 0 (the default) means
    /// automatic: derived from how many files the query has been finding,
    /// Hydrus style (see `hyrust-library/src/subscriptions.rs`).
    #[serde(default = "default_period")]
    pub check_period_secs: u64,
    #[serde(default = "default_initial")]
    pub initial_file_limit: u32,
    #[serde(default = "default_periodic")]
    pub periodic_file_limit: u32,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub params: ImportJobParams,
}

fn default_period() -> u64 {
    0
}

/// One query of a subscription as the client sends it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct QueryBody {
    pub text: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub paused: bool,
}

fn default_initial() -> u32 {
    100
}

fn default_periodic() -> u32 {
    100
}

/// One gallery url generator as the UI lists it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GugInfo {
    pub key: String,
    pub name: String,
    pub initial_search_text: String,
    pub example_search_text: String,
    pub example_url: String,
    pub functional: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DownloadersInfo {
    pub url_classes: u32,
    pub parsers: u32,
    pub gugs: Vec<GugInfo>,
}

/// Import Hydrus downloader objects: the JSON text of an object, a list of
/// objects, or a network domain manager.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ImportDownloadersBody {
    pub json: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ImportDownloadersResponse {
    pub imported: u32,
    pub downloaders: DownloadersInfo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct JobInfo {
    pub id: u64,
    pub kind: JobKind,
    pub name: String,
    pub state: JobState,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub total: u32,
    pub done: u32,
    pub skipped: u32,
    pub failed: u32,
    /// Files the job added to the library: what "new" means. Done items
    /// also include gallery pages.
    #[serde(default)]
    pub files: u32,
    pub error: Option<String>,
    pub params: ImportJobParams,
}

impl From<&hyrust_core::JobRecord> for JobInfo {
    fn from(j: &hyrust_core::JobRecord) -> Self {
        Self {
            id: j.id,
            kind: j.kind,
            name: j.name.clone(),
            state: j.state,
            created_ms: j.created_ms,
            updated_ms: j.updated_ms,
            total: j.total,
            done: j.done,
            skipped: j.skipped,
            failed: j.failed,
            files: j.files,
            error: j.error.clone(),
            params: serde_json::from_str(&j.params).unwrap_or_default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct JobItemInfo {
    pub index: u32,
    pub source: String,
    pub status: JobItemStatus,
    pub note: String,
    pub file_id: Option<u32>,
    pub attempts: u32,
    pub updated_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct JobItemsResponse {
    pub items: Vec<JobItemInfo>,
    pub total: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct JobLogLineInfo {
    pub seq: u32,
    pub time_ms: u64,
    pub level: LogLevel,
    pub text: String,
}

/// Queue an import job. `urls` for `import_urls`, `paths` for `import_paths`
/// (directories are expanded on the daemon).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct CreateJobBody {
    pub kind: JobKind,
    pub name: Option<String>,
    #[serde(default)]
    pub urls: Vec<String>,
    #[serde(default)]
    pub paths: Vec<PathBuf>,
    #[serde(default, flatten)]
    pub params: ImportJobParams,
}

/// `POST /import/web`: what a browser sends for "send to Hyrust". The
/// daemon chooses how to fetch it: a page it has a downloader for is
/// parsed (original file, tags, sources); anything else is downloaded
/// from the image urls, with the page recorded as each file's source.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct WebSendBody {
    /// The page the browser was on.
    #[serde(default)]
    pub page: Option<String>,
    /// One image: the link it sits in, if any (a thumbnail's post page).
    #[serde(default)]
    pub link: Option<String>,
    /// Image (or video) urls: the one clicked, or those found on the page.
    #[serde(default)]
    pub images: Vec<String>,
    /// The whole page was sent, not one image.
    #[serde(default)]
    pub whole_page: bool,
    /// The page's title, for the job's name.
    #[serde(default)]
    pub title: Option<String>,
    /// Tags for the files, on top of any a downloader parses.
    #[serde(default)]
    pub tags: Vec<String>,
    /// One image: ask SauceNAO for the post it comes from first, and take
    /// that (the original, with its tags) when Hyrust has a downloader
    /// for it. Otherwise what was sent is taken, tagged `source:<site>`.
    #[serde(default)]
    pub find_original: bool,
}

/// Which of some addresses Hyrust has a downloader for
/// (`POST /import/web/plan`): the companion extension asks before it
/// follows a page's thumbnails itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct WebPlanBody {
    pub urls: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct WebPlanResponse {
    /// For each address, in order: `gallery` (a listing a downloader
    /// reads), `post` (a post page it parses), `file` (a file it downloads
    /// as it is) or null (nothing it knows).
    pub kinds: Vec<Option<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct WebSendResponse {
    pub job: JobInfo,
    /// How it is fetched: `post` or `gallery` (a downloader parses the
    /// page) or `images` (the urls sent are downloaded as they are).
    pub mode: String,
    /// How many items the job starts with.
    pub count: u32,
    /// Of those, how many are in the library already under the same url
    /// (`images` mode). Others may still turn out to be known files once
    /// downloaded; the job's `skipped` says so when it is done.
    #[serde(default)]
    pub known: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DeletedResponse {
    pub deleted: bool,
}

// Pages
//
// A page is a search with its own name and query. Pages live in the library
// so every client (the web UI on any device, an external viewer, an agent)
// sees the same tabs.

/// The query a page shows. Mirrors `SearchRequest` without paging.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct PageQuery {
    /// Inbox, archive or both; the terms narrow within it. None on pages
    /// saved before scopes, which held the inbox as a system:inbox term.
    #[serde(default)]
    pub scope: Option<InboxScope>,
    #[serde(default)]
    pub terms: Vec<String>,
    #[serde(default)]
    pub file_domain: Option<String>,
    #[serde(default)]
    pub tag_domain: Option<String>,
    #[serde(default)]
    pub sort: String,
    #[serde(default)]
    pub descending: bool,
    #[serde(default)]
    pub seed: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct PageInfo {
    pub id: String,
    /// Tab position, lowest first.
    pub position: u32,
    /// "search", "downloader", "subscriptions", "stats", "keys", …
    pub kind: String,
    pub name: String,
    pub query: PageQuery,
    pub updated_ms: u64,
}

/// Create or replace a page.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct PageBody {
    pub position: u32,
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub query: PageQuery,
}

/// A slice of a page's files in the page's sort.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct PageFilesResponse {
    pub total: u64,
    pub offset: usize,
    pub ids: Vec<u32>,
    pub files: Vec<FileSummary>,
}

// Events
//
// Every change to the library is announced on `GET /events` as it is
// committed, so interfaces and external viewers never need to poll, copy or
// lock anything: they read through the API and update when told to.

/// What a file-level change touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum ChangedField {
    Tags,
    Inbox,
    Domain,
    Urls,
    Notes,
    Ratings,
    /// Import time changed (arranging).
    Times,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Change {
    /// Files imported (new, or re-admitted after a deletion).
    FilesAdded { ids: Vec<u32> },
    FilesChanged { ids: Vec<u32>, field: ChangedField },
    /// Files permanently deleted.
    FilesPurged { ids: Vec<u32> },
    PageChanged { id: String },
    PageDeleted { id: String },
    JobChanged { id: u64 },
    SubscriptionChanged { id: u64 },
    /// Routes, cookies, headers or the FlareSolverr address changed.
    NetworkChanged,
    /// The content rules or a key's role changed.
    ContentRulesChanged,
    /// Accounts, invites or the sign-up settings changed.
    AccountsChanged,
    /// A request for a subscription was made, decided or withdrawn.
    RequestsChanged,
    /// A post was reported, or reports were dealt with.
    ReportsChanged,
    /// A line was added to the audit log, or one was undone.
    AuditChanged,
    /// Potential pairs, duplicate groups, alternates or false positives changed.
    DuplicatesChanged,
    /// A tag service's siblings or parents changed.
    TagRulesChanged { service: u16 },
    /// Whether files deleted for good are let back in was switched.
    ImportsChanged,
    IndexRebuilt,
    /// Something to tell the person: a toast in every open app.
    Notice { notice: NoticeInfo },
    /// Notices were read, dismissed or cleared.
    NoticesChanged,
    /// Games in Nexus were added, changed or removed.
    GamesChanged { ids: Vec<u64> },
    /// Nexus's queue on the server changed (a task added, moved, or a
    /// running one's progress).
    NexusTasksChanged,
    /// Stories in Vellum were saved, changed or removed (or its authors
    /// or reader looks changed: `ids` empty).
    StoriesChanged { ids: Vec<u64> },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum NoticeKind {
    #[default]
    Info,
    Success,
    Warn,
    Danger,
}

/// `POST /notices`: a notice for everyone looking at the app. `title` and
/// `body` take the notice markup (`<b>`, `<good>`, `<warn>`, `<bad>`,
/// `<tag>`, `<c=#hex>`, ...; see the app's RichText).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NoticeBody {
    #[serde(default)]
    pub kind: NoticeKind,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    /// How long the toast stays, in ms. Absent: a short while. 0: until
    /// dismissed.
    #[serde(default)]
    pub ttl_ms: Option<u64>,
    /// A stable id replaces an earlier notice with the same id (progress).
    #[serde(default)]
    pub id: Option<String>,
}

/// A notice the daemon keeps (`GET /notices`, newest first) until it is
/// dismissed or pushed out by newer ones.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NoticeInfo {
    #[serde(default)]
    pub id: u64,
    pub kind: NoticeKind,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    /// How long the toast stays: absent a short while, 0 until dismissed.
    #[serde(default)]
    pub ttl_ms: Option<u64>,
    /// Who raised it: the key's name, or the client it announced.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub at_ms: u64,
    /// Seen in the panel (or its toast dismissed).
    #[serde(default)]
    pub read: bool,
    /// The job it reports on, for an "open" action.
    #[serde(default)]
    pub job: Option<u64>,
    /// The caller's stable key, so a later notice replaces this one.
    #[serde(default)]
    pub key: Option<String>,
}

/// `POST /notices/read`: these ids, or all of them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NoticesReadBody {
    #[serde(default)]
    pub ids: Vec<u64>,
    #[serde(default)]
    pub all: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct LibraryEvent {
    /// Increases by one per event while the daemon runs.
    pub seq: u64,
    pub at_ms: u64,
    /// The `client` the request that caused the change identified itself
    /// with, so a client can skip echoes of its own writes.
    #[serde(default)]
    pub client: Option<String>,
    pub change: Change,
}

// Activity
//
// Time series for the statistics page: what happened per day over a
// window, and how the library grew month by month since the first import.

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TimelineSeries {
    pub name: String,
    pub values: Vec<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GrowthPoint {
    /// First millisecond of the month (UTC).
    pub month_ms: u64,
    pub imported: u64,
    /// Files imported up to and including this month.
    pub cumulative: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BytesByKind {
    pub name: String,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct LibraryActivity {
    /// Start of the first daily bucket (UTC midnight), ms.
    pub from_ms: u64,
    pub bucket_ms: u64,
    pub days: u32,
    /// Daily series: imported, trashed, purged, tag_events, games_added,
    /// stories_added.
    pub daily: Vec<TimelineSeries>,
    pub growth: Vec<GrowthPoint>,
    pub bytes_total: u64,
    pub bytes_by_kind: Vec<BytesByKind>,
    pub largest_file_bytes: u64,
    pub oldest_import_ms: Option<u64>,
    pub newest_import_ms: Option<u64>,
    pub files_with_urls: u64,
    pub files_with_notes: u64,
    pub ratings: u64,
    pub deletions: u64,
    pub duplicate_groups: u64,
    pub subscriptions: u64,
    pub jobs: u64,
    pub pages: u64,
    /// The games and stories beside the files, as the caller may see them.
    /// None from a daemon older than this.
    #[serde(default)]
    pub content: Option<ContentStats>,
}

/// One row of a breakdown: a name and how many.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NameCount {
    pub name: String,
    pub count: u64,
}

/// Nexus's games, counted for the statistics page.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameStats {
    pub games: u64,
    /// Installed on a PC.
    pub installed: u64,
    /// With an archive or an unpacked folder kept on the server.
    pub kept: u64,
    /// Archives kept (saves apart), and their size.
    pub archives: u64,
    pub archive_bytes: u64,
    /// The unpacked folders kept, and their size.
    pub folders: u64,
    pub folder_bytes: u64,
    pub played: u64,
    pub play_seconds: u64,
    pub favourites: u64,
    pub rated: u64,
    /// Whose site offers a version other than yours.
    pub updates: u64,
    /// By engine, most first.
    pub engines: Vec<NameCount>,
    pub oldest_ms: Option<u64>,
    pub newest_ms: Option<u64>,
}

/// Vellum's stories, counted for the statistics page.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StoryStats {
    pub stories: u64,
    pub chapters: u64,
    pub words: u64,
    pub authors: u64,
    pub read: u64,
    /// Begun and not finished: a place kept.
    pub started: u64,
    pub favourites: u64,
    /// By the site they came from, most first.
    pub sites: Vec<NameCount>,
    /// By rating, most first.
    pub ratings: Vec<NameCount>,
    pub oldest_ms: Option<u64>,
    pub newest_ms: Option<u64>,
}

/// What the library holds besides files.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ContentStats {
    pub games: GameStats,
    pub stories: StoryStats,
    /// Games and stories added each month, from the first to now.
    pub growth: Vec<ContentGrowth>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ContentGrowth {
    /// First millisecond of the month (UTC).
    pub month_ms: u64,
    /// Games there were up to and including this month.
    pub games: u64,
    pub stories: u64,
}

// Arranging
//
// Moving files in the newest-first order edits their import times, so the
// new order holds in every view and every viewer that reads the library.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Place {
    /// Immediately newer than the anchor.
    Newer,
    /// Immediately older than the anchor.
    Older,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ArrangeBody {
    /// The files to move, newest first; they keep this relative order.
    pub ids: Vec<u32>,
    /// The file they are placed next to.
    pub anchor: u32,
    pub place: Place,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FileTime {
    pub id: u32,
    pub import_time_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ArrangeResponse {
    /// Every file whose import time changed, the moved ones and any
    /// neighbours nudged to make room.
    pub times: Vec<FileTime>,
}

// Network: routes (which proxy requests leave through), per-domain cookies
// and headers, and the challenge solver. Stored in the library so the
// interface can manage them; the daemon applies changes without a restart.

/// A named way out: a proxy and the domains it serves. Hyrust on the host
/// reaches a gluetun container at a published port
/// (`http://127.0.0.1:8889`); Hyrust in a container on the same Docker
/// network reaches it by name (`http://vpn-proxy:8888`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NetworkRoute {
    pub name: String,
    /// `http://`, `https://`, `socks5://` or `socks5h://` proxy url, with
    /// credentials in the url if the proxy needs them. Empty: direct.
    pub proxy: String,
    /// Domains this route serves by default; subdomains match. Empty: only
    /// jobs that name the route use it.
    #[serde(default)]
    pub domains: Vec<String>,
    /// Shown in the interface, e.g. "vpn-proxy, an exit in another country".
    #[serde(default)]
    pub note: String,
    /// The proxy url FlareSolverr should use to reach the same exit, when
    /// it differs from `proxy` (FlareSolverr runs in its own container, so
    /// `http://vpn-proxy:8888` where Hyrust on the host uses a published
    /// port). Empty: same as `proxy`.
    #[serde(default)]
    pub solver_proxy: String,
    /// ISO country code the route's exit must be in (`JP`). Checked by a
    /// geolocation lookup before a job starts and every few minutes
    /// after; a mismatch fails the job instead of downloading from the
    /// wrong place. For a desktop VPN app (no proxy, the whole machine is
    /// tunnelled) this is the guard against the VPN being off. Empty: no
    /// check.
    #[serde(default)]
    pub expect_country: String,
}

/// How hard a domain may be hit. Built-in defaults keep pixiv and fanbox
/// slow; the settings can add or override domains.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DomainLimit {
    pub domain: String,
    /// Minimum gap between request starts to the domain.
    pub min_delay_ms: u64,
    /// Requests in flight at once.
    pub concurrency: u32,
    /// Bytes the domain may send in a rolling day; None for the general
    /// setting.
    #[serde(default)]
    pub bytes_per_day: Option<u64>,
    /// Requests (pages and files alike) the domain may be sent in any five
    /// minutes, hour and day; None for the general setting, 0 for no cap.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub requests_per_5min: Option<u32>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub requests_per_hour: Option<u32>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub requests_per_day: Option<u32>,
}

/// What a bandwidth context has used over the last day.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BandwidthUsage {
    /// `global`, `domain:<host>` or `subscription:<id>`.
    pub context: String,
    pub requests: u64,
    pub bytes: u64,
    /// The caps that apply, when there are any.
    pub max_requests: Option<u64>,
    pub max_bytes: Option<u64>,
}

/// A query parameter added to every request to a domain (and its
/// subdomains): how an API key travels when a site wants it in the url,
/// as rule34.xxx does (`api_key` and `user_id` for `api.rule34.xxx`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DomainParam {
    pub domain: String,
    pub name: String,
    pub value: String,
}

/// A header sent with every request to a domain (and its subdomains).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DomainHeader {
    pub domain: String,
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NetworkSettings {
    #[serde(default)]
    pub routes: Vec<NetworkRoute>,
    /// Route for domains no route lists. Empty: direct, or the proxy in
    /// `hyrust.toml` if one is set there.
    #[serde(default)]
    pub default_route: String,
    /// FlareSolverr base url, e.g. `http://flaresolverr:8191`. Empty: off.
    #[serde(default)]
    pub flaresolverr_url: String,
    #[serde(default)]
    pub headers: Vec<DomainHeader>,
    /// Per-domain rate limits on top of the built-in ones.
    #[serde(default)]
    pub limits: Vec<DomainLimit>,
    /// Per-domain query parameters (API keys in the url).
    #[serde(default)]
    pub params: Vec<DomainParam>,
}

/// A cookie for a domain, as a browser or the companion extension sends
/// it. `value` is write-only in the API: listings mask it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DomainCookie {
    /// Host or domain, with or without a leading dot: `.pixiv.net`.
    pub domain: String,
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default = "root_path")]
    pub path: String,
    /// Unix ms; None for a session cookie.
    #[serde(default)]
    pub expires_ms: Option<u64>,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
    /// When Hyrust received it.
    #[serde(default)]
    pub updated_ms: u64,
}

fn root_path() -> String {
    "/".into()
}

/// `POST /network/cookies`: add or replace cookies. With `replace_domains`,
/// every existing cookie on the domains mentioned is dropped first, which
/// is what a browser extension sending a fresh snapshot wants.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct CookiesBody {
    pub cookies: Vec<DomainCookie>,
    #[serde(default)]
    pub replace_domains: bool,
}

/// `GET /network`: settings plus what the daemon is actually using.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NetworkInfo {
    pub settings: NetworkSettings,
    /// Cookies with values masked.
    pub cookies: Vec<DomainCookie>,
    /// The `[network] proxy` from `hyrust.toml`, used when no route applies.
    pub config_proxy: Option<String>,
    pub user_agent: String,
    /// Hosts whose Cloudflare challenge FlareSolverr passed since the daemon
    /// started (or since the settings last changed).
    #[serde(default)]
    pub solved_hosts: Vec<SolvedHost>,
    /// The built-in rate limits, for the settings page to show.
    #[serde(default)]
    pub builtin_limits: Vec<DomainLimit>,
    /// The daemon's general politeness: gap and concurrency per host when
    /// no limit applies.
    #[serde(default)]
    pub default_limit: DomainLimit,
    /// Bytes everything together may fetch in a rolling day.
    #[serde(default)]
    pub global_bytes_per_day: u64,
    /// What one subscription may use in a rolling day.
    #[serde(default)]
    pub subscription_requests_per_day: u64,
    #[serde(default)]
    pub subscription_bytes_per_day: u64,
    /// Contexts with traffic in the last day.
    #[serde(default)]
    pub usage: Vec<BandwidthUsage>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SolvedHost {
    pub host: String,
    pub age_secs: u64,
}

/// `POST /network/routes/{name}/test`: what the world sees from a route.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct RouteTest {
    pub route: String,
    pub ok: bool,
    pub ip: Option<String>,
    pub country: Option<String>,
    pub city: Option<String>,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

/// `POST /network/solver/test`: FlareSolverr's own health answer.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SolverTest {
    pub ok: bool,
    pub version: Option<String>,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

// Library setup: the welcome screen, importing a Hydrus database, choosing
// where the library lives.

/// `GET /setup`: where the library is and whether the welcome screen is due.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SetupStatus {
    /// A new, empty library nobody has chosen what to do with yet.
    pub needs_welcome: bool,
    pub root: String,
    pub files_root: String,
    pub thumbs_root: String,
    /// The files folder is not there (a drive that is not plugged in).
    pub files_missing: bool,
    pub file_count: u64,
    /// The desktop app runs this daemon and restarts it on another library
    /// by itself; otherwise the owner restarts it with `--root`.
    pub desktop: bool,
    /// Where a library "on this computer" would go.
    pub local_root: String,
    pub task: Option<SetupTask>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum SetupTaskState {
    Running,
    Done,
    Failed,
}

/// An import or library switch in progress, or how the last one ended.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SetupTask {
    pub state: SetupTaskState,
    /// The library it fills or switches to.
    pub root: String,
    /// Progress lines, oldest first (the last 200).
    pub log: Vec<String>,
    pub error: Option<String>,
    /// Hydrus's counts against the library's, when an import finished.
    pub report: Vec<SetupReportLine>,
    pub notes: Vec<String>,
    /// The daemon is restarting on `root` (desktop); when false and done,
    /// restart it with `--root <root>` by hand.
    pub restarting: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SetupReportLine {
    pub what: String,
    pub hydrus: u64,
    pub hyrust: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum FolderKind {
    Folder,
    /// Holds a Hydrus client database.
    Hydrus,
    /// Holds a Hyrust library.
    Hyrust,
    /// Holds backups of a Hyrust database.
    Backup,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FolderEntry {
    pub name: String,
    pub path: String,
    pub kind: FolderKind,
}

/// `GET /setup/folders?path=`: the folders in a folder on the daemon's
/// machine. Without a path: the drives (Windows) or `/` and the home folder.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FolderListing {
    /// Empty for the list of drives.
    pub path: String,
    pub kind: FolderKind,
    pub parent: Option<String>,
    pub folders: Vec<FolderEntry>,
}

/// `GET /setup/hydrus?path=`: a Hydrus database folder, looked at before
/// importing it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct HydrusCheck {
    pub path: String,
    pub files: u64,
    pub running: bool,
    pub files_dir: Option<String>,
    pub thumbs_dir: Option<String>,
    /// Why it cannot be imported as it stands.
    pub problem: Option<String>,
    /// Something to check first that does not stop the import.
    pub warning: Option<String>,
    /// Where a library "beside the Hydrus database" would go.
    pub beside_root: String,
}

/// `POST /setup/import-hydrus`: make a library at `root` from the Hydrus
/// database in `db_dir`, using Hydrus's media folders in place, then switch
/// to it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ImportHydrusBody {
    pub db_dir: String,
    pub root: String,
}

/// `POST /setup/open`: switch to the library at `root`, making a new one
/// there if the folder holds none.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct OpenLibraryBody {
    pub root: String,
}

/// `POST /setup/files`: the library's files are in this folder now (a drive
/// whose letter changed, files moved). Thumbnails are looked for there too
/// unless `thumbs_root` names another folder.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FilesLocationBody {
    pub files_root: String,
    #[serde(default)]
    pub thumbs_root: Option<String>,
}

// Backups of the database, and putting a library back together.

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BackupEntry {
    /// The backup's file, in full.
    pub path: String,
    pub created_ms: u64,
    pub size: u64,
}

/// `GET /backup`, and what `PUT /backup` and `POST /backup/run` answer.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BackupStatus {
    /// The backup folder; none: backups are off.
    pub dir: Option<String>,
    /// A new backup when the newest is older than this; 0: only by hand.
    pub every_hours: u32,
    /// How many are kept.
    pub keep: u32,
    /// Newest first. Empty when the folder cannot be read.
    pub backups: Vec<BackupEntry>,
    /// The folder is set but not there (a drive not plugged in).
    pub dir_missing: bool,
    /// A backup is being made now.
    pub running: bool,
    /// Why the last attempt failed, until one succeeds.
    pub last_error: Option<String>,
    /// The database's size, to judge the room backups need.
    pub database_size: u64,
}

/// `PUT /backup`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BackupSettingsBody {
    /// Empty or absent turns backups off.
    #[serde(default)]
    pub dir: Option<String>,
    pub every_hours: u32,
    pub keep: u32,
}

/// `POST /setup/restore`: make a library at `root` from a backup file, then
/// switch to it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct RestoreBody {
    pub backup: String,
    pub root: String,
}

/// `POST /recover/scan`: the database against the files folder.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct RecoverScan {
    /// Files of the library looked for on disk.
    pub checked: u64,
    /// Of those, how many are gone.
    pub missing: u64,
    /// Of the missing, how many have a url to download them from again.
    pub missing_with_urls: u64,
    /// Files in the files folder the database does not know.
    pub unknown: u64,
}

// ---------------------------------------------------------------- Nexus

/// Where a game is published.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameSource {
    /// `f95`, `itch`, `dlsite`, `tfgames`, or `web` for any other page.
    /// Worked out from the address: what is sent is not kept.
    #[serde(default)]
    pub site: String,
    /// The site's own id for the game (F95's thread number, DLsite's
    /// product code, itch.io's `developer/game`); empty when it has none.
    #[serde(default)]
    pub id: String,
    pub url: String,
    /// When its page was last read for news, ms since 1970.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub checked_ms: Option<u64>,
}

/// One version of a game, as its site announced it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameRelease {
    pub version: String,
    /// The day the site gives for it, ms since 1970.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub date_ms: Option<u64>,
    /// What changed, as the site says.
    #[serde(default)]
    pub notes: String,
    /// When Nexus first saw it.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub seen_ms: u64,
    /// Where its files are got from, as read off its page.
    #[serde(default)]
    pub links: Vec<GameLink>,
}

/// One place a release's files can be got from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameLink {
    /// `windows`, `linux`, `mac`, `android`, or `any` when the page does
    /// not say.
    pub platform: String,
    /// Who holds the file: `pixeldrain`, `gofile`, `mediafire`, `mega`,
    /// `workupload`, `itch`, `dlsite`, or the host's own name.
    pub host: String,
    pub url: String,
    /// What the page calls it ("Win/Linux", "Part 1", a file name).
    #[serde(default)]
    pub label: String,
    /// `nas`: Nexus can fetch it to the NAS itself. `browser`: the host
    /// wants a person (a captcha, a masked link, a sign-in), so it opens
    /// in the browser and the companion extension sends the file back.
    #[serde(default)]
    pub how: String,
}

/// A game's archive kept on the NAS: a release as downloaded, the save files
/// kept when it was uninstalled, or "your copy" (a whole game folder, from
/// uninstalls before 2026-12-16).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameArchive {
    /// Its file name in the game's archive folder.
    pub name: String,
    /// The version it holds.
    #[serde(default)]
    pub version: String,
    /// `release`, `saves` or `your-copy`.
    pub kind: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub size_bytes: u64,
    /// SHA-256 of the file, hex.
    #[serde(default)]
    pub sha256: String,
    /// Where it came from: the address it was downloaded from, or
    /// `uninstall`.
    #[serde(default)]
    pub from: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub added_ms: u64,
}

/// Where a game is installed on the PC, as the desktop app reported it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameInstall {
    pub version: String,
    /// The folder on the PC.
    pub folder: String,
    /// The PC's name.
    #[serde(default)]
    pub pc: String,
    /// Save folders outside the game folder that belong to it
    /// (Ren'Py's under `%APPDATA%\RenPy`, Unity's under `LocalLow`).
    #[serde(default)]
    pub saves: Vec<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub at_ms: u64,
}

/// A game in Nexus, the game library.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Game {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub developers: Vec<String>,
    #[serde(default)]
    pub description: String,
    /// What it is made with: `renpy`, `unity`, `rpgm`, `html`, ... or
    /// empty when not known.
    #[serde(default)]
    pub engine: String,
    /// `game`, `comic`, `animation`, `asset` or `mod`.
    #[serde(default)]
    pub category: String,
    /// How far you are: `not-started`, `in-progress`, `finished`,
    /// `on-hold` or `dropped`.
    #[serde(default)]
    pub progress: String,
    /// In the tag system's form (`namespace:tag`). Collections are
    /// `collection:<name>` tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// The cover: the name of a picture Nexus keeps
    /// (`GET /nexus/images/<name>`), or a web address not fetched yet.
    #[serde(default)]
    pub cover: String,
    /// The wide picture across the top of its page, the same way. Empty:
    /// the first screenshot, else the cover, stands in.
    #[serde(default)]
    pub banner: String,
    /// Screenshots (its gallery), the same way.
    #[serde(default)]
    pub screenshots: Vec<String>,
    /// 0 (not rated) to 5.
    #[serde(default)]
    pub rating: f32,
    #[serde(default)]
    pub favourite: bool,
    #[serde(default)]
    pub disliked: bool,
    #[serde(default)]
    pub sources: Vec<GameSource>,
    /// Download pages: where its files are got from.
    #[serde(default)]
    pub links: Vec<String>,
    /// Newest first.
    #[serde(default)]
    pub releases: Vec<GameRelease>,
    /// What the site offers now.
    #[serde(default)]
    pub version: String,
    /// What you have. Only you (and installing) set it; reading the site
    /// never does.
    #[serde(default)]
    pub your_version: String,
    /// Its folder in the game library on the NAS, from the library's top.
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub size_bytes: u64,
    /// The file that starts it, inside its folder.
    #[serde(default)]
    pub launch: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub play_seconds: u64,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub last_played_ms: Option<u64>,
    /// Your notes: a walkthrough, anything.
    #[serde(default)]
    pub notes: String,
    /// Fields you set by hand (`title`, `cover`, ...), which reading the
    /// site leaves alone.
    #[serde(default)]
    pub hand_edited: Vec<String>,
    /// Where it was imported from (`gamevault:<id>`): importing again
    /// updates it rather than adding it twice.
    #[serde(default)]
    pub imported_from: String,
    /// Its place in each collection that keeps an order of its own.
    #[serde(default)]
    pub positions: std::collections::BTreeMap<String, u32>,
    /// Its archives on the NAS, newest first.
    #[serde(default)]
    pub archives: Vec<GameArchive>,
    /// Where it is installed on the PC; none when it is not.
    #[serde(default)]
    pub install: Option<GameInstall>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub added_ms: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub updated_ms: u64,
}

/// A game as the library grid shows it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameCard {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub title: String,
    /// The cover picture Nexus keeps for it (`GET /nexus/images/<name>`);
    /// empty when there is none yet.
    pub cover: String,
    /// The first developer.
    pub developer: String,
    pub engine: String,
    pub progress: String,
    pub version: String,
    pub your_version: String,
    /// The site offers a version other than yours.
    pub update: bool,
    pub favourite: bool,
    pub rating: f32,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub play_seconds: u64,
    /// When the site's newest release was first seen, ms since 1970.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub released_ms: Option<u64>,
    /// Installed on the PC.
    #[serde(default)]
    pub installed: bool,
    /// The PC it is installed on (`installed` is any).
    #[serde(default)]
    pub installed_on: String,
    /// Its folder on that PC.
    #[serde(default)]
    pub installed_in: String,
    /// Archives kept on the NAS.
    #[serde(default)]
    pub archives: u32,
    /// Unpacked game folder kept in the NAS game library.
    #[serde(default)]
    pub has_folder: bool,
}

/// How the library's games are put in order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum GameSort {
    #[default]
    Title,
    Added,
    Updated,
    LastPlayed,
    PlayTime,
    Rating,
    /// Their place in the one collection searched for, where it keeps one.
    Collection,
}

/// `POST /nexus/search`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameSearch {
    /// Words the title or a developer must have.
    #[serde(default)]
    pub text: String,
    /// Tags, the search's syntax: `-` in front for must not have, `*`
    /// for anything, `namespace:*`.
    #[serde(default)]
    pub terms: Vec<String>,
    #[serde(default)]
    pub sort: GameSort,
    #[serde(default)]
    pub descending: bool,
    #[serde(default)]
    pub favourites: bool,
    /// Only games whose site offers a version other than yours.
    #[serde(default)]
    pub updates: bool,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameList {
    pub total: usize,
    pub offset: usize,
    pub games: Vec<GameCard>,
}

/// `POST /nexus/games/from-url`: a game added from its page on a site
/// (F95zone, DLsite, itch.io, TFGamesSite or any other), which is then
/// read for its title, pictures, tags and downloads.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameFromUrlBody {
    pub url: String,
    /// Add it though you marked it as bad when you deleted it (the answer
    /// without this is an error that starts with [`DELETED_GAME`]).
    #[serde(default)]
    pub again: bool,
}

/// How the server's refusal to add a game you deleted as bad starts, so an
/// app can offer to add it all the same.
pub const DELETED_GAME: &str = "You marked this game as bad";

/// What Nexus remembers of a game you deleted: enough to know it by, none
/// of its files. One marked `bad` is not added again unasked; any other
/// can be added again as if it had never been here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DeletedGame {
    /// The id it had.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub developers: Vec<String>,
    #[serde(default)]
    pub sources: Vec<GameSource>,
    /// Where it was imported from (`Game::imported_from`).
    #[serde(default)]
    pub imported_from: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub deleted_ms: u64,
    /// Marked as a bad game: adding it again is refused.
    #[serde(default)]
    pub bad: bool,
}

/// `PUT /nexus/deleted/<id>`: mark a deleted game as bad, or not.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DeletedGameBody {
    pub bad: bool,
}

/// What `POST /nexus/games/from-url` did: the game (a new one, or the one
/// that already has that page), and the reading of its page when queued.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameFromUrl {
    pub game: Game,
    /// The page was already a game's here: nothing was added.
    pub existed: bool,
    #[serde(default)]
    pub task: Option<NexusTask>,
}

/// `POST /nexus/games/<id>/picture`: a game's cover or banner set from a
/// picture kept for it (`image`, a name from `GET
/// /nexus/games/<id>/pictures`) or from a web address the server fetches
/// (`url`). One of the two.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GamePictureBody {
    /// `cover` or `banner`; or `screenshot` with a `url`, added to the
    /// gallery.
    pub what: String,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub url: String,
}

/// `POST /nexus/games` (a new game: `title` needed) and
/// `PATCH /nexus/games/<id>`: only what is given changes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameBody {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub developers: Option<Vec<String>>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub progress: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub rating: Option<f32>,
    #[serde(default)]
    pub favourite: Option<bool>,
    #[serde(default)]
    pub disliked: Option<bool>,
    #[serde(default)]
    pub sources: Option<Vec<GameSource>>,
    #[serde(default)]
    pub links: Option<Vec<String>>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub your_version: Option<String>,
    #[serde(default)]
    pub launch: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// `GET`/`PUT /nexus/settings`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NexusSettings {
    /// Read every game's sites for new releases this often; 0: only when
    /// "check now" is pressed. Off until the owner turns it on.
    #[serde(default)]
    pub check_every_hours: u32,
    /// No game files are kept in storage on the server (someone with no
    /// server or NAS for them): games are installed straight onto a PC
    /// from a folder or archive there, and uninstalled with no backup.
    /// Off (storage used) unless chosen.
    #[serde(default)]
    pub storage_off: bool,
    /// An itch.io API key (itch.io > settings > API keys), for the
    /// uploads of games you own. Never sent back: `itch_key_saved` says
    /// whether one is kept, and an empty one sent leaves it as it is.
    #[serde(default)]
    pub itch_api_key: String,
    #[serde(default)]
    pub itch_key_saved: bool,
    /// Send `true` with an empty key to forget the saved one.
    #[serde(default)]
    pub forget_itch_key: bool,
    /// Where archives are kept on the server; empty: `nexus/archives` in
    /// the library folder.
    #[serde(default)]
    pub archives: String,
    /// The game library: the folder on the server the games are kept in,
    /// unpacked, one folder each (a game's `folder` is under it); installs
    /// copy from it. Empty: `nexus/games` in the library folder.
    #[serde(default)]
    pub library: String,
    /// Where covers, banners and screenshots are kept on the server.
    /// Empty: `nexus/images` in the library folder. Changed, the pictures
    /// kept are moved there.
    #[serde(default)]
    pub images: String,
    /// The folders in use (the ones set, or the defaults), as the server
    /// gives them; ignored when sent.
    #[serde(default)]
    pub library_in_use: String,
    #[serde(default)]
    pub archives_in_use: String,
    #[serde(default)]
    pub images_in_use: String,
    /// Not built yet (the owner's choice, 2026-12-11): the place for the
    /// Ollama features (recommendations, chat, tag clean-up). Its address
    /// and model are kept for when they are.
    #[serde(default)]
    pub ollama: String,
    #[serde(default)]
    pub ollama_model: String,
}

/// `GET /nexus/games/<id>/place`: where a game's files are in the game
/// library, and whether they are there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameFolder {
    /// The full path on the server: the game's folder, or where it will
    /// go when it has none yet.
    pub path: String,
    /// The game has a folder of its own in the game library.
    pub assigned: bool,
    /// That folder is there.
    pub exists: bool,
    /// The game library's top folder.
    pub library: String,
}

/// Someone with an account on the booru.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Person {
    pub user_id: u32,
    pub name: String,
}

/// A friend request, either way.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FriendRequest {
    pub user_id: u32,
    pub name: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub sent_ms: u64,
}

/// `GET /api/friends`: one's friends, and the requests waiting.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FriendsInfo {
    pub friends: Vec<Person>,
    /// Sent to them, to accept or decline.
    pub incoming: Vec<FriendRequest>,
    /// Sent by them, not answered yet.
    pub outgoing: Vec<FriendRequest>,
}

/// Who sees one part of the shared game library: everyone from a role
/// up, the owner's friends, their friends' friends, less the people
/// named in `except`. The owner always sees everything.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct Audience {
    /// The lowest role that sees it; none: no role does by itself.
    pub role: Option<Role>,
    pub friends: bool,
    pub friends_of_friends: bool,
    /// Never these people, whatever else lets them.
    pub except: Vec<Person>,
}

/// `GET`/`PUT /nexus/sharing`: who, on the booru, sees the game library
/// and which of the owner's own marks. Notes, play time, installs,
/// archives and saves are never shown to anyone else.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct NexusSharing {
    /// The games themselves: their pages, pictures and links.
    pub library: Audience,
    /// The owner's "bad" mark (`disliked`).
    pub bad: Audience,
    pub rating: Audience,
    pub favourite: Audience,
    /// Not started, in progress, finished, on hold, dropped.
    pub progress: Audience,
}

/// `GET /api/games/access`: what of the shared game library the caller sees.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GamesAccess {
    pub library: bool,
    pub bad: bool,
    pub rating: bool,
    pub favourite: bool,
    pub progress: bool,
    /// Whose library it is.
    pub owner: String,
}

/// A game as someone else sees it on the booru (`/api/games`): what
/// describes it and where it is got, never the owner's files. The marks
/// are there only when the sharing settings show them to the caller.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct SharedGame {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub title: String,
    pub developers: Vec<String>,
    pub description: String,
    pub engine: String,
    pub category: String,
    pub tags: Vec<String>,
    /// A picture's name (`GET /api/games/images/<name>`) or a web address.
    pub cover: String,
    pub banner: String,
    pub screenshots: Vec<String>,
    pub sources: Vec<GameSource>,
    pub links: Vec<String>,
    pub releases: Vec<GameRelease>,
    pub version: String,
    pub bad: Option<bool>,
    pub rating: Option<f32>,
    pub favourite: Option<bool>,
    pub progress: Option<String>,
}

/// A shared game as the grid shows it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct SharedGameCard {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub title: String,
    pub cover: String,
    pub developer: String,
    pub engine: String,
    pub version: String,
    /// Its source pages, so an app can tell a game it already has.
    pub sources: Vec<String>,
    pub bad: Option<bool>,
    pub rating: Option<f32>,
    pub favourite: Option<bool>,
    pub progress: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SharedGameList {
    pub total: usize,
    pub offset: usize,
    pub games: Vec<SharedGameCard>,
}

/// `POST /nexus/games/take`: a game from someone else's library, kept
/// in this one. `new` is false when a game with one of its source pages
/// was here already, which then only gains what it lacked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TakenGame {
    pub game: Game,
    pub new: bool,
}

/// What a Nexus task does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum NexusTaskKind {
    /// Read games' sites for new releases, download links and pictures.
    #[default]
    Check,
    /// Fetch one release file to the NAS.
    Download,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum NexusTaskState {
    #[default]
    Queued,
    Running,
    Paused,
    /// Needs a person: open `url` in the browser, and the companion
    /// extension sends the file back.
    Waiting,
    Done,
    Failed,
    Cancelled,
}

/// One task in Nexus's queue on the server: site checks and downloads to
/// the NAS. Kept in the library, so a restart picks them up again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NexusTask {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub kind: NexusTaskKind,
    pub state: NexusTaskState,
    /// What it is, in words: "check 12 games", "Lanterns 0.9.2 (pixeldrain)".
    pub title: String,
    /// The games it is about.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "Array<number>"))]
    pub games: Vec<u64>,
    /// A download's release version and link.
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub link: Option<GameLink>,
    /// What it is doing now, or why it stopped.
    #[serde(default)]
    pub message: String,
    /// Games checked, or bytes fetched.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub done: u64,
    /// Games to check, or the file's size (0: not known yet).
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total: u64,
    /// Bytes a second over the last few seconds, while it runs.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub speed: u64,
    /// New releases a check found.
    #[serde(default)]
    pub found: u32,
    /// Re-read metadata and re-download cover/banner/screenshots from source URLs.
    #[serde(default)]
    pub refetch: bool,
    /// Where it was put in the queue: lower goes first.
    #[serde(default)]
    pub order: i64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub created_ms: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub updated_ms: u64,
}

/// `POST /nexus/check`: read these games' sites now (all of them when
/// empty).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NexusCheckBody {
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "Array<number>"))]
    pub games: Vec<u64>,
    /// When true, overwrite metadata and re-download cover, banner, and screenshots from source URLs.
    #[serde(default)]
    pub refetch: bool,
}

/// `POST /nexus/games/<id>/download`: fetch one of a release's links to
/// the NAS.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NexusDownloadBody {
    pub version: String,
    pub url: String,
}

/// `POST /nexus/tasks/<id>/<what>` moves a task: `pause`, `resume`,
/// `cancel`, `first` (to the front of the queue).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NexusTasks {
    pub tasks: Vec<NexusTask>,
}

/// `PUT /nexus/games/<id>/install` (the desktop app): where it was
/// installed, or `null` when it was uninstalled; with the play time to
/// add, when a play ended.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameInstallBody {
    #[serde(default)]
    pub install: Option<GameInstall>,
    /// Set `your_version` to the installed version.
    #[serde(default)]
    pub set_your_version: bool,
}

/// `POST /nexus/games/<id>/played`: one play, as the desktop app timed it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GamePlayedBody {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub seconds: u64,
}

/// One file of a game's folder in the game library on the NAS, for an
/// install that copies the folder (`GET /nexus/games/<id>/folder`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameFolderFile {
    /// Inside the folder, `/` between parts.
    pub path: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub size: u64,
}

/// A collection of games in Nexus (the tag `collection:<name>` on each of
/// its games), and how many games it has.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameCollection {
    pub name: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub games: u64,
}

/// `POST /nexus/collections` (make one) and `POST /nexus/collections/remove`
/// (delete one: its games stay).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameCollectionBody {
    pub name: String,
}

/// `POST /nexus/collections/games`: put games in a collection (made if it
/// is not there), or with `add` false take them out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameCollectionGames {
    pub name: String,
    #[cfg_attr(feature = "ts", ts(type = "Array<number>"))]
    pub ids: Vec<u64>,
    pub add: bool,
}

/// A tag on games, and on how many.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameTag {
    pub tag: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub count: u64,
}

/// `POST /nexus/import/gamevault`: GameVault's database and covers, as
/// paths on the server.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameVaultImportBody {
    /// `gamevault.db`, or one of GameVault's backups of it.
    pub db: String,
    /// GameVault's `covers` folder; absent: `covers` beside the database.
    #[serde(default)]
    pub covers: Option<String>,
    /// GameVault's game library folder on this server (what it calls
    /// `/library`): its games' folders are kept relative to it. Given, it
    /// becomes Nexus's game library folder, so the games find their files.
    #[serde(default)]
    pub library: Option<String>,
}

/// What a GameVault import did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct GameVaultImport {
    /// Games read from GameVault.
    pub games: u64,
    pub added: u64,
    /// Already imported before: brought up to date.
    pub updated: u64,
    /// Cover and screenshot pictures copied in.
    pub pictures: u64,
    /// Pictures GameVault names but that were not in its covers folder.
    pub pictures_missing: u64,
    /// Pictures that are web addresses, left to fetch later.
    pub pictures_remote: u64,
    pub collections: u64,
    /// Collections that kept an order of their own.
    pub ordered_collections: u64,
    /// Games whose folder is in the game library.
    #[serde(default)]
    pub folders_found: u64,
    /// Games with a folder that is not there (or the server may not open).
    #[serde(default)]
    pub folders_missing: u64,
    /// Of those found, games whose folder had moved: found by its name
    /// elsewhere in the library (the only folder of that name).
    #[serde(default)]
    pub folders_moved: u64,
    /// The game library folder the games' folders were looked for in.
    #[serde(default)]
    pub library: String,
    /// What could not be read, one line each.
    pub problems: Vec<String>,
}

// ------------------------------------------------------------- Vellum

/// How a story is set out for reading. Every field may be left unset, so
/// the three levels (everywhere, an author's, a story's) lay one over the
/// other: a story's set fields win over its author's, those over the
/// everywhere ones, those over [`ReaderLook::standard`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ReaderLook {
    /// Points, 14 to 30.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    /// `serif`, `georgia`, `charter`, `times` or `sans`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// 1.3 to 2.2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f32>,
    /// Characters a line, 40 to 110.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// The page: `midnight`, `slate` or `ink`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub justify: Option<bool>,
}

impl ReaderLook {
    pub const FONTS: [&'static str; 5] = ["serif", "georgia", "charter", "times", "sans"];
    pub const THEMES: [&'static str; 3] = ["midnight", "slate", "ink"];

    /// Old Vellum's own: what a reader starts with.
    pub fn standard() -> Self {
        ReaderLook { font_size: Some(18.0), font: Some("serif".into()), line_height: Some(1.6), width: Some(68), theme: Some("midnight".into()), justify: Some(false) }
    }

    /// These with `over`'s set fields laid on top.
    pub fn under(&self, over: &ReaderLook) -> ReaderLook {
        ReaderLook {
            font_size: over.font_size.or(self.font_size),
            font: over.font.clone().or_else(|| self.font.clone()),
            line_height: over.line_height.or(self.line_height),
            width: over.width.or(self.width),
            theme: over.theme.clone().or_else(|| self.theme.clone()),
            justify: over.justify.or(self.justify),
        }
    }

    /// Nothing set.
    pub fn is_empty(&self) -> bool {
        *self == ReaderLook::default()
    }

    /// The values kept in their ranges; a font or page not offered is unset.
    pub fn checked(&self) -> ReaderLook {
        ReaderLook {
            font_size: self.font_size.filter(|v| v.is_finite()).map(|v| v.clamp(14.0, 30.0)),
            font: self.font.clone().filter(|f| Self::FONTS.contains(&f.as_str())),
            line_height: self.line_height.filter(|v| v.is_finite()).map(|v| v.clamp(1.3, 2.2)),
            width: self.width.map(|v| v.clamp(40, 110)),
            theme: self.theme.clone().filter(|t| Self::THEMES.contains(&t.as_str())),
            justify: self.justify,
        }
    }
}

/// One of a story's chapters, as the story lists it; its text is kept
/// apart (`GET /vellum/stories/<id>/chapters/<chapter>`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StoryChapter {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    /// What a save matches it by (AO3's chapter id, or the page's
    /// address), so saving it again replaces it rather than adding it.
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub words: u64,
    /// Its place among the chapters on the site (AO3's chapter list), when
    /// the site gave one: a chapter saved later goes in by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_idx: Option<u32>,
}

/// Where a reader stopped: a chapter and the paragraph in it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StoryProgress {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub chapter: u64,
    #[serde(default)]
    pub para: u32,
}

/// A story in Vellum, the stories app.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Story {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    /// `ao3`, `sofurry`, `furaffinity`, `inkbunny`, or `file` for one
    /// made from a file alone.
    #[serde(default)]
    pub site: String,
    /// Its page: what a save finds it again by.
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub source_id: String,
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub author_url: String,
    /// The summary, as text.
    #[serde(default)]
    pub description: String,
    /// The site's score (kudos, favourites, ...).
    #[serde(default)]
    pub score: i64,
    #[serde(default)]
    pub rating: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub words: u64,
    /// When the site says it was published, as it says it.
    #[serde(default)]
    pub published: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub added_ms: u64,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub updated_ms: u64,
    #[serde(default)]
    pub favourite: bool,
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub progress: Option<StoryProgress>,
    /// This story's own reader look (over its author's and everywhere's).
    #[serde(default)]
    pub look: ReaderLook,
    /// In the tag system's form. Categories are `category:<name>` tags,
    /// a series a `series:<name>` tag.
    #[serde(default)]
    pub tags: Vec<String>,
    /// The tags the site gave: saving again replaces these, the rest
    /// (yours) stay.
    #[serde(default)]
    pub site_tags: Vec<String>,
    /// Its place in each series it is in, by the series' name.
    #[serde(default)]
    pub positions: std::collections::BTreeMap<String, u32>,
    /// In reading order.
    #[serde(default)]
    pub chapters: Vec<StoryChapter>,
    /// Where an import brought it from (`vellum:<id>`), to update it on
    /// importing again.
    #[serde(default)]
    pub imported_from: String,
}

/// A story as a list shows it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StoryCard {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub title: String,
    pub author: String,
    pub site: String,
    /// The summary's first words.
    pub summary: String,
    pub score: i64,
    pub rating: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub words: u64,
    pub chapters: u32,
    pub favourite: bool,
    pub read: bool,
    /// Started: a place kept.
    pub started: bool,
    pub published: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub added_ms: u64,
    /// The first of its tags (not categories or series), for the card.
    pub tags: Vec<String>,
    /// Its series and place in it, when it is in one.
    pub series: Option<(String, u32)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum StorySort {
    /// When it was saved here.
    #[default]
    Added,
    Published,
    Score,
    Title,
    Author,
    Words,
    /// The order of the one series searched for.
    Series,
}

/// `POST /vellum/search`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StorySearch {
    /// Words the title, author or summary must have.
    #[serde(default)]
    pub text: String,
    /// Tags, the search's syntax.
    #[serde(default)]
    pub terms: Vec<String>,
    /// Only this site's.
    #[serde(default)]
    pub site: String,
    /// Only this author's.
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub favourites: bool,
    #[serde(default)]
    pub unread: bool,
    #[serde(default)]
    pub min_score: i64,
    #[serde(default)]
    pub sort: StorySort,
    #[serde(default)]
    pub descending: bool,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StoryList {
    pub total: usize,
    pub offset: usize,
    pub stories: Vec<StoryCard>,
}

/// A story to read: it, and its reader look with the three levels laid
/// together.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StoryToRead {
    pub story: Story,
    pub look: ReaderLook,
    /// Its author's own look.
    pub author_look: ReaderLook,
}

/// A chapter's text: HTML kept to a reader's tags.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ChapterText {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub title: String,
    pub html: String,
}

/// One chapter in a save: its text, or a file to read it from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StorySaveChapter {
    #[serde(default)]
    pub ckey: Option<String>,
    /// Where it goes among the chapters (from 0); absent: at the end.
    #[serde(default)]
    pub idx: Option<u32>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    /// A story file (base64): EPUB, DOCX, ODT, RTF, text or HTML.
    #[serde(default)]
    pub file_b64: Option<String>,
    #[serde(default)]
    pub file_mime: Option<String>,
    #[serde(default)]
    pub file_name: Option<String>,
}

/// `POST /vellum/save`: a story page read by the extension. The fields
/// are old Vellum's `/api/save`'s, so the extension's readers carry over.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StorySave {
    pub site: String,
    pub source_url: String,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub author_url: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub description_html: Option<String>,
    #[serde(default)]
    pub score: Option<i64>,
    #[serde(default)]
    pub rating: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub author_avatar_url: Option<String>,
    #[serde(default)]
    pub author_avatar_b64: Option<String>,
    /// The chapters on the page (one, as a rule).
    #[serde(default)]
    pub chapters: Vec<StorySaveChapter>,
    /// A page with no chapter list: its text.
    #[serde(default)]
    pub content: Option<String>,
}

/// What a save did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StorySaved {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    /// It was here already.
    pub updated: bool,
    pub chapters: u32,
}

/// `GET /vellum/exists?url=&ckey=`: whether a page's story, and that
/// chapter of it, is saved (the extension's button).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StoryExists {
    pub exists: bool,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub id: Option<u64>,
    pub has_chapter: bool,
    pub chapters: u32,
}

/// `PATCH /vellum/stories/<id>`: what to change; absent fields stay.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StoryBody {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub rating: Option<String>,
    #[serde(default)]
    pub favourite: Option<bool>,
    #[serde(default)]
    pub read: Option<bool>,
    /// Tags to add.
    #[serde(default)]
    pub add_tags: Vec<String>,
    /// Tags to take off.
    #[serde(default)]
    pub remove_tags: Vec<String>,
    /// The story's own look, in place of what it had (unset: its author's).
    #[serde(default)]
    pub look: Option<ReaderLook>,
    /// Where the reader is; `null` clears it.
    #[serde(default)]
    pub progress: Option<Option<StoryProgress>>,
    /// The chapters' order, by id; ones not named keep theirs after.
    #[serde(default)]
    pub chapter_order: Option<Vec<u64>>,
}

/// An author, as the authors page lists them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StoryAuthor {
    pub name: String,
    pub site: String,
    pub stories: u32,
    /// A picture of them is kept (`GET /vellum/authors/<name>/avatar`).
    pub avatar: bool,
    /// Their own reader look.
    pub look: ReaderLook,
}

/// An author as Vellum keeps them, in its settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AuthorRecord {
    #[serde(default)]
    pub site: String,
    /// A kept picture's name, under `vellum/avatars`.
    #[serde(default)]
    pub avatar: String,
    /// Its web address, when it was not kept.
    #[serde(default)]
    pub avatar_url: String,
    #[serde(default)]
    pub look: ReaderLook,
}

/// Vellum's settings (the `vellum` settings key).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VellumSettings {
    /// The everywhere reader look.
    #[serde(default)]
    pub look: ReaderLook,
    #[serde(default)]
    pub authors: std::collections::BTreeMap<String, AuthorRecord>,
}

/// `POST /vellum/merge`: one story's chapters moved to the end of
/// another's, then it is removed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StoryMergeBody {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub into: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub from: u64,
}

/// `POST /vellum/tags/rename`: a tag renamed on every story (onto one
/// that exists: the two merged).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct StoryTagRename {
    pub from: String,
    pub to: String,
}

/// `POST /vellum/import`: old Vellum's database and avatars, as paths on
/// the server.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct VellumImportBody {
    /// `vellum.db`, or a copy of it.
    pub db: String,
    /// Its `authors` folder; absent: `authors` beside the database.
    #[serde(default)]
    pub avatars: Option<String>,
}

/// What an import from old Vellum did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct VellumImport {
    pub stories: u64,
    pub added: u64,
    /// Imported before: brought up to date.
    pub updated: u64,
    pub chapters: u64,
    pub authors: u64,
    pub avatars: u64,
    pub categories: u64,
    pub series: u64,
    /// Reader looks kept (everywhere, authors', stories').
    pub looks: u64,
    /// What could not be read, one line each.
    pub problems: Vec<String>,
}

#[cfg(test)]
mod proof_tests {
    use super::{hmac_sha256, to_hex};

    #[test]
    fn hmac_matches_rfc_4231() {
        // test case 1
        assert_eq!(to_hex(&hmac_sha256(&[0x0b; 20], b"Hi There")), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
        // test case 2
        assert_eq!(to_hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        // test case 6: a key longer than the block
        assert_eq!(to_hex(&hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }
}
