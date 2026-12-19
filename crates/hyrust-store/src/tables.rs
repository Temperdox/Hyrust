//! Table definitions and record codecs.

use redb::{TableDefinition, WriteTransaction};
use roaring::RoaringBitmap;
use serde::{Serialize, de::DeserializeOwned};

use crate::Result;

// Canonical tables. These are the source of truth.

/// Store-wide counters and version. Keys are the `META_*` constants.
pub const META: TableDefinition<&str, u64> = TableDefinition::new("meta");
/// FileId -> postcard(FileMeta)
pub const FILES: TableDefinition<u32, &[u8]> = TableDefinition::new("files");
pub const SHA256_INDEX: TableDefinition<[u8; 32], u32> = TableDefinition::new("idx_sha256");
pub const MD5_INDEX: TableDefinition<[u8; 16], u32> = TableDefinition::new("idx_md5");
pub const SHA1_INDEX: TableDefinition<[u8; 20], u32> = TableDefinition::new("idx_sha1");
pub const BLAKE3_INDEX: TableDefinition<[u8; 32], u32> = TableDefinition::new("idx_blake3");
/// TagId -> cleaned tag string ("namespace:subtag" or "subtag")
pub const TAGS: TableDefinition<u32, &str> = TableDefinition::new("tags");
pub const TAGS_BY_NAME: TableDefinition<&str, u32> = TableDefinition::new("tags_by_name");
/// ServiceId -> postcard(ServiceRecord)
pub const SERVICES: TableDefinition<u16, &[u8]> = TableDefinition::new("services");
/// (file service, file) -> timestamp the file entered the domain
pub const FILE_DOMAIN: TableDefinition<(u16, u32), u64> = TableDefinition::new("file_domain");
/// (file service, file) -> postcard(DeletedFileRecord)
pub const DELETED_FILES: TableDefinition<(u16, u32), &[u8]> = TableDefinition::new("deleted_files");
/// seq -> postcard(MappingEvent). Append only.
pub const MAPPINGS_LOG: TableDefinition<u64, &[u8]> = TableDefinition::new("mappings_log");
/// (tag service, file, tag) -> who applied it ("ai:<key name>"), for mappings
/// with a known non-human origin. Absent means a person did it.
pub const MAPPING_ACTORS: TableDefinition<(u16, u32, u32), &str> = TableDefinition::new("mapping_actors");
/// Single row: `INBOX_KEY` -> serialized roaring bitmap of files awaiting review.
pub const INBOX: TableDefinition<&str, &[u8]> = TableDefinition::new("inbox");
/// FileId -> postcard(Vec<[u8; 8]>) perceptual hashes
pub const PHASHES: TableDefinition<u32, &[u8]> = TableDefinition::new("phashes");
/// Each file's colour signature (`hyrust_core::colour`, ten bytes), for
/// the booru's ambient colour; worked out in the background.
pub const COLOURS: TableDefinition<u32, &[u8]> = TableDefinition::new("colours");
/// url string -> url id
pub const URL_IDS: TableDefinition<&str, u32> = TableDefinition::new("url_ids");
/// url id -> url string
pub const URL_STRINGS: TableDefinition<u32, &str> = TableDefinition::new("url_strings");
/// FileId -> postcard(Vec<u32>) sorted url ids
pub const FILE_URLS: TableDefinition<u32, &[u8]> = TableDefinition::new("file_urls");
/// url id -> postcard(Vec<u32>) sorted file ids
pub const URL_FILES: TableDefinition<u32, &[u8]> = TableDefinition::new("url_files");
/// FileId -> postcard(Vec<(String, String)>) (name, text), sorted by name
pub const NOTES: TableDefinition<u32, &[u8]> = TableDefinition::new("notes");
/// (rating service, file) -> postcard(RatingValue)
pub const RATINGS: TableDefinition<(u16, u32), &[u8]> = TableDefinition::new("ratings");
/// group id -> postcard(DuplicateGroup)
pub const DUP_GROUPS: TableDefinition<u32, &[u8]> = TableDefinition::new("dup_groups");
/// FileId -> group id
pub const FILE_DUP_GROUP: TableDefinition<u32, u32> = TableDefinition::new("file_dup_group");
/// (smaller file, larger file) -> perceptual distance: a pair waiting for a decision
pub const POTENTIAL_PAIRS: TableDefinition<(u32, u32), u32> = TableDefinition::new("potential_pairs");
/// alternates group id -> postcard(Vec<u32>) member files
pub const ALT_GROUPS: TableDefinition<u32, &[u8]> = TableDefinition::new("alt_groups");
/// FileId -> alternates group id
pub const FILE_ALT_GROUP: TableDefinition<u32, u32> = TableDefinition::new("file_alt_group");
/// (smaller file, larger file) -> (): decided not related
pub const FALSE_POSITIVES: TableDefinition<(u32, u32), ()> = TableDefinition::new("false_positives");
/// API access key bytes -> postcard(AccessKeyRecord)
pub const ACCESS_KEYS: TableDefinition<[u8; 32], &[u8]> = TableDefinition::new("access_keys");
/// job id -> postcard(JobRecord)
pub const JOBS: TableDefinition<u64, &[u8]> = TableDefinition::new("jobs");
/// (job id, item index) -> postcard(JobItemRecord)
pub const JOB_ITEMS: TableDefinition<(u64, u32), &[u8]> = TableDefinition::new("job_items");
/// (job id, line seq) -> postcard(JobLogLine)
pub const JOB_LOG: TableDefinition<(u64, u32), &[u8]> = TableDefinition::new("job_log");
/// (job id, item index) -> JSON payload the runner attached (parsed post data)
pub const JOB_ITEM_PAYLOADS: TableDefinition<(u64, u32), &[u8]> =
    TableDefinition::new("job_item_payloads");
/// import id -> Hydrus downloader JSON the user imported (url classes, parsers, gugs)
pub const DOWNLOADER_IMPORTS: TableDefinition<u64, &[u8]> =
    TableDefinition::new("downloader_imports");
/// subscription id -> JSON of the subscription (the library owns the schema)
pub const SUBSCRIPTIONS: TableDefinition<u64, &[u8]> = TableDefinition::new("subscriptions");
/// Notices as JSON (`NoticeInfo`), by id.
pub const NOTICES: TableDefinition<u64, &[u8]> = TableDefinition::new("notices");
/// (subscription id, normalised post url) -> when it was first seen
pub const SUBSCRIPTION_SEEN: TableDefinition<(u64, &str), u64> =
    TableDefinition::new("subscription_seen");
/// page id -> postcard(PageRecord): the interface's pages and their orders
pub const PAGES: TableDefinition<&str, &[u8]> = TableDefinition::new("pages");
/// account id -> postcard(UserRecord)
pub const USERS: TableDefinition<u32, &[u8]> = TableDefinition::new("users");
/// lower-cased account name -> account id
pub const USER_NAMES: TableDefinition<&str, u32> = TableDefinition::new("user_names");
/// SHA-256 of a session token -> postcard(SessionRecord)
pub const SESSIONS: TableDefinition<[u8; 32], &[u8]> = TableDefinition::new("sessions");
/// invite code -> postcard(InviteRecord)
pub const INVITES: TableDefinition<&str, &[u8]> = TableDefinition::new("invites");
/// Small JSON settings documents by name ("network", "cookies").
pub const SETTINGS: TableDefinition<&str, &str> = TableDefinition::new("settings");
/// What an account keeps for itself, by (account, kind): its profile, its
/// avatar, its favourites and its votes. The library gives the kinds
/// their meaning; here they are bytes.
pub const USER_DATA: TableDefinition<(u32, &str), &[u8]> = TableDefinition::new("user_data");
/// A file's votes over all accounts: (up, down).
pub const POST_SCORES: TableDefinition<u32, (u32, u32)> = TableDefinition::new("post_scores");
/// Accounts' collections of files, as JSON.
pub const COLLECTIONS: TableDefinition<u64, &[u8]> = TableDefinition::new("collections");
/// Accounts' requests for a subscription, as JSON.
pub const SUB_REQUESTS: TableDefinition<u64, &[u8]> = TableDefinition::new("sub_requests");
/// The audit log: what was done by whom, as JSON, in order.
pub const AUDIT: TableDefinition<u64, &[u8]> = TableDefinition::new("audit");
/// What the quality scan found for a file: the long side its detail is
/// worth in the low 24 bits, and ten times the enlargement it estimated
/// above them (0: looked at, nothing to say, as for a video).
pub const QUALITY: TableDefinition<u32, u32> = TableDefinition::new("quality");
/// Files discarded (taken out of every domain as if never imported) and
/// when: what they leave behind is cleared once they have been gone a
/// while (`Library::clean_discarded`). An entry goes when the file comes
/// back. Created on first use, so a library from before it needs no
/// upgrade and an older program opens one that has it.
pub const DISCARDED: TableDefinition<u32, u64> = TableDefinition::new("discarded");
/// (tag service, bad tag) -> good tag: a sibling rule the service holds.
pub const TAG_SIBLINGS: TableDefinition<(u16, u32), u32> = TableDefinition::new("tag_siblings");
/// (tag service, child tag) -> postcard(Vec<u32>) parent tags the service holds.
pub const TAG_PARENTS: TableDefinition<(u16, u32), &[u8]> = TableDefinition::new("tag_parents");
/// tag service -> postcard(Vec<u16>): the services whose rules apply to it.
/// Absent: its own rules only, as in Hydrus by default.
pub const TAG_RULE_SOURCES: TableDefinition<u16, &[u8]> = TableDefinition::new("tag_rule_sources");
/// Nexus, the game library: game id -> the game as JSON. Created on first
/// use, so an older library needs no upgrade.
pub const GAMES: TableDefinition<u64, &[u8]> = TableDefinition::new("games");
/// Games deleted from Nexus: the game's old id -> what is remembered of it
/// as JSON (`DeletedGame`), so it is not added again unasked. Created on
/// first use, as `games`.
pub const DELETED_GAMES: TableDefinition<u64, &[u8]> = TableDefinition::new("deleted_games");
/// Nexus's queue on the server (site checks, downloads to the NAS): task
/// id -> JSON.
pub const NEXUS_TASKS: TableDefinition<u64, &[u8]> = TableDefinition::new("nexus_tasks");
/// Vellum, the stories app: story id -> the story as JSON (its chapters
/// listed, their text not). Created on first use, as `games`.
pub const STORIES: TableDefinition<u64, &[u8]> = TableDefinition::new("stories");
/// Vellum's chapter text: (story, chapter) -> HTML. Apart from the story
/// so a list of stories never reads text.
pub const STORY_CHAPTERS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("story_chapters");

// Derived tables. Rebuildable from the canonical ones.

/// (tag service, tag) -> serialized roaring bitmap of files
pub const TAG_BITMAPS: TableDefinition<(u16, u32), &[u8]> = TableDefinition::new("d_tag_bitmaps");
/// (tag service, tag) -> files that once had the tag and had it removed
pub const DELETED_TAG_BITMAPS: TableDefinition<(u16, u32), &[u8]> =
    TableDefinition::new("d_deleted_tag_bitmaps");
/// file service -> serialized roaring bitmap of files
pub const DOMAIN_BITMAPS: TableDefinition<u16, &[u8]> = TableDefinition::new("d_domain_bitmaps");
/// (tag service, file) -> postcard(Vec<u32>) sorted tag ids
pub const FILE_TAGS: TableDefinition<(u16, u32), &[u8]> = TableDefinition::new("d_file_tags");
/// Hydrus mime id -> bitmap of files with that type
pub const MIME_BITMAPS: TableDefinition<u16, &[u8]> = TableDefinition::new("d_mime_bitmaps");
/// Named boolean attributes (`FLAG_*`) -> bitmap
pub const FLAG_BITMAPS: TableDefinition<&str, &[u8]> = TableDefinition::new("d_flag_bitmaps");
/// (NumericField tag, value, file) -> (). Range scans answer numeric predicates.
pub const RANGE_INDEX: TableDefinition<(u8, u64, u32), ()> = TableDefinition::new("d_range_index");

pub const META_SCHEMA_VERSION: &str = "schema_version";
pub const META_NEXT_FILE_ID: &str = "next_file_id";
pub const META_NEXT_TAG_ID: &str = "next_tag_id";
pub const META_NEXT_SERVICE_ID: &str = "next_service_id";
pub const META_NEXT_SEQ: &str = "next_seq";
pub const META_NEXT_URL_ID: &str = "next_url_id";
pub const META_NEXT_GROUP_ID: &str = "next_group_id";
pub const META_NEXT_ALT_GROUP_ID: &str = "next_alt_group_id";
pub const META_NEXT_JOB_ID: &str = "next_job_id";
pub const META_NEXT_DOWNLOADER_IMPORT_ID: &str = "next_downloader_import_id";
pub const META_NEXT_SUBSCRIPTION_ID: &str = "next_subscription_id";
pub const META_NEXT_NOTICE_ID: &str = "next_notice_id";
pub const META_NEXT_USER_ID: &str = "next_user_id";
pub const META_NEXT_COLLECTION_ID: &str = "next_collection_id";
pub const META_NEXT_SUB_REQUEST_ID: &str = "next_sub_request_id";
pub const META_NEXT_AUDIT_ID: &str = "next_audit_id";
pub const META_NEXT_GAME_ID: &str = "next_game_id";
pub const META_NEXT_NEXUS_TASK_ID: &str = "next_nexus_task_id";
pub const META_NEXT_STORY_ID: &str = "next_story_id";
pub const META_NEXT_CHAPTER_ID: &str = "next_chapter_id";

pub const INBOX_KEY: &str = "inbox";
pub const FLAG_HAS_AUDIO: &str = "has_audio";
pub const FLAG_NO_AUDIO: &str = "no_audio";

/// Open every table once so read transactions can rely on them existing.
pub fn create_all(txn: &WriteTransaction) -> Result<()> {
    txn.open_table(META)?;
    txn.open_table(FILES)?;
    txn.open_table(SHA256_INDEX)?;
    txn.open_table(MD5_INDEX)?;
    txn.open_table(SHA1_INDEX)?;
    txn.open_table(BLAKE3_INDEX)?;
    txn.open_table(TAGS)?;
    txn.open_table(TAGS_BY_NAME)?;
    txn.open_table(SERVICES)?;
    txn.open_table(FILE_DOMAIN)?;
    txn.open_table(DELETED_FILES)?;
    txn.open_table(MAPPINGS_LOG)?;
    txn.open_table(MAPPING_ACTORS)?;
    txn.open_table(INBOX)?;
    txn.open_table(PHASHES)?;
    txn.open_table(COLOURS)?;
    txn.open_table(URL_IDS)?;
    txn.open_table(URL_STRINGS)?;
    txn.open_table(FILE_URLS)?;
    txn.open_table(URL_FILES)?;
    txn.open_table(NOTES)?;
    txn.open_table(RATINGS)?;
    txn.open_table(DUP_GROUPS)?;
    txn.open_table(FILE_DUP_GROUP)?;
    txn.open_table(POTENTIAL_PAIRS)?;
    txn.open_table(ALT_GROUPS)?;
    txn.open_table(FILE_ALT_GROUP)?;
    txn.open_table(FALSE_POSITIVES)?;
    txn.open_table(ACCESS_KEYS)?;
    txn.open_table(JOBS)?;
    txn.open_table(JOB_ITEMS)?;
    txn.open_table(JOB_LOG)?;
    txn.open_table(JOB_ITEM_PAYLOADS)?;
    txn.open_table(DOWNLOADER_IMPORTS)?;
    txn.open_table(SUBSCRIPTIONS)?;
    txn.open_table(NOTICES)?;
    txn.open_table(SUBSCRIPTION_SEEN)?;
    txn.open_table(PAGES)?;
    txn.open_table(SETTINGS)?;
    txn.open_table(USERS)?;
    txn.open_table(USER_NAMES)?;
    txn.open_table(SESSIONS)?;
    txn.open_table(INVITES)?;
    txn.open_table(USER_DATA)?;
    txn.open_table(POST_SCORES)?;
    txn.open_table(COLLECTIONS)?;
    txn.open_table(SUB_REQUESTS)?;
    txn.open_table(AUDIT)?;
    txn.open_table(QUALITY)?;
    txn.open_table(DISCARDED)?;
    create_derived(txn)
}

pub fn create_derived(txn: &WriteTransaction) -> Result<()> {
    txn.open_table(TAG_BITMAPS)?;
    txn.open_table(DELETED_TAG_BITMAPS)?;
    txn.open_table(DOMAIN_BITMAPS)?;
    txn.open_table(FILE_TAGS)?;
    txn.open_table(MIME_BITMAPS)?;
    txn.open_table(FLAG_BITMAPS)?;
    txn.open_table(RANGE_INDEX)?;
    Ok(())
}

pub fn delete_derived(txn: &WriteTransaction) -> Result<()> {
    txn.delete_table(TAG_BITMAPS)?;
    txn.delete_table(DELETED_TAG_BITMAPS)?;
    txn.delete_table(DOMAIN_BITMAPS)?;
    txn.delete_table(FILE_TAGS)?;
    txn.delete_table(MIME_BITMAPS)?;
    txn.delete_table(FLAG_BITMAPS)?;
    txn.delete_table(RANGE_INDEX)?;
    Ok(())
}

pub fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    Ok(postcard::to_allocvec(value)?)
}

pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    Ok(postcard::from_bytes(bytes)?)
}

/// JSON for records that will grow fields (accounts, sessions, invites):
/// unlike postcard, older records still read once a defaulted field is
/// added.
pub fn encode_json<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(value)?)
}

pub fn decode_json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    Ok(serde_json::from_slice(bytes)?)
}

pub fn encode_bitmap(bm: &RoaringBitmap) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(bm.serialized_size());
    bm.serialize_into(&mut out)?;
    Ok(out)
}

pub fn decode_bitmap(bytes: &[u8]) -> Result<RoaringBitmap> {
    Ok(RoaringBitmap::deserialize_from(bytes)?)
}

/// Read-modify-write a bitmap stored under `$key` in `$table`, removing the
/// row when the bitmap ends up empty.
#[macro_export]
#[doc(hidden)]
macro_rules! modify_bitmap {
    ($table:expr, $key:expr, |$bm:ident| $body:block) => {{
        let mut $bm = match $table.get($key)? {
            Some(g) => $crate::tables::decode_bitmap(g.value())?,
            None => ::roaring::RoaringBitmap::new(),
        };
        $body
        if $bm.is_empty() {
            $table.remove($key)?;
        } else {
            $table.insert($key, $crate::tables::encode_bitmap(&$bm)?.as_slice())?;
        }
    }};
}

/// Read-modify-write a sorted `Vec<u32>` stored as postcard under `$key`.
#[macro_export]
#[doc(hidden)]
macro_rules! modify_id_list {
    ($table:expr, $key:expr, |$list:ident| $body:block) => {{
        let mut $list: ::std::collections::BTreeSet<u32> = match $table.get($key)? {
            Some(g) => $crate::tables::decode::<Vec<u32>>(g.value())?.into_iter().collect(),
            None => ::std::collections::BTreeSet::new(),
        };
        $body
        if $list.is_empty() {
            $table.remove($key)?;
        } else {
            let v: Vec<u32> = $list.into_iter().collect();
            $table.insert($key, $crate::tables::encode(&v)?.as_slice())?;
        }
    }};
}
