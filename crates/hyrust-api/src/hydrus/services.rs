//! Hydrus's view of the services: the library's real services with their
//! Hydrus service keys and type numbers, plus the virtual domains every
//! Hydrus client expects (all known tags, all known files, all local files,
//! all my files).

use std::sync::Arc;

use axum::extract::{Extension, State};
use hyrust_core::{Permission, ServiceId, ServiceKind, ServiceRecord};
use hyrust_library::Library;
use serde_json::{Value, json};

use super::args::Args;
use super::reply::{HyError, HyResult, ok};
use crate::{Caller, SharedState, blocking};

/// Hydrus's fixed keys are the ASCII names of its built-in services.
pub const KEY_ALL_KNOWN_TAGS: &str = "616c6c206b6e6f776e2074616773";
pub const KEY_ALL_KNOWN_FILES: &str = "616c6c206b6e6f776e2066696c6573";
pub const KEY_ALL_LOCAL_FILES: &str = "616c6c206c6f63616c2066696c6573";
pub const KEY_ALL_MY_FILES: &str = "616c6c206c6f63616c206d65646961";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A migrated Hydrus library keeps Hydrus's own service keys, except that
/// Hydrus's built-in services have short keys (the ASCII name) which the
/// migration stores as all zeros; those are reconstructed from the name.
pub fn service_key(s: &ServiceRecord) -> String {
    if s.key.iter().any(|b| *b != 0) {
        return hex(&s.key);
    }
    let fixed: &[u8] = match (s.kind, s.name.to_ascii_lowercase().as_str()) {
        (ServiceKind::LocalTags, "my tags" | "local tags") => b"local tags",
        (ServiceKind::LocalTags, "downloader tags") => b"downloader tags",
        (ServiceKind::LocalFiles, "my files" | "local files") => b"local files",
        (ServiceKind::LocalFiles, "repository updates") => b"repository updates",
        (ServiceKind::Trash, _) => b"trash",
        _ => return hex(&s.key),
    };
    hex(fixed)
}

pub fn type_number(kind: ServiceKind) -> u32 {
    match kind {
        ServiceKind::TagRepository => 0,
        ServiceKind::FileRepository => 1,
        ServiceKind::LocalFiles => 2,
        ServiceKind::LocalTags => 5,
        ServiceKind::LocalRatingNumerical => 6,
        ServiceKind::LocalRatingLike => 7,
        ServiceKind::Trash => 14,
        ServiceKind::LocalRatingIncDec => 22,
    }
}

pub fn type_pretty(n: u32) -> &'static str {
    match n {
        0 => "hydrus tag repository",
        1 => "hydrus file repository",
        2 => "local file domain",
        5 => "local tag domain",
        6 => "local numerical rating service",
        7 => "local like/dislike rating service",
        10 => "virtual combined tag domain",
        11 => "virtual combined file domain",
        14 => "local trash file domain",
        15 => "virtual combined local file domain",
        20 => "local update file domain",
        21 => "virtual combined local media domain",
        22 => "local inc/dec rating service",
        _ => "unknown service",
    }
}

pub fn service_object(s: &ServiceRecord) -> Value {
    let t = type_number(s.kind);
    let mut v = json!({
        "name": s.name,
        "service_key": service_key(s),
        "type": t,
        "type_pretty": type_pretty(t),
    });
    let o = v.as_object_mut().expect("object");
    let colours = json!({
        "like": { "brush": "#80ff80", "pen": "#000000" },
        "dislike": { "brush": "#ff8080", "pen": "#000000" },
        "mixed": { "brush": "#ffff80", "pen": "#000000" },
        "null": { "brush": "#c0c0c0", "pen": "#000000" },
    });
    match s.kind {
        ServiceKind::LocalRatingLike => {
            o.insert("star_shape".into(), json!("fat star"));
            o.insert("colours".into(), colours);
            o.insert("show_in_thumbnail".into(), json!(true));
            o.insert("show_in_thumbnail_even_when_null".into(), json!(false));
        }
        ServiceKind::LocalRatingNumerical => {
            o.insert("star_shape".into(), json!("fat star"));
            o.insert("min_stars".into(), json!(0));
            o.insert("max_stars".into(), json!(5));
            o.insert("allows_zero".into(), json!(true));
            o.insert("colours".into(), colours);
            o.insert("show_in_thumbnail".into(), json!(true));
            o.insert("show_in_thumbnail_even_when_null".into(), json!(false));
        }
        ServiceKind::LocalRatingIncDec => {
            o.insert(
                "colours".into(),
                json!({ "like": { "brush": "#80ff80", "pen": "#000000" }, "mixed": { "brush": "#ffff80", "pen": "#000000" } }),
            );
            o.insert("show_in_thumbnail".into(), json!(true));
            o.insert("show_in_thumbnail_even_when_null".into(), json!(false));
        }
        _ => {}
    }
    v
}

fn virtual_object(name: &str, key: &str, t: u32) -> Value {
    json!({ "name": name, "service_key": key, "type": t, "type_pretty": type_pretty(t) })
}

/// The Services Object: every real service and the four virtual ones.
pub fn services_list(services: &[ServiceRecord]) -> Vec<Value> {
    let mut out: Vec<Value> = services.iter().map(service_object).collect();
    out.push(virtual_object("all known tags", KEY_ALL_KNOWN_TAGS, 10));
    out.push(virtual_object("all known files", KEY_ALL_KNOWN_FILES, 11));
    out.push(virtual_object("all local files", KEY_ALL_LOCAL_FILES, 15));
    out.push(virtual_object("all my files", KEY_ALL_MY_FILES, 21));
    out
}

/// Hydrus's "services object": every service keyed by its service key, as
/// `/get_services`, `/get_files/file_metadata` and others return it.
/// Clients look services up with `services[key]` or `services.items()`.
pub fn services_object(services: &[ServiceRecord]) -> Value {
    Value::Object(
        services_list(services)
            .into_iter()
            .map(|s| (s["service_key"].as_str().unwrap_or_default().to_string(), s))
            .collect(),
    )
}

/// What a service key or name refers to.
#[derive(Clone, Debug)]
pub enum Domain {
    Service(ServiceRecord),
    AllKnownTags,
    AllKnownFiles,
    AllLocalFiles,
    AllMyFiles,
}

pub fn resolve(services: &[ServiceRecord], key: Option<&str>, name: Option<&str>) -> Result<Domain, HyError> {
    if let Some(k) = key {
        let k = k.trim().to_ascii_lowercase();
        return match k.as_str() {
            KEY_ALL_KNOWN_TAGS => Ok(Domain::AllKnownTags),
            KEY_ALL_KNOWN_FILES => Ok(Domain::AllKnownFiles),
            KEY_ALL_LOCAL_FILES => Ok(Domain::AllLocalFiles),
            KEY_ALL_MY_FILES => Ok(Domain::AllMyFiles),
            _ => services
                .iter()
                .find(|s| service_key(s) == k)
                .cloned()
                .map(Domain::Service)
                .ok_or_else(|| HyError::not_found(format!("no service with key {k}"))),
        };
    }
    if let Some(n) = name {
        return match n.trim().to_ascii_lowercase().as_str() {
            "all known tags" => Ok(Domain::AllKnownTags),
            "all known files" => Ok(Domain::AllKnownFiles),
            "all local files" => Ok(Domain::AllLocalFiles),
            "all my files" | "all local media" => Ok(Domain::AllMyFiles),
            other => services
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(other))
                .cloned()
                .map(Domain::Service)
                .ok_or_else(|| HyError::not_found(format!("no service named {other:?}"))),
        };
    }
    Err(HyError::bad_request("a service_key or service_name is needed"))
}

/// The file services a "file domain" argument covers, as a union.
pub fn file_domain_ids(services: &[ServiceRecord], args: &Args) -> Result<Vec<ServiceId>, HyError> {
    if args.has("deleted_file_service_key") || args.has("deleted_file_service_keys") {
        return Err(HyError::unsupported("deleted file domains are not searchable in Hyrust"));
    }
    let mut keys: Vec<String> = Vec::new();
    if let Some(k) = args.text("file_service_key") {
        keys.push(k);
    }
    if let Some(ks) = args.strings("file_service_keys")? {
        keys.extend(ks);
    }
    if let Some(n) = args.text("file_service_name") {
        keys.push(format!("name:{n}"));
    }
    let local: Vec<ServiceId> = services.iter().filter(|s| s.kind == ServiceKind::LocalFiles).map(|s| s.id).collect();
    if keys.is_empty() {
        return Ok(local);
    }
    let mut out: Vec<ServiceId> = Vec::new();
    for k in keys {
        let domain = match k.strip_prefix("name:") {
            Some(n) => resolve(services, None, Some(n))?,
            None => resolve(services, Some(&k), None)?,
        };
        match domain {
            Domain::Service(s) if s.kind.is_file_domain() => out.push(s.id),
            Domain::Service(s) => {
                return Err(HyError::bad_request(format!("{} is not a file service", s.name)));
            }
            Domain::AllMyFiles => out.extend(local.iter().copied()),
            Domain::AllLocalFiles | Domain::AllKnownFiles => {
                out.extend(services.iter().filter(|s| s.kind.is_file_domain()).map(|s| s.id));
            }
            Domain::AllKnownTags => return Err(HyError::bad_request("all known tags is not a file domain")),
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// The tag service a `tag_service_key` names; None is all known tags.
pub fn tag_domain_id(services: &[ServiceRecord], args: &Args) -> Result<Option<ServiceId>, HyError> {
    let key = args.text("tag_service_key");
    let name = args.text("tag_service_name");
    if key.is_none() && name.is_none() {
        return Ok(None);
    }
    match resolve(services, key.as_deref(), name.as_deref())? {
        Domain::AllKnownTags => Ok(None),
        Domain::Service(s) if s.kind.is_tag_domain() => Ok(Some(s.id)),
        Domain::Service(s) => Err(HyError::bad_request(format!("{} is not a tag service", s.name))),
        _ => Err(HyError::bad_request("that is a file domain, not a tag domain")),
    }
}

pub async fn load(lib: &Arc<Library>) -> Result<Vec<ServiceRecord>, HyError> {
    let lib = Arc::clone(lib);
    Ok(blocking(move || lib.services()).await?)
}

fn may_see_services(caller: &Caller) -> Result<(), HyError> {
    let ok = [
        Permission::ImportAndDeleteFiles,
        Permission::EditFileTags,
        Permission::ManagePages,
        Permission::SearchForAndFetchFiles,
    ]
    .iter()
    .any(|p| caller.permissions.contains(p));
    if ok {
        Ok(())
    } else {
        Err(HyError::forbidden("this key cannot see services"))
    }
}

pub async fn get_services(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> HyResult {
    may_see_services(&caller)?;
    let services = load(&state.library).await?;
    let list = services_list(&services);
    // Older clients read per-type lists; give the common ones too.
    let by_type = |t: u32| -> Vec<Value> { list.iter().filter(|s| s["type"] == json!(t)).cloned().collect() };
    Ok(ok(json!({
        "services": services_object(&services),
        "local_tags": by_type(5),
        "tag_repositories": by_type(0),
        "file_repositories": by_type(1),
        "local_files": by_type(2),
        "local_updates": by_type(20),
        "all_local_files": by_type(15),
        "all_local_media": by_type(21),
        "all_known_files": by_type(11),
        "all_known_tags": by_type(10),
        "trash": by_type(14),
    })))
}

pub async fn get_service(
    State(state): State<SharedState>,
    Extension(caller): Extension<Caller>,
    req: axum::extract::Request,
) -> HyResult {
    may_see_services(&caller)?;
    let args = Args::from_query(req.uri().query());
    let services = load(&state.library).await?;
    let domain = resolve(&services, args.text("service_key").as_deref(), args.text("service_name").as_deref())?;
    let v = match domain {
        Domain::Service(s) => service_object(&s),
        Domain::AllKnownTags => virtual_object("all known tags", KEY_ALL_KNOWN_TAGS, 10),
        Domain::AllKnownFiles => virtual_object("all known files", KEY_ALL_KNOWN_FILES, 11),
        Domain::AllLocalFiles => virtual_object("all local files", KEY_ALL_LOCAL_FILES, 15),
        Domain::AllMyFiles => virtual_object("all my files", KEY_ALL_MY_FILES, 21),
    };
    Ok(ok(json!({ "service": v })))
}
