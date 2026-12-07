//! The library: everything an interface needs, in one place.
//!
//! A library root holds `hyrust.redb`, an optional `hyrust.toml` that points
//! the file and thumbnail roots elsewhere (for example at an adopted Hydrus
//! `client_files`), and by default `files/`, `thumbnails/` and `tmp/`.
//!
//! The CLI and the daemon are thin layers over this crate so that import,
//! search, thumbnails and file operations behave identically everywhere. The
//! values it returns are the API's wire types from `hyrust-api-types`.

pub mod accounts;
pub mod identity;
pub mod activity;
pub mod arrange;
pub mod backup;
pub mod blocks;
pub mod config;
mod detail;
mod duplicates;
mod edits;
pub mod events;
mod import;
mod jobs;
pub mod network;
pub mod notices;
mod ops;
mod pages;
mod quality;
pub mod recover;
pub mod reports;
pub mod social;
mod rules;
mod search;
mod subscriptions;
pub mod tag_lines;
pub mod tagging;
pub mod visibility;
mod write;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hyrust_core::hash::{decode_hex, encode_hex};
use hyrust_core::{
    AccessKeyRecord, FileId, FileStoreLayout, Permission, ServiceId, ServiceKind, ServiceRecord,
    Sha256, now_ms,
};
use hyrust_index::{Index, IndexError, QueryError};
use hyrust_media::MediaError;
pub use hyrust_store::SCHEMA_VERSION;
use hyrust_store::{Store, StoreError, defaults};
use thiserror::Error;

pub use hyrust_api_types as types;
pub use hyrust_api_types::{
    AccessKeyInfo, DomainCount, FileDetail, FileSummary, ImportResult, ImportStatus, ImportSummary,
    LibraryStats, MimeCount, SearchRequest, SearchResult, ServiceInfo, SortField,
};

pub use config::{BackupConfig, LibraryConfig};
pub use events::EventBus;
pub use hyrust_api_types::{Change, ChangedField, LibraryActivity, LibraryEvent, PageInfo, Place};
pub use import::ImportOptions;
pub use ops::TagEdit;

#[derive(Debug, Error)]
pub enum LibraryError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Index(#[from] IndexError),
    #[error(transparent)]
    Media(#[from] MediaError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Tag(#[from] hyrust_core::TagError),
    #[error(transparent)]
    Query(#[from] QueryError),
    #[error("no library at {0}")]
    NotFound(PathBuf),
    #[error("a library already exists at {0}")]
    AlreadyExists(PathBuf),
    #[error("config: {0}")]
    Config(String),
    #[error("no such file {0}")]
    NoSuchFile(String),
    #[error("no such service {0:?}")]
    NoSuchService(String),
    #[error("no such job {0}")]
    NoSuchJob(u64),
    #[error("no such subscription {0}")]
    NoSuchSubscription(u64),
    #[error("no such page {0}")]
    NoSuchPage(String),
    #[error("{0}")]
    Invalid(String),
    /// Not allowed for this role (accounts).
    #[error("{0}")]
    Forbidden(String),
    /// Wrong name, password or session.
    #[error("{0}")]
    Unauthorized(String),
}

pub type Result<T> = std::result::Result<T, LibraryError>;

/// A key's holder is an admin, moderator or user; guests, the unverified
/// and the owner are people, not keys.
fn key_role(role: hyrust_core::Role) -> Result<()> {
    match role {
        hyrust_core::Role::Guest | hyrust_core::Role::Unverified | hyrust_core::Role::Owner => {
            Err(LibraryError::Invalid("a key's role is admin, moderator or user".into()))
        }
        _ => Ok(()),
    }
}

pub struct Library {
    root: PathBuf,
    pub store: Arc<Store>,
    pub index: Index,
    layout: FileStoreLayout,
    config: LibraryConfig,
    events: EventBus,
    /// ffmpeg and ffprobe, when found: video thumbnails and dimensions.
    video: Option<Arc<hyrust_media::VideoTools>>,
    /// Videos ffmpeg could not make a thumbnail of (by sha256), so they are
    /// not retried on every request until the daemon restarts.
    video_failed: std::sync::Mutex<std::collections::HashSet<String>>,
    /// The files some lists of tags hide, as last worked out: see
    /// `hidden_files_cached`.
    hidden_cache: std::sync::Mutex<Vec<visibility::HiddenEntry>>,
    /// Kicks and bans, as stored: read on every request (see `blocks`).
    blocks: std::sync::RwLock<Option<blocks::BlockState>>,
}

impl Library {
    pub fn db_path(root: &Path) -> PathBuf {
        root.join("hyrust.redb")
    }

    /// Create a new library. Fails if one already exists at the root.
    pub fn init(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        std::fs::create_dir_all(root)?;
        let db = Self::db_path(root);
        if db.exists() {
            return Err(LibraryError::AlreadyExists(root.to_path_buf()));
        }
        Store::create(&db)?;
        let lib = Self::open(root)?;
        lib.layout.create_dirs()?;
        Ok(lib)
    }

    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        let db = Self::db_path(&root);
        if !db.exists() {
            return Err(LibraryError::NotFound(root));
        }
        let config = LibraryConfig::load(&root)?;
        let layout = config.layout(&root);
        let store = Arc::new(Store::open(&db)?);
        let index = Index::new(Arc::clone(&store));
        Ok(Self {
            root,
            store,
            index,
            layout,
            video: hyrust_media::VideoTools::locate(config.ffmpeg.as_deref()).map(Arc::new),
            video_failed: Default::default(),
            hidden_cache: Default::default(),
            blocks: Default::default(),
            config,
            events: EventBus::new(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn layout(&self) -> &FileStoreLayout {
        &self.layout
    }

    pub fn config(&self) -> &LibraryConfig {
        &self.config
    }

    /// The ffmpeg in use for videos, if one was found.
    pub fn ffmpeg_path(&self) -> Option<&Path> {
        self.video.as_deref().map(|v| v.ffmpeg())
    }

    /// Scratch space for uploads in flight.
    pub fn tmp_dir(&self) -> Result<PathBuf> {
        let p = self.root.join("tmp");
        std::fs::create_dir_all(&p)?;
        Ok(p)
    }

    // Services

    pub fn services(&self) -> Result<Vec<ServiceRecord>> {
        Ok(self.store.read()?.services()?)
    }

    pub fn service(&self, id: ServiceId) -> Result<ServiceRecord> {
        self.store
            .read()?
            .service(id)?
            .ok_or_else(|| LibraryError::NoSuchService(id.to_string()))
    }

    /// Resolve a service by numeric id, hex key, or name.
    pub fn resolve_service(&self, spec: &str) -> Result<ServiceRecord> {
        let read = self.store.read()?;
        if let Ok(n) = spec.trim().parse::<u16>()
            && let Some(s) = read.service(ServiceId::new(n))?
        {
            return Ok(s);
        }
        if spec.len() == 64
            && let Ok(key) = decode_hex::<32>(spec)
            && let Some(s) = read.service_by_key(&key)?
        {
            return Ok(s);
        }
        read.service_by_name(spec)?
            .ok_or_else(|| LibraryError::NoSuchService(spec.to_string()))
    }

    fn service_of_kind(&self, kind: ServiceKind, preferred_name: &str) -> Result<ServiceRecord> {
        let all = self.services()?;
        all.iter()
            .find(|s| s.kind == kind && s.name.eq_ignore_ascii_case(preferred_name))
            .or_else(|| all.iter().find(|s| s.kind == kind))
            .cloned()
            .ok_or_else(|| LibraryError::NoSuchService(preferred_name.to_string()))
    }

    pub fn my_files(&self) -> Result<ServiceRecord> {
        self.service_of_kind(ServiceKind::LocalFiles, defaults::MY_FILES)
    }

    pub fn trash_service(&self) -> Result<ServiceRecord> {
        self.service_of_kind(ServiceKind::Trash, defaults::TRASH)
    }

    pub fn default_tag_service(&self) -> Result<ServiceRecord> {
        self.service_of_kind(ServiceKind::LocalTags, defaults::MY_TAGS)
    }

    // Files

    /// Resolve a file by SHA256 hex or numeric id.
    pub fn resolve_file(&self, reference: &str) -> Result<FileId> {
        let read = self.store.read()?;
        let reference = reference.trim();
        if reference.len() == 64 {
            let hash: Sha256 = reference
                .parse()
                .map_err(|_| LibraryError::NoSuchFile(reference.to_string()))?;
            return read
                .file_id_by_sha256(&hash)?
                .ok_or_else(|| LibraryError::NoSuchFile(reference.to_string()));
        }
        let id: u32 = reference
            .parse()
            .map_err(|_| LibraryError::NoSuchFile(reference.to_string()))?;
        let id = FileId::new(id);
        if read.file(id)?.is_none() {
            return Err(LibraryError::NoSuchFile(reference.to_string()));
        }
        Ok(id)
    }

    pub fn resolve_files(&self, references: &[String]) -> Result<Vec<FileId>> {
        references.iter().map(|r| self.resolve_file(r)).collect()
    }

    pub fn stats(&self) -> Result<LibraryStats> {
        let read = self.store.read()?;
        let mut domains = Vec::new();
        // held: every file domain and the trash; local: the domains the
        // inbox and archive are counted in (Hydrus's "my files"). A trashed
        // file keeps its inbox flag but is waiting for nothing.
        let mut held = roaring::RoaringBitmap::new();
        let mut local = roaring::RoaringBitmap::new();
        for s in read.services()? {
            if s.kind.is_file_domain() {
                let bm = read.domain_bitmap(s.id)?;
                held |= &bm;
                if s.kind == ServiceKind::LocalFiles {
                    local |= &bm;
                }
                domains.push(DomainCount {
                    files: bm.len(),
                    service: ServiceInfo::from(&s),
                });
            }
        }
        let inbox = read.inbox_bitmap()?;
        let mut mimes: Vec<MimeCount> = read
            .mime_counts()?
            .into_iter()
            .map(|(m, bm)| MimeCount {
                mime: m.mime_type().to_string(),
                name: m.display_name(),
                files: bm.intersection_len(&held),
            })
            .filter(|m| m.files > 0)
            .collect();
        mimes.sort_by_key(|m| std::cmp::Reverse(m.files));
        Ok(LibraryStats {
            files: held.len(),
            inbox: inbox.intersection_len(&local),
            archive: local.difference_len(&inbox),
            known_files: read.file_count()?,
            phashes: read.phash_count()?,
            tags: read.tag_count()?,
            mapping_events: read.mappings_log_len()?,
            urls: read.url_count()?,
            thumbnail_codecs: hyrust_media::available_encoders()
                .into_iter()
                .map(str::to_string)
                .collect(),
            domains,
            mimes,
        })
    }

    pub fn rebuild_index(&self) -> Result<hyrust_store::RebuildReport> {
        let report = self.store.rebuild_index()?;
        self.index.invalidate();
        self.emit(Change::IndexRebuilt);
        Ok(report)
    }

    // Access keys

    /// Create a key and return it as hex. It is shown once; only the prefix
    /// is listed afterwards.
    pub fn create_access_key(
        &self,
        name: &str,
        permissions: &[Permission],
        role: hyrust_core::Role,
    ) -> Result<String> {
        key_role(role)?;
        let mut w = self.store.write()?;
        let key = w.create_access_key(name, permissions, role, now_ms())?;
        w.commit()?;
        Ok(encode_hex(&key))
    }

    /// Change a key's role, by full key or unique prefix.
    pub fn set_access_key_role(
        &self,
        hex_or_prefix: &str,
        role: hyrust_core::Role,
    ) -> Result<bool> {
        key_role(role)?;
        let needle = hex_or_prefix.trim().to_ascii_lowercase();
        let keys = self.store.read()?.access_keys()?;
        let matches: Vec<[u8; 32]> = keys
            .into_iter()
            .map(|(k, _)| k)
            .filter(|k| encode_hex(k).starts_with(&needle))
            .collect();
        if matches.len() != 1 {
            return Ok(false);
        }
        let mut w = self.store.write()?;
        let changed = w.set_access_key_role(&matches[0], role)?;
        w.commit()?;
        if changed {
            self.emit(hyrust_api_types::Change::ContentRulesChanged);
        }
        Ok(changed)
    }

    pub fn verify_access_key(&self, hex: &str) -> Result<Option<AccessKeyRecord>> {
        let Ok(key) = decode_hex::<32>(hex.trim()) else {
            return Ok(None);
        };
        Ok(self.store.read()?.access_key(&key)?)
    }

    pub fn access_keys(&self) -> Result<Vec<AccessKeyInfo>> {
        Ok(self
            .store
            .read()?
            .access_keys()?
            .into_iter()
            .map(|(k, r)| AccessKeyInfo {
                key_prefix: encode_hex(&k[..4]),
                name: r.name,
                permissions: r.permissions,
                created_ms: r.created_ms,
                role: r.role,
            })
            .collect())
    }

    /// Revoke by full key or by unique prefix.
    pub fn revoke_access_key(&self, hex_or_prefix: &str) -> Result<bool> {
        let needle = hex_or_prefix.trim().to_ascii_lowercase();
        let keys = self.store.read()?.access_keys()?;
        let matches: Vec<[u8; 32]> = keys
            .into_iter()
            .map(|(k, _)| k)
            .filter(|k| encode_hex(k).starts_with(&needle))
            .collect();
        if matches.len() != 1 {
            return Ok(false);
        }
        let mut w = self.store.write()?;
        let removed = w.revoke_access_key(&matches[0])?;
        w.commit()?;
        Ok(removed)
    }
}
