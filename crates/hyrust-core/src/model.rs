//! Records stored by the canonical store.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{Blake3, FileId, Md5, Mime, ServiceId, Sha1, Sha256, TagId};

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Everything known about a file except its id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMeta {
    pub sha256: Sha256,
    pub md5: Option<Md5>,
    pub sha1: Option<Sha1>,
    pub blake3: Option<Blake3>,
    pub size: u64,
    pub mime: Mime,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<u64>,
    pub num_frames: Option<u32>,
    pub has_audio: Option<bool>,
    pub import_time_ms: u64,
    pub modified_time_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRecord {
    pub id: FileId,
    #[serde(flatten)]
    pub meta: FileMeta,
}

impl FileRecord {
    pub fn new(id: FileId, meta: FileMeta) -> Self {
        Self { id, meta }
    }
}

/// What a service is for. Mirrors the Hydrus service types we care about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ServiceKind {
    /// A local file domain ("my files").
    LocalFiles,
    /// The local trash. Files here are still on disk.
    Trash,
    /// A local tag domain ("my tags", "downloader tags").
    LocalTags,
    /// A tag domain synced from a remote repository.
    TagRepository,
    /// A file domain synced from a remote repository.
    FileRepository,
    LocalRatingLike,
    LocalRatingNumerical,
    LocalRatingIncDec,
}

impl ServiceKind {
    pub fn is_file_domain(self) -> bool {
        matches!(
            self,
            ServiceKind::LocalFiles | ServiceKind::Trash | ServiceKind::FileRepository
        )
    }

    pub fn is_tag_domain(self) -> bool {
        matches!(self, ServiceKind::LocalTags | ServiceKind::TagRepository)
    }

    pub fn is_rating(self) -> bool {
        matches!(
            self,
            ServiceKind::LocalRatingLike
                | ServiceKind::LocalRatingNumerical
                | ServiceKind::LocalRatingIncDec
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceRecord {
    pub id: ServiceId,
    pub kind: ServiceKind,
    pub name: String,
    /// Random key identifying the service across instances, as in Hydrus.
    pub key: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MappingOp {
    Add,
    Remove,
}

/// A requested tag change, before it is logged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MappingChange {
    pub service: ServiceId,
    pub tag: TagId,
    pub file: FileId,
    pub op: MappingOp,
}

/// A tag change that took effect, as recorded in the append-only log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MappingEvent {
    pub seq: u64,
    pub service: ServiceId,
    pub tag: TagId,
    pub file: FileId,
    pub op: MappingOp,
    pub timestamp_ms: u64,
}

/// Numeric file attributes that have a sorted secondary index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum NumericField {
    Size = 0,
    Width = 1,
    Height = 2,
    Duration = 3,
    NumFrames = 4,
    ImportTime = 5,
}

impl NumericField {
    pub const ALL: [NumericField; 6] = [
        NumericField::Size,
        NumericField::Width,
        NumericField::Height,
        NumericField::Duration,
        NumericField::NumFrames,
        NumericField::ImportTime,
    ];

    pub const fn tag(self) -> u8 {
        self as u8
    }

    pub fn name(self) -> &'static str {
        match self {
            NumericField::Size => "size",
            NumericField::Width => "width",
            NumericField::Height => "height",
            NumericField::Duration => "duration",
            NumericField::NumFrames => "frames",
            NumericField::ImportTime => "imported",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "size" | "filesize" => NumericField::Size,
            "width" => NumericField::Width,
            "height" => NumericField::Height,
            "duration" => NumericField::Duration,
            "frames" | "num_frames" | "numframes" => NumericField::NumFrames,
            "imported" | "import time" | "import_time" => NumericField::ImportTime,
            _ => return None,
        })
    }

    /// The indexed value for a file, if it has one.
    pub fn value_of(self, meta: &FileMeta) -> Option<u64> {
        match self {
            NumericField::Size => Some(meta.size),
            NumericField::Width => meta.width.map(u64::from),
            NumericField::Height => meta.height.map(u64::from),
            NumericField::Duration => meta.duration_ms,
            NumericField::NumFrames => meta.num_frames.map(u64::from),
            NumericField::ImportTime => Some(meta.import_time_ms),
        }
    }
}

/// Why and when a file left a file domain. Kept so re-imports can be refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedFileRecord {
    pub deleted_at_ms: u64,
    pub original_import_ms: Option<u64>,
    pub reason: Option<String>,
}

/// A rating on a file within a rating service.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum RatingValue {
    /// Like or dislike.
    Like(bool),
    /// 0.0 to 1.0, as Hydrus stores numerical ratings.
    Numerical(f64),
    /// A counter.
    IncDec(i64),
}

/// Files judged to be the same image. The king is the preferred copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DuplicateGroup {
    pub id: u32,
    pub king: FileId,
    pub members: Vec<FileId>,
}

/// What an API access key may do. Identical to Hydrus's Client API basic
/// permissions, including the numeric ids, so compatibility is a direct map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[repr(u8)]
pub enum Permission {
    ImportAndEditUrls = 0,
    ImportAndDeleteFiles = 1,
    EditFileTags = 2,
    SearchForAndFetchFiles = 3,
    ManagePages = 4,
    ManageCookiesAndHeaders = 5,
    ManageDatabase = 6,
    EditFileNotes = 7,
    EditFileRelationships = 8,
    EditFileRatings = 9,
    ManagePopups = 10,
    EditFileTimes = 11,
    CommitPending = 12,
    SeeLocalFilePaths = 13,
}

impl Permission {
    pub const ALL: [Permission; 14] = [
        Permission::ImportAndEditUrls,
        Permission::ImportAndDeleteFiles,
        Permission::EditFileTags,
        Permission::SearchForAndFetchFiles,
        Permission::ManagePages,
        Permission::ManageCookiesAndHeaders,
        Permission::ManageDatabase,
        Permission::EditFileNotes,
        Permission::EditFileRelationships,
        Permission::EditFileRatings,
        Permission::ManagePopups,
        Permission::EditFileTimes,
        Permission::CommitPending,
        Permission::SeeLocalFilePaths,
    ];

    /// The Hydrus `basic_permissions` integer.
    pub const fn hydrus_id(self) -> u8 {
        self as u8
    }

    pub fn from_hydrus_id(id: u8) -> Option<Self> {
        Permission::ALL.into_iter().find(|p| p.hydrus_id() == id)
    }

    /// Machine name, as serialized.
    pub fn name(self) -> &'static str {
        match self {
            Permission::ImportAndEditUrls => "import_and_edit_urls",
            Permission::ImportAndDeleteFiles => "import_and_delete_files",
            Permission::EditFileTags => "edit_file_tags",
            Permission::SearchForAndFetchFiles => "search_for_and_fetch_files",
            Permission::ManagePages => "manage_pages",
            Permission::ManageCookiesAndHeaders => "manage_cookies_and_headers",
            Permission::ManageDatabase => "manage_database",
            Permission::EditFileNotes => "edit_file_notes",
            Permission::EditFileRelationships => "edit_file_relationships",
            Permission::EditFileRatings => "edit_file_ratings",
            Permission::ManagePopups => "manage_popups",
            Permission::EditFileTimes => "edit_file_times",
            Permission::CommitPending => "commit_pending",
            Permission::SeeLocalFilePaths => "see_local_file_paths",
        }
    }

    /// Human label, as Hydrus shows it.
    pub fn label(self) -> &'static str {
        match self {
            Permission::ImportAndEditUrls => "import and edit urls",
            Permission::ImportAndDeleteFiles => "import and delete files",
            Permission::EditFileTags => "edit file tags",
            Permission::SearchForAndFetchFiles => "search for and fetch files",
            Permission::ManagePages => "manage pages",
            Permission::ManageCookiesAndHeaders => "manage cookies and headers",
            Permission::ManageDatabase => "manage database",
            Permission::EditFileNotes => "edit file notes",
            Permission::EditFileRelationships => "edit file relationships",
            Permission::EditFileRatings => "edit file ratings",
            Permission::ManagePopups => "manage popups",
            Permission::EditFileTimes => "edit file times",
            Permission::CommitPending => "commit pending",
            Permission::SeeLocalFilePaths => "see local file paths",
        }
    }

    /// Accepts the machine name, the human label, or the Hydrus integer.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        if let Ok(n) = s.parse::<u8>() {
            return Self::from_hydrus_id(n);
        }
        let norm = s.replace(['-', ' '], "_");
        Permission::ALL
            .into_iter()
            .find(|p| p.name() == norm || p.label().replace(' ', "_") == norm)
    }
}

/// A stored API access key. The key bytes are the table key, not stored here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessKeyRecord {
    pub name: String,
    pub permissions: Vec<Permission>,
    pub created_ms: u64,
    /// What the key may see, as the role whose content rules apply to it:
    /// admin (everything), moderator (what staff see), user, guest. The
    /// key itself acts as a bot (`Role::Bot`), never as this role.
    #[serde(default)]
    pub role: Role,
}

/// Someone's standing: a key holder's or an account's. Permissions say
/// what a key may do; the role says which content rules apply and, for
/// accounts, what they may manage. From least to most: guest (not signed
/// in), unverified (has an account nobody has approved yet: sees what a
/// guest sees, and has a profile of their own), user, moderator, admin,
/// owner (one per library).
///
/// Stored by variant position (postcard), so new roles go at the end;
/// order them with `rank`, never by declaration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Role {
    Admin,
    Moderator,
    #[default]
    User,
    Guest,
    Owner,
    Unverified,
    /// A key of its own (an agent, a script, an extension): not a person.
    /// It never passes a check for staff, whatever it may see; what it
    /// may do is its permissions, what it may see is set on the key.
    Bot,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        match s.trim().to_ascii_lowercase().as_str() {
            "owner" => Some(Role::Owner),
            "admin" | "administrator" => Some(Role::Admin),
            "moderator" | "mod" => Some(Role::Moderator),
            "user" => Some(Role::User),
            "unverified" => Some(Role::Unverified),
            "guest" => Some(Role::Guest),
            "bot" => Some(Role::Bot),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Admin => "admin",
            Role::Moderator => "moderator",
            Role::User => "user",
            Role::Unverified => "unverified",
            Role::Guest => "guest",
            Role::Bot => "bot",
        }
    }

    /// Guest 0, unverified 1, user 2, moderator 3, admin 4, owner 5. A bot
    /// stands where a user does: above guests, never staff.
    pub fn rank(self) -> u8 {
        match self {
            Role::Guest => 0,
            Role::Unverified => 1,
            Role::User | Role::Bot => 2,
            Role::Moderator => 3,
            Role::Admin => 4,
            Role::Owner => 5,
        }
    }

    /// A guest or an unverified account: sees what guests may see.
    pub fn is_guest_like(self) -> bool {
        !self.at_least(Role::User)
    }

    pub fn at_least(self, other: Role) -> bool {
        self.rank() >= other.rank()
    }

    pub fn is_staff(self) -> bool {
        self.at_least(Role::Moderator)
    }
}

/// Where an account comes from: made here, or vouched for by another
/// service that decides its role.
/// Stored with postcard, so externally tagged (`"local"`, `{"oidc": {...}}`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum UserSource {
    /// Signed up or created here, with a password.
    Local,
    /// Signed in through an OpenID Connect provider.
    Oidc { issuer: String, subject: String },
    /// Named by a trusted reverse proxy's headers (`name` as it sent it).
    Proxy { name: String },
    /// Pushed by another service through the role-sync API.
    Sync { source: String, name: String },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum UserStatus {
    #[default]
    Active,
    /// Signed up, waiting for a moderator (or above) to approve.
    Pending,
    /// Cannot sign in until re-enabled.
    Disabled,
}

/// An account. The id is the table key. Stored as JSON (not postcard) so
/// fields can be added later; give new fields `#[serde(default)]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRecord {
    pub name: String,
    /// Argon2id PHC string; None for accounts another service signs in.
    #[serde(default)]
    pub password_hash: Option<String>,
    pub role: Role,
    pub status: UserStatus,
    pub source: UserSource,
    pub created_ms: u64,
    #[serde(default)]
    pub last_login_ms: Option<u64>,
    /// The invite code used to sign up, if any.
    #[serde(default)]
    pub invite: Option<String>,
    /// Permissions another service set for this account, in place of its
    /// role's (never more than the source is allowed). None: the role's.
    #[serde(default)]
    pub permissions: Option<Vec<Permission>>,
    /// SHA-256 of the account's recovery code, when it has made one: the
    /// code and the name set a new password without the old one.
    #[serde(default)]
    pub recovery_hash: Option<[u8; 32]>,
}

/// A signed-in session. The table key is the SHA-256 of the token, so a
/// copy of the database cannot be used to sign in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub user_id: u32,
    pub created_ms: u64,
    pub expires_ms: u64,
    pub last_seen_ms: u64,
    /// What signed in, as it named itself or as its User-Agent said: for
    /// the account's own list of where it is signed in. Empty for
    /// sessions from before this was kept.
    #[serde(default)]
    pub device: String,
    /// The address it signed in from, when the server knew it.
    #[serde(default)]
    pub address: Option<String>,
}

/// An invite code: signing up with it skips approval while it has uses
/// left and has not expired. The code is the table key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteRecord {
    pub created_by: String,
    pub created_ms: u64,
    pub expires_ms: Option<u64>,
    pub max_uses: Option<u32>,
    pub uses: u32,
    #[serde(default)]
    pub note: String,
}

impl AccessKeyRecord {
    pub fn allows(&self, p: Permission) -> bool {
        self.permissions.contains(&p)
    }
}

// Background jobs (imports, downloads, later subscriptions and watchers).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Paused,
    Done,
    Failed,
    Cancelled,
}

impl JobState {
    /// True once the job will never run again.
    pub fn is_final(self) -> bool {
        matches!(
            self,
            JobState::Done | JobState::Failed | JobState::Cancelled
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    /// Import files from paths the daemon can see.
    ImportPaths,
    /// Download URLs: files, post pages or gallery pages, via downloader
    /// definitions.
    ImportUrls,
    /// A gallery search: a gallery url generator plus a query.
    Gallery,
    /// One check of one subscription query, scheduled by the daemon.
    Subscription,
    /// Download again files the library knows whose file is gone from
    /// disk, from the urls recorded for them. One item per file
    /// (`file:<id>`); only bytes with the file's own hash are kept.
    RecoverFiles,
}

/// One queued unit of work. `params` is the kind-specific JSON options
/// blob; the items table holds the per-source progress.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: u64,
    pub kind: JobKind,
    pub name: String,
    pub params: String,
    pub state: JobState,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub total: u32,
    pub done: u32,
    pub skipped: u32,
    pub failed: u32,
    pub error: Option<String>,
    /// Items that added a file to the library (done, with a file). Gallery
    /// pages and already-known files are done or skipped items, not files.
    pub files: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum JobItemStatus {
    Pending,
    Working,
    Done,
    Skipped,
    Failed,
}

/// One source (path or URL) inside a job.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JobItemRecord {
    pub source: String,
    pub status: JobItemStatus,
    /// Outcome detail: import status, skip reason or error text.
    pub note: String,
    pub file_id: Option<u32>,
    pub attempts: u32,
    pub updated_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JobLogLine {
    pub time_ms: u64,
    pub level: LogLevel,
    pub text: String,
}

/// A page of the interface: a named search. `query_json` is the API's
/// `PageQuery`; the store does not interpret it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageRecord {
    pub id: String,
    pub position: u32,
    pub kind: String,
    pub name: String,
    pub query_json: String,
    pub updated_ms: u64,
}
