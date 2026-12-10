//! Searching and fetching: `/get_files/*`. Hydrus's search syntax is
//! translated to the library's, OR groups are unioned per group, and file
//! metadata is rendered in the shape Hydrus clients parse.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Extension, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use hyrust_api_types::{FileDetail, SortField};
use hyrust_core::{FileId, Mime, Permission, RatingValue, ServiceId, ServiceKind, ServiceRecord};
use hyrust_library::Library;
use roaring::RoaringBitmap;
use serde_json::{Map, Value, json};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use super::args::Args;
use super::reply::{HyError, HyResult, ok};
use super::services::{self, KEY_ALL_KNOWN_TAGS, KEY_ALL_LOCAL_FILES, KEY_ALL_MY_FILES};
use crate::{Caller, SharedState, blocking};

// ---- the "files" parameters ----

/// Every file reference in the arguments, as the client gave it.
pub fn file_references(args: &Args) -> Result<Vec<String>, HyError> {
    let mut refs: Vec<String> = Vec::new();
    if let Some(n) = args.number("file_id")? {
        refs.push(n.to_string());
    }
    if let Some(ids) = args.typed::<Vec<i64>>("file_ids")? {
        refs.extend(ids.iter().map(|n| n.to_string()));
    }
    if let Some(h) = args.text("hash") {
        refs.push(h);
    }
    if let Some(hs) = args.strings("hashes")? {
        refs.extend(hs);
    }
    if refs.is_empty() {
        return Err(HyError::bad_request("no file_id, file_ids, hash or hashes given"));
    }
    Ok(refs)
}

/// The files the arguments name; an unknown one is a 404.
pub async fn resolve_files(lib: &Arc<Library>, args: &Args) -> Result<Vec<FileId>, HyError> {
    let refs = file_references(args)?;
    let lib = Arc::clone(lib);
    Ok(blocking(move || lib.resolve_files(&refs)).await?)
}

/// The caller's files among those named: hidden ones are dropped as if
/// they did not exist.
pub async fn resolve_visible(state: &SharedState, caller: &Caller, args: &Args) -> Result<Vec<FileId>, HyError> {
    let ids = resolve_files(&state.library, args).await?;
    let hidden = crate::visibility::hidden(state, caller).await?;
    Ok(hyrust_library::visibility::visible_ids(&ids, hidden.as_deref()))
}

// ---- search syntax ----

enum Term {
    /// A term the library understands as given.
    Plain(String),
    Limit(usize),
    Hashes(Vec<String>),
    Skip,
}

fn unit_number(s: &str, units: &[(&str, &str)]) -> Option<String> {
    let s = s.trim().replace(',', "");
    let (num, rest) = match s.find(|c: char| !(c.is_ascii_digit() || c == '.')) {
        Some(i) => (&s[..i], s[i..].trim()),
        None => (s.as_str(), ""),
    };
    if num.is_empty() {
        return None;
    }
    if rest.is_empty() {
        return Some(num.to_string());
    }
    let suffix = units.iter().find(|(long, _)| rest.eq_ignore_ascii_case(long)).map(|(_, short)| *short)?;
    Some(format!("{num}{suffix}"))
}

const SIZE_UNITS: &[(&str, &str)] = &[
    ("b", "b"),
    ("bytes", "b"),
    ("kb", "kb"),
    ("kilobytes", "kb"),
    ("mb", "mb"),
    ("megabytes", "mb"),
    ("gb", "gb"),
    ("gigabytes", "gb"),
];
const TIME_UNITS: &[(&str, &str)] = &[
    ("ms", "ms"),
    ("milliseconds", "ms"),
    ("s", "s"),
    ("seconds", "s"),
    ("second", "s"),
    ("minutes", "m"),
    ("minute", "m"),
    ("hours", "h"),
    ("hour", "h"),
    ("days", "d"),
    ("day", "d"),
];
const PIXEL_UNITS: &[(&str, &str)] = &[("px", ""), ("pixels", ""), ("pixel", "")];

/// Hydrus's spoken predicates to the library's compact ones.
fn translate(term: &str) -> Result<Term, HyError> {
    let raw = term.trim();
    let (neg, body) = match raw.strip_prefix('-') {
        Some(r) => ("-", r.trim()),
        None => ("", raw),
    };
    let Some(sys) = body.strip_prefix("system:") else {
        return Ok(Term::Plain(raw.to_string()));
    };
    let s = sys.trim().to_ascii_lowercase();
    let unsupported = |what: &str| Err(HyError::bad_request(format!("system predicate not supported: {what}")));
    match s.as_str() {
        "everything" => return Ok(Term::Plain(format!("{neg}system:everything"))),
        "inbox" => return Ok(Term::Plain(format!("{neg}system:inbox"))),
        "archive" | "archived" => return Ok(Term::Plain(format!("{neg}system:archive"))),
        "has audio" => return Ok(Term::Plain(format!("{neg}system:has audio"))),
        "no audio" => return Ok(Term::Plain(format!("{neg}system:no audio"))),
        _ => {}
    }
    for key in ["limit", "limit =", "limit:"] {
        if let Some(rest) = s.strip_prefix(key) {
            let n: usize = rest.trim().trim_start_matches('=').trim().parse().map_err(|_| HyError::bad_request("system:limit needs a number"))?;
            return Ok(Term::Limit(n));
        }
    }
    for key in ["hash =", "hash is", "hash:", "hash"] {
        if let Some(rest) = s.strip_prefix(key) {
            let rest = rest.trim();
            if rest.ends_with("md5") || rest.ends_with("sha1") || rest.ends_with("sha512") {
                return unsupported("system:hash with a hash type other than sha256");
            }
            let hashes: Vec<String> = rest.trim_end_matches("sha256").split(|c: char| c == ',' || c.is_whitespace()).map(str::trim).filter(|h| !h.is_empty()).map(str::to_string).collect();
            if hashes.is_empty() {
                return Err(HyError::bad_request("system:hash needs at least one hash"));
            }
            return Ok(if neg.is_empty() { Term::Hashes(hashes) } else { Term::Skip });
        }
    }
    for key in ["filetype =", "filetype is", "filetype:", "filetype", "mime =", "mime:"] {
        if let Some(rest) = s.strip_prefix(key) {
            let mut kinds = Vec::new();
            for k in rest.split(',').map(str::trim).filter(|k| !k.is_empty()) {
                let k = k.trim_start_matches('=').trim();
                let mapped = match k {
                    "image" | "images" => "image".to_string(),
                    "video" | "videos" => "video".to_string(),
                    "audio" => "audio".to_string(),
                    "animation" | "animations" => "animation".to_string(),
                    k if k.contains('/') => Mime::ALL
                        .iter()
                        .find(|m| m.mime_type().eq_ignore_ascii_case(k))
                        .map(|m| m.extension().to_string())
                        .ok_or_else(|| HyError::bad_request(format!("unknown filetype {k}")))?,
                    k => k.to_string(),
                };
                kinds.push(mapped);
            }
            return Ok(Term::Plain(format!("{neg}system:filetype={}", kinds.join(","))));
        }
    }
    // numeric predicates: field, operator, value with units
    type Field = (&'static [&'static str], &'static str, &'static [(&'static str, &'static str)]);
    let fields: &[Field] = &[
        (&["filesize", "file size", "size"], "size", SIZE_UNITS),
        (&["width"], "width", PIXEL_UNITS),
        (&["height"], "height", PIXEL_UNITS),
        (&["duration"], "duration", TIME_UNITS),
        (&["number of frames", "num frames", "frames"], "frames", &[]),
        (&["import time", "time imported", "imported"], "imported", TIME_UNITS),
    ];
    for (names, field, units) in fields {
        for name in names.iter() {
            if let Some(rest) = s.strip_prefix(name) {
                let rest = rest.trim().trim_start_matches(':').trim();
                // Hydrus's date forms: "since 2026-08-15", "before ...",
                // "on/around/day of ...", and relative "since 7 days ago".
                if *field == "imported" {
                    let worded = [("since", ">="), ("after", ">="), ("before", "<"), ("on", "="), ("around", "="), ("day of", "=")]
                        .iter()
                        .find_map(|(w, op)| rest.strip_prefix(w).filter(|v| v.starts_with(' ')).map(|v| (*op, v.trim())));
                    if let Some((op, value)) = worded {
                        // a calendar date (the search parser checks it)
                        let b = value.as_bytes();
                        if b.len() >= 10 && b[4] == b'-' && b[7] == b'-' && b[..10].iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) {
                            return Ok(Term::Plain(format!("{neg}system:imported{op}{}", &value[..10])));
                        }
                        // "since 7 days ago" is newer than that age: imported<7d
                        let age = value.trim_end_matches("ago").trim();
                        let age = unit_number(age, units).ok_or_else(|| HyError::bad_request(format!("cannot read the value in system:{s}")))?;
                        let op = match op {
                            ">=" => "<",
                            "<" => ">",
                            _ => "=",
                        };
                        return Ok(Term::Plain(format!("{neg}system:imported{op}{age}")));
                    }
                }
                let (op, value) = ["<=", ">=", "!=", "~=", "<", ">", "=", "is"]
                    .iter()
                    .find_map(|op| rest.strip_prefix(op).map(|v| (*op, v.trim())))
                    .unwrap_or(("=", rest));
                let op = match op {
                    "is" => "=",
                    "~=" => return unsupported("approximate (~=) comparisons"),
                    "!=" => return unsupported("not-equal comparisons"),
                    o => o,
                };
                let value = unit_number(value, units).ok_or_else(|| HyError::bad_request(format!("cannot read the value in system:{s}")))?;
                return Ok(Term::Plain(format!("{neg}system:{field}{op}{value}")));
            }
        }
    }
    unsupported(&format!("system:{s}"))
}

/// A Hydrus search, with its OR groups and the extras some predicates carry.
pub struct Search {
    base: Vec<String>,
    groups: Vec<Vec<String>>,
    pub limit: Option<usize>,
    hashes: Vec<String>,
}

pub fn parse_search(tags: &[Value]) -> Result<Search, HyError> {
    let mut search = Search { base: Vec::new(), groups: Vec::new(), limit: None, hashes: Vec::new() };
    let push = |t: &str, into: &mut Vec<String>, search_limit: &mut Option<usize>, hashes: &mut Vec<String>| -> Result<(), HyError> {
        match translate(t)? {
            Term::Plain(p) => into.push(p),
            Term::Limit(n) => *search_limit = Some(n),
            Term::Hashes(h) => hashes.extend(h),
            Term::Skip => {}
        }
        Ok(())
    };
    for item in tags {
        match item {
            Value::String(t) => {
                let (mut limit, mut hashes) = (search.limit, Vec::new());
                push(t, &mut search.base, &mut limit, &mut hashes)?;
                search.limit = limit;
                search.hashes.extend(hashes);
            }
            Value::Array(alts) => {
                let mut group = Vec::new();
                for alt in alts {
                    let Value::String(t) = alt else {
                        return Err(HyError::bad_request("an OR group may only hold tags"));
                    };
                    let (mut limit, mut hashes) = (None, Vec::new());
                    push(t, &mut group, &mut limit, &mut hashes)?;
                    if !hashes.is_empty() || limit.is_some() {
                        return Err(HyError::bad_request("system:hash and system:limit cannot be inside an OR group"));
                    }
                }
                if !group.is_empty() {
                    search.groups.push(group);
                }
            }
            _ => return Err(HyError::bad_request("tags must be strings or lists of strings")),
        }
    }
    Ok(search)
}

/// The matching set across the file domains (unioned), honouring OR groups.
pub fn run_search(lib: &Library, search: &Search, domains: &[ServiceId], tag_domain: Option<ServiceId>) -> Result<RoaringBitmap, HyError> {
    let td = tag_domain.map(|s| s.raw().to_string());
    let bitmap = |terms: &[String]| -> Result<RoaringBitmap, HyError> {
        let mut out = RoaringBitmap::new();
        for d in domains {
            out |= lib.search_bitmap(terms, Some(&d.raw().to_string()), td.as_deref())?;
        }
        Ok(out)
    };
    let mut result = bitmap(&search.base)?;
    for group in &search.groups {
        let mut union = RoaringBitmap::new();
        for alt in group {
            union |= bitmap(std::slice::from_ref(alt))?;
        }
        result &= union;
    }
    if !search.hashes.is_empty() {
        let mut wanted = RoaringBitmap::new();
        for h in &search.hashes {
            if let Ok(id) = lib.resolve_file(h) {
                wanted.insert(id.raw());
            }
        }
        result &= wanted;
    }
    Ok(result)
}

fn sort_of(n: i64) -> SortField {
    match n {
        0 => SortField::Size,
        1 => SortField::Duration,
        4 => SortField::Random,
        5 => SortField::Width,
        6 => SortField::Height,
        16 => SortField::NumFrames,
        20 => SortField::Id,
        _ => SortField::ImportTime,
    }
}

pub async fn search_files(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let args = Args::from_query(req.uri().query());
    let tags: Vec<Value> = args.typed("tags")?.unwrap_or_default();
    let search = parse_search(&tags)?;
    let sort = sort_of(args.number("file_sort_type")?.unwrap_or(2));
    let ascending = args.flag("file_sort_asc", true)?;
    let want_ids = args.flag("return_file_ids", true)?;
    let want_hashes = args.flag("return_hashes", false)?;
    let services = services::load(&state.library).await?;
    let domains = services::file_domain_ids(&services, &args)?;
    let tag_domain = services::tag_domain_id(&services, &args)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let (ids, hashes) = blocking(move || {
        let mut matches = run_search(&lib, &search, &domains, tag_domain).map_err(|e| hyrust_library::LibraryError::Invalid(e.message))?;
        if let Some(h) = &hidden {
            matches -= h.as_ref();
        }
        let mut ordered = lib.order(&matches, sort, !ascending, None)?;
        if let Some(n) = search.limit {
            ordered.truncate(n);
        }
        let hashes = if want_hashes { lib.sha256s(&ordered)?.into_iter().flatten().collect() } else { Vec::<String>::new() };
        Ok((ordered.into_iter().map(|f| f.raw()).collect::<Vec<u32>>(), hashes))
    })
    .await?;
    let mut body = Map::new();
    if want_ids {
        body.insert("file_ids".into(), json!(ids));
    }
    if want_hashes {
        body.insert("hashes".into(), json!(hashes));
    }
    Ok(ok(Value::Object(body)))
}

pub async fn file_hashes(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let args = Args::from_query(req.uri().query());
    let source = args.text("source_hash_type").unwrap_or_else(|| "sha256".into());
    let desired = args.text("desired_hash_type").unwrap_or_else(|| "sha256".into());
    if source != "sha256" {
        return Err(HyError::unsupported("only sha256 source hashes are supported"));
    }
    let refs = file_references(&args)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let pairs = blocking(move || {
        let mut out = Map::new();
        for r in refs {
            let Ok(id) = lib.resolve_file(&r) else { continue };
            if crate::visibility::is_hidden(&hidden, id.raw()) {
                continue;
            }
            let Some(d) = lib.detail(id)? else { continue };
            let value = match desired.as_str() {
                "sha256" => Some(d.summary.sha256.clone()),
                "md5" => d.md5.clone(),
                "sha1" => d.sha1.clone(),
                _ => None,
            };
            if let Some(v) = value {
                out.insert(d.summary.sha256.clone(), json!(v));
            }
        }
        Ok(out)
    })
    .await?;
    Ok(ok(json!({ "hashes": pairs })))
}

// ---- metadata ----

/// Hydrus's human name for a filetype.
fn human_name(m: Mime) -> String {
    let s = match m.hydrus_id() {
        1 => "jpeg",
        2 => "png",
        3 => "animated gif",
        4 => "bitmap",
        5 => "flash",
        7 => "icon",
        8 => "html",
        9 => "flv",
        10 => "pdf",
        11 => "zip",
        13 => "mp3",
        14 => "mp4",
        15 => "ogg",
        16 => "flac",
        17 => "wma",
        18 => "wmv",
        20 => "matroska",
        21 => "webm",
        22 => "json",
        23 => "apng",
        25 => "mpeg",
        26 => "quicktime",
        27 => "avi",
        30 => "plaintext",
        31 => "rar",
        32 => "7z",
        33 => "webp",
        34 => "tiff",
        35 => "psd",
        36 => "m4a",
        45 => "clip",
        46 => "wave",
        47 => "ogv",
        48 => "matroska audio",
        49 => "mp4 audio",
        52 => "windows exe",
        54 => "sai2",
        55 => "krita",
        56 => "svg",
        57 => "xcf",
        58 => "gzip",
        61 => "heif",
        63 => "heic",
        65 => "avif",
        68 => "static gif",
        69 => "procreate",
        70 => "qoi",
        71 => "epub",
        72 => "djvu",
        73 => "cbz",
        74 => "ugoira",
        75 => "rtf",
        76 => "docx",
        77 => "xlsx",
        78 => "pptx",
        83 => "animated webp",
        85 => "jxl",
        88 => "animated jxl",
        _ => return m.extension().to_string(),
    };
    s.to_string()
}

fn secs(ms: u64, with_ms: bool) -> Value {
    if with_ms { json!(ms as f64 / 1000.0) } else { json!(ms / 1000) }
}

fn thumbnail_dims(w: Option<u32>, h: Option<u32>) -> (Value, Value) {
    const BOX: f64 = 200.0;
    match (w, h) {
        (Some(w), Some(h)) if w > 0 && h > 0 => {
            let scale = (BOX / w as f64).min(BOX / h as f64).min(1.0);
            (json!((w as f64 * scale).round().max(1.0) as u32), json!((h as f64 * scale).round().max(1.0) as u32))
        }
        _ => (Value::Null, Value::Null),
    }
}

fn rating_value(v: &RatingValue) -> Value {
    match v {
        RatingValue::Like(b) => json!(b),
        RatingValue::Numerical(f) => json!((f * 5.0).round() as i64),
        RatingValue::IncDec(n) => json!(n),
    }
}

/// One file's metadata entry in Hydrus's shape.
pub fn metadata_entry(d: &FileDetail, services: &[ServiceRecord], o: &MetadataOptions) -> Value {
    let s = &d.summary;
    let mime = Mime::ALL.iter().copied().find(|m| m.mime_type() == s.mime).unwrap_or(Mime::ApplicationOctetStream);
    let by_id = |id: u16| services.iter().find(|x| x.id.raw() == id);
    let key_of = |id: u16| by_id(id).map(services::service_key).unwrap_or_default();
    if o.identifiers_only {
        return json!({ "file_id": s.id, "hash": s.sha256 });
    }
    let (tw, th) = thumbnail_dims(s.width, s.height);
    let mut e = json!({
        "file_id": s.id,
        "hash": s.sha256,
        "size": s.size,
        "mime": s.mime,
        "filetype_forced": false,
        "filetype_human": human_name(mime),
        "filetype_enum": mime.hydrus_id(),
        "ext": format!(".{}", mime.extension()),
        "width": s.width,
        "height": s.height,
        "duration": s.duration_ms,
        "has_audio": s.has_audio.unwrap_or(false),
        "num_frames": s.num_frames,
        "num_words": Value::Null,
    });
    let m = e.as_object_mut().expect("object");
    if o.basic_only {
        if o.blurhash {
            m.insert("blurhash".into(), Value::Null);
        }
        return e;
    }
    m.insert("thumbnail_width".into(), tw);
    m.insert("thumbnail_height".into(), th);
    m.insert("time_modified".into(), d.modified_time_ms.map(|t| secs(t, o.milliseconds)).unwrap_or(Value::Null));
    let mut details = Map::new();
    if let Some(t) = d.modified_time_ms {
        details.insert("local".into(), secs(t, o.milliseconds));
    }
    m.insert("time_modified_details".into(), Value::Object(details));

    let mut current = Map::new();
    let mut in_local = false;
    let mut in_trash = false;
    for dom in &d.domains {
        let kind = by_id(dom.service_id).map(|x| x.kind);
        if kind == Some(ServiceKind::LocalFiles) {
            in_local = true;
        }
        if kind == Some(ServiceKind::Trash) {
            in_trash = true;
        }
        current.insert(key_of(dom.service_id), json!({ "time_imported": secs(dom.since_ms, o.milliseconds) }));
    }
    if in_local || in_trash {
        current.insert(KEY_ALL_LOCAL_FILES.into(), json!({ "time_imported": secs(s.import_time_ms, o.milliseconds) }));
    }
    if in_local {
        current.insert(KEY_ALL_MY_FILES.into(), json!({ "time_imported": secs(s.import_time_ms, o.milliseconds) }));
    }
    let mut deleted = Map::new();
    for del in &d.deleted_from {
        deleted.insert(
            key_of(del.service_id),
            json!({ "time_deleted": secs(del.deleted_at_ms, o.milliseconds), "time_imported": secs(s.import_time_ms, o.milliseconds) }),
        );
    }
    m.insert("file_services".into(), json!({ "current": current, "deleted": deleted }));
    m.insert("ipfs_multihashes".into(), json!({}));
    m.insert("blurhash".into(), Value::Null);
    m.insert("pixel_hash".into(), Value::Null);
    m.insert("is_inbox".into(), json!(s.inbox));
    m.insert("is_local".into(), json!(in_local || in_trash));
    m.insert("is_trashed".into(), json!(in_trash));
    m.insert("is_deleted".into(), json!(!(in_local || in_trash) && !d.deleted_from.is_empty()));
    for flag in ["has_exif", "has_xmp", "has_iptc", "has_human_readable_embedded_metadata", "has_software_source", "has_icc_profile", "has_transparency"] {
        m.insert(flag.into(), json!(false));
    }
    m.insert("known_urls".into(), json!(d.urls));
    if o.detailed_urls {
        m.insert("detailed_known_urls".into(), json!(o.url_details.get(&s.id).cloned().unwrap_or_default()));
    }
    let mut ratings = Map::new();
    for r in &d.ratings {
        ratings.insert(key_of(r.service_id), rating_value(&r.value));
    }
    for svc in services.iter().filter(|x| x.kind.is_rating()) {
        ratings.entry(services::service_key(svc)).or_insert(Value::Null);
    }
    m.insert("ratings".into(), Value::Object(ratings));

    let mut tags = Map::new();
    let mut all: Vec<String> = Vec::new();
    let mut all_display: Vec<String> = Vec::new();
    for svc in services.iter().filter(|x| x.kind.is_tag_domain()) {
        let entry = d.tags.iter().find(|t| t.service_id == svc.id.raw());
        let mine: Vec<String> = entry.map(|t| t.tags.clone()).unwrap_or_default();
        let shown: Vec<String> = entry.map(|t| if t.display.is_empty() { t.tags.clone() } else { t.display.clone() }).unwrap_or_default();
        all.extend(mine.iter().cloned());
        all_display.extend(shown.iter().cloned());
        let storage = if mine.is_empty() { json!({}) } else { json!({ "0": mine }) };
        let display = if shown.is_empty() { json!({}) } else { json!({ "0": shown }) };
        tags.insert(services::service_key(svc), json!({ "storage_tags": storage, "display_tags": display }));
    }
    all.sort();
    all.dedup();
    all_display.sort();
    all_display.dedup();
    let storage = if all.is_empty() { json!({}) } else { json!({ "0": all }) };
    let display = if all_display.is_empty() { json!({}) } else { json!({ "0": all_display }) };
    tags.insert(KEY_ALL_KNOWN_TAGS.into(), json!({ "storage_tags": storage, "display_tags": display }));
    m.insert("tags".into(), Value::Object(tags));
    if o.notes {
        let notes: Map<String, Value> = d.notes.iter().map(|n| (n.name.clone(), json!(n.text))).collect();
        m.insert("notes".into(), Value::Object(notes));
    }
    m.insert(
        "file_viewing_statistics".into(),
        json!([
            { "canvas_type": 0, "canvas_type_pretty": "media viewer", "views": 0, "viewtime": 0, "last_viewed_timestamp": Value::Null },
            { "canvas_type": 1, "canvas_type_pretty": "preview viewer", "views": 0, "viewtime": 0, "last_viewed_timestamp": Value::Null },
            { "canvas_type": 4, "canvas_type_pretty": "client api viewer", "views": 0, "viewtime": 0, "last_viewed_timestamp": Value::Null },
        ]),
    );
    e
}

#[derive(Default)]
pub struct MetadataOptions {
    pub identifiers_only: bool,
    pub basic_only: bool,
    pub detailed_urls: bool,
    pub blurhash: bool,
    pub milliseconds: bool,
    pub notes: bool,
    pub url_details: BTreeMap<u32, Vec<Value>>,
}

pub async fn file_metadata(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let args = Args::from_query(req.uri().query());
    let mut o = MetadataOptions {
        identifiers_only: args.flag("only_return_identifiers", false)?,
        basic_only: args.flag("only_return_basic_information", false)?,
        detailed_urls: args.flag("detailed_url_information", false)?,
        blurhash: args.flag("include_blurhash", false)?,
        milliseconds: args.flag("include_milliseconds", false)?,
        notes: args.flag("include_notes", false)?,
        url_details: BTreeMap::new(),
    };
    let with_services = args.flag("include_services_object", true)?;
    let refs = file_references(&args)?;
    let services = services::load(&state.library).await?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let details: Vec<(String, Option<FileDetail>)> = blocking(move || {
        let mut out = Vec::new();
        for r in refs {
            match lib.resolve_file(&r) {
                // A hidden file looks like an unknown hash.
                Ok(id) if hyrust_library::visibility::is_hidden(id, hidden.as_deref()) => out.push((r, None)),
                Ok(id) => out.push((r, lib.detail(id)?)),
                // Unknown hashes come back as empty records; unknown ids are an error.
                Err(_) if r.len() == 64 => out.push((r, None)),
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    })
    .await?;
    if o.detailed_urls {
        let set = state.jobs.downloaders().read().unwrap_or_else(|p| p.into_inner());
        for (_, d) in details.iter() {
            if let Some(d) = d {
                let list: Vec<Value> = d.urls.iter().map(|u| super::urls::url_info(&set, u)).collect();
                o.url_details.insert(d.summary.id, list);
            }
        }
    }
    let metadata: Vec<Value> = details
        .iter()
        .map(|(r, d)| match d {
            Some(d) => metadata_entry(d, &services, &o),
            None => json!({ "file_id": Value::Null, "hash": r }),
        })
        .collect();
    let mut body = json!({ "metadata": metadata });
    if with_services {
        body["services"] = json!(services::services_object(&services));
    }
    Ok(ok(body))
}

// ---- content ----

async fn one_file(state: &SharedState, caller: &Caller, args: &Args) -> Result<FileId, HyError> {
    let ids = resolve_files(&state.library, args).await?;
    let id = ids.into_iter().next().ok_or_else(|| HyError::bad_request("no file given"))?;
    let hidden = crate::visibility::hidden(state, caller).await?;
    if crate::visibility::is_hidden(&hidden, id.raw()) {
        return Err(HyError::not_found("that file does not exist"));
    }
    Ok(id)
}

pub async fn file(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let args = Args::from_query(req.uri().query());
    let download = args.flag("download", false)?;
    let id = one_file(&state, &caller, &args).await?;
    let lib = Arc::clone(&state.library);
    let Some((path, mime)) = blocking(move || lib.content_path(id)).await? else {
        return Err(HyError::not_found("that file is not local"));
    };
    if !path.exists() {
        return Err(HyError::not_found("that file is missing from the file store"));
    }
    let mut res = ServeFile::new(&path)
        .oneshot(req)
        .await
        .map_err(|e| HyError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .into_response();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let disposition = if download { format!("attachment; filename=\"{name}\"") } else { format!("inline; filename=\"{name}\"") };
    if let Ok(v) = HeaderValue::from_str(&disposition) {
        res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    if let Ok(v) = HeaderValue::from_str(mime.mime_type()) {
        res.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    res.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if matches!(mime, Mime::ImageSvg | Mime::TextHtml) {
        res.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; sandbox"));
    }
    Ok(res)
}

/// A 1x1 transparent PNG: Hydrus never answers a thumbnail request with a
/// 404, so files without one get this.
const BLANK_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
    0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0x00, 0x02, 0x00,
    0x00, 0x05, 0x00, 0x01, 0xe2, 0x26, 0x05, 0x9b, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

pub async fn thumbnail(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let args = Args::from_query(req.uri().query());
    let id = one_file(&state, &caller, &args).await?;
    let lib = Arc::clone(&state.library);
    let (bytes, mime) = match blocking(move || lib.thumbnail(id)).await? {
        Some((bytes, mime)) => (bytes, mime.mime_type().to_string()),
        None => (BLANK_PNG.to_vec(), "image/png".to_string()),
    };
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable".to_string()),
        ],
        Body::from(bytes),
    )
        .into_response())
}

pub async fn file_path(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::SearchForAndFetchFiles)?;
    caller.require(Permission::SeeLocalFilePaths)?;
    let args = Args::from_query(req.uri().query());
    let id = one_file(&state, &caller, &args).await?;
    let lib = Arc::clone(&state.library);
    let Some((path, mime)) = blocking(move || lib.content_path(id)).await? else {
        return Err(HyError::not_found("that file is not local"));
    };
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    Ok(ok(json!({ "path": path.to_string_lossy(), "filetype": mime.mime_type(), "size": size })))
}

pub async fn thumbnail_path(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::SearchForAndFetchFiles)?;
    caller.require(Permission::SeeLocalFilePaths)?;
    let args = Args::from_query(req.uri().query());
    let with_type = args.flag("include_thumbnail_filetype", false)?;
    let id = one_file(&state, &caller, &args).await?;
    let lib = Arc::clone(&state.library);
    let (path, mime) = blocking(move || {
        let Some(d) = lib.detail(id)? else {
            return Err(hyrust_library::LibraryError::NoSuchFile(id.raw().to_string()));
        };
        let hash: hyrust_core::Sha256 = d.summary.sha256.parse().map_err(|_| hyrust_library::LibraryError::NoSuchFile(d.summary.sha256.clone()))?;
        let path = lib.layout().thumbnail_path(&hash);
        let mime = lib.thumbnail(id)?.map(|(_, m)| m.mime_type().to_string());
        Ok((path, mime))
    })
    .await?;
    if !path.exists() {
        return Err(HyError::not_found("that file has no thumbnail on disk"));
    }
    let mut body = json!({ "path": path.to_string_lossy() });
    if with_type {
        body["filetype"] = json!(mime);
    }
    Ok(ok(body))
}

pub async fn local_file_storage_locations(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::SearchForAndFetchFiles)?;
    caller.require(Permission::SeeLocalFilePaths)?;
    let layout = state.library.layout();
    let mut prefixes: Vec<String> = (0..256).map(|i| format!("f{i:02x}")).collect();
    prefixes.extend((0..256).map(|i| format!("t{i:02x}")));
    let files_root = layout.thumbs_root().to_string_lossy().into_owned();
    Ok(ok(json!({ "locations": [ { "path": files_root, "ideal_weight": 1, "max_num_bytes": Value::Null, "prefixes": prefixes } ] })))
}

pub async fn render(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::SearchForAndFetchFiles)?;
    Err(HyError::unsupported("/get_files/render is not available; fetch /get_files/file instead"))
}
