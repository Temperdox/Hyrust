//! Changing things: `/add_files/*`, `/add_tags/*`, `/add_notes/*`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Extension, Request, State};
use axum::http::header;
use hyrust_api_types::ImportStatus;
use hyrust_core::{FileId, Permission, ServiceId, Tag};
use hyrust_library::{ImportOptions, TagEdit};
use serde_json::{Map, Value, json};
use sha2::Digest;

use super::args::Args;
use super::files::resolve_visible;
use super::reply::{HyError, HyResult, done, ok};
use super::services::{self, Domain, KEY_ALL_LOCAL_FILES};
use crate::{Caller, SharedState, blocking};

fn import_status(s: &ImportStatus) -> u8 {
    match s {
        ImportStatus::Added | ImportStatus::Restored => 1,
        ImportStatus::AlreadyPresent => 2,
        ImportStatus::SkippedDeleted => 3,
    }
}

fn is_json(req: &Request) -> bool {
    req.headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase().starts_with("application/json"))
        .unwrap_or(false)
}

async fn body_bytes(req: Request) -> Result<Vec<u8>, HyError> {
    axum::body::to_bytes(req.into_body(), usize::MAX)
        .await
        .map(|b| b.to_vec())
        .map_err(|e| HyError::bad_request(format!("could not read the body: {e}")))
}

/// Import a file sent as bytes or named by a path the daemon can read.
pub async fn add_file(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let json = is_json(&req);
    let bytes = body_bytes(req).await?;
    let lib = Arc::clone(&state.library);
    let outcome = if json {
        let args = Args::from_json(serde_json::from_slice(&bytes).map_err(|e| HyError::bad_request(e.to_string()))?)?;
        let path = std::path::PathBuf::from(args.required_text("path")?);
        let delete_after = args.flag("delete_after_successful_import", false)?;
        blocking(move || {
            let r = lib
                .import_path(&path, &ImportOptions::default())
                .map_err(|e| hyrust_library::LibraryError::Invalid(format!("{}: {e}", path.display())));
            if delete_after && r.is_ok() {
                let in_store = std::fs::canonicalize(&path).is_ok_and(|c| {
                    [lib.layout().files_root(), lib.layout().thumbs_root()]
                        .iter()
                        .any(|root| std::fs::canonicalize(root).is_ok_and(|r| c.starts_with(r)))
                });
                if !in_store {
                    let _ = std::fs::remove_file(&path);
                }
            }
            Ok(r)
        })
        .await?
    } else {
        if bytes.is_empty() {
            return Err(HyError::bad_request("empty body: send the file bytes with Content-Type application/octet-stream"));
        }
        blocking(move || Ok(lib.import_bytes(bytes, None, &ImportOptions { allow_deleted: lib.deleted_let_in()?, ..Default::default() }))).await?
    };
    Ok(ok(match outcome {
        Ok(r) => json!({ "status": import_status(&r.status), "hash": r.sha256, "note": "" }),
        Err(e) => json!({ "status": 4, "hash": Value::Null, "note": e.to_string(), "traceback": e.to_string() }),
    }))
}

pub async fn generate_hashes(Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let json = is_json(&req);
    let bytes = body_bytes(req).await?;
    let data = if json {
        let args = Args::from_json(serde_json::from_slice(&bytes).map_err(|e| HyError::bad_request(e.to_string()))?)?;
        let path = args.required_text("path")?;
        std::fs::read(&path).map_err(|e| HyError::bad_request(format!("{path}: {e}")))?
    } else {
        bytes
    };
    let hash = sha2::Sha256::digest(&data);
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    Ok(ok(json!({ "hash": hex, "perceptual_hashes": [], "pixel_hash": Value::Null })))
}

pub async fn delete_files(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let args = Args::from_json(body)?;
    let ids = resolve_visible(&state, &caller, &args).await?;
    let reason = args.text("reason");
    // Deleting from "all local files" is Hydrus's physical delete.
    let physical = args.text("file_service_key").map(|k| k.to_ascii_lowercase() == KEY_ALL_LOCAL_FILES).unwrap_or(false);
    let lib = Arc::clone(&state.library);
    blocking(move || {
        if physical {
            lib.purge(&ids)?;
        } else {
            lib.trash(&ids, reason.as_deref())?;
        }
        Ok(())
    })
    .await?;
    Ok(done())
}

pub async fn undelete_files(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let args = Args::from_json(body)?;
    let ids = resolve_visible(&state, &caller, &args).await?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.restore(&ids).map(|_| ())).await?;
    Ok(done())
}

pub async fn clear_file_deletion_record(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let args = Args::from_json(body)?;
    let ids = resolve_visible(&state, &caller, &args).await?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.clear_deletion_records(&ids)).await?;
    Ok(done())
}

async fn set_inbox(state: &SharedState, caller: &Caller, body: Value, in_inbox: bool) -> HyResult {
    caller.require(Permission::ImportAndDeleteFiles)?;
    let args = Args::from_json(body)?;
    let ids = resolve_visible(state, caller, &args).await?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.set_inbox(&ids, in_inbox)).await?;
    Ok(done())
}

pub async fn archive_files(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    set_inbox(&state, &caller, body, false).await
}

pub async fn unarchive_files(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    set_inbox(&state, &caller, body, true).await
}

pub async fn migrate_files(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::ImportAndDeleteFiles)?;
    Err(HyError::unsupported("Hyrust has one local file domain; there is nothing to migrate between"))
}

// ---- tags ----

fn parse_tag(t: &str) -> Result<Tag, HyError> {
    Tag::parse(t).map_err(|e| HyError::bad_request(format!("{t:?}: {e}")))
}

pub async fn clean_tags(Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::EditFileTags)?;
    let args = Args::from_query(req.uri().query());
    let tags = args.strings("tags")?.unwrap_or_default();
    let mut cleaned: Vec<String> = tags.iter().filter_map(|t| Tag::parse(t).ok()).map(|t| t.to_string()).collect();
    cleaned.sort();
    cleaned.dedup();
    Ok(ok(json!({ "tags": cleaned })))
}

pub async fn search_tags(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let args = Args::from_query(req.uri().query());
    let search = args.required_text("search")?;
    let services = services::load(&state.library).await?;
    let service = services::tag_domain_id(&services, &args)?;
    let prefix = search.trim().trim_end_matches('*').to_string();
    let lib = Arc::clone(&state.library);
    let display = args.text("tag_display_type").map(|t| t == "display").unwrap_or(false);
    let (view, key_prefix) = (caller.view.clone(), caller.key_prefix.clone());
    let hits = blocking(move || {
        let hidden_tags = lib.hidden_tags_seen(&view, key_prefix.as_deref())?;
        let hidden = if hidden_tags.is_empty() { None } else { Some(lib.hidden_files_cached(&hidden_tags)?) };
        lib.autocomplete_visible(service, &prefix, 100, display, &hidden_tags, hidden.as_deref())
    })
    .await?;
    let tags: Vec<Value> = hits.iter().map(|h| json!({ "value": h.tag.to_string(), "count": h.count })).collect();
    Ok(ok(json!({
        "autocomplete_text": { "search_text": search, "inclusive": true },
        "tags": tags,
    })))
}

pub async fn get_siblings_and_parents(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::SearchForAndFetchFiles)?;
    let args = Args::from_query(req.uri().query());
    let tags = args.strings("tags")?.unwrap_or_default();
    let services = services::load(&state.library).await?;
    let lib = Arc::clone(&state.library);
    let tag_services: Vec<hyrust_core::ServiceRecord> = services.iter().filter(|s| s.kind.is_tag_domain()).cloned().collect();
    let resolved = blocking(move || {
        let read_names = |ids: Vec<hyrust_core::TagId>| -> hyrust_library::Result<Vec<String>> {
            let mut out = Vec::new();
            for id in ids {
                if let Some(t) = lib.tag_name(id)? {
                    out.push(t);
                }
            }
            Ok(out)
        };
        let mut out: Vec<(String, Vec<(String, Value)>)> = Vec::new();
        for t in &tags {
            let Ok(tag) = Tag::parse(t) else { continue };
            let mut per_service = Vec::new();
            for s in &tag_services {
                let entry = match lib.tag_id(&tag)? {
                    Some(id) => {
                        let (ideal, siblings, ancestors, descendants) = lib.tag_relations(s.id, id)?;
                        json!({
                            "ideal_tag": lib.tag_name(ideal)?.unwrap_or_else(|| t.clone()),
                            "siblings": read_names(siblings)?,
                            "descendants": read_names(descendants)?,
                            "ancestors": read_names(ancestors)?,
                        })
                    }
                    None => json!({ "ideal_tag": t, "siblings": [t], "descendants": [], "ancestors": [] }),
                };
                per_service.push((services::service_key(s), entry));
            }
            out.push((t.clone(), per_service));
        }
        Ok(out)
    })
    .await?;
    let mut out = Map::new();
    for (t, per_service) in resolved {
        out.insert(t, Value::Object(per_service.into_iter().collect()));
    }
    Ok(ok(json!({ "services": services::services_object(&services), "tags": out })))
}

pub async fn get_favourite_tags(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::EditFileTags)?;
    Ok(ok(json!({ "favourite_tags": [] })))
}

pub async fn set_favourite_tags(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::EditFileTags)?;
    Err(HyError::unsupported("favourite tags are not stored in Hyrust"))
}

fn tag_service_of(services: &[hyrust_core::ServiceRecord], key: &str) -> Result<ServiceId, HyError> {
    match services::resolve(services, Some(key), None)? {
        Domain::Service(s) if s.kind.is_tag_domain() => Ok(s.id),
        Domain::Service(s) => Err(HyError::bad_request(format!("{} is not a tag service", s.name))),
        _ => Err(HyError::bad_request("tags need a real tag service, not a virtual one")),
    }
}

/// Tags in a list, where petitions may be `[tag, reason]` pairs.
fn tag_list(v: &Value) -> Result<Vec<Tag>, HyError> {
    let Value::Array(items) = v else {
        return Err(HyError::bad_request("tags must be a list"));
    };
    items
        .iter()
        .map(|i| match i {
            Value::String(s) => parse_tag(s),
            Value::Array(pair) => match pair.first() {
                Some(Value::String(s)) => parse_tag(s),
                _ => Err(HyError::bad_request("a petition pair needs a tag first")),
            },
            _ => Err(HyError::bad_request("tags must be strings")),
        })
        .collect()
}

pub async fn add_tags(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::EditFileTags)?;
    let args = Args::from_json(body)?;
    let ids = resolve_visible(&state, &caller, &args).await?;
    let services = services::load(&state.library).await?;
    // (service, add, remove)
    let mut edits: Vec<(ServiceId, TagEdit)> = Vec::new();
    if let Some(map) = args.object("service_keys_to_tags")? {
        for (key, list) in &map {
            let service = tag_service_of(&services, key)?;
            edits.push((service, TagEdit { add: tag_list(list)?, remove: Vec::new() }));
        }
    }
    if let Some(map) = args.object("service_keys_to_actions_to_tags")? {
        for (key, actions) in &map {
            let service = tag_service_of(&services, key)?;
            let Value::Object(actions) = actions else {
                return Err(HyError::bad_request("actions must be an object"));
            };
            let mut edit = TagEdit { add: Vec::new(), remove: Vec::new() };
            for (action, list) in actions {
                match action.as_str() {
                    // add, or pend to a repository: both mean "have this tag"
                    "0" | "2" => edit.add.extend(tag_list(list)?),
                    // delete, rescind a pend, petition: all mean "lose it"
                    "1" | "3" | "4" => edit.remove.extend(tag_list(list)?),
                    // rescind a petition: the tag stays
                    "5" => {}
                    other => return Err(HyError::bad_request(format!("unknown tag action {other}"))),
                }
            }
            edits.push((service, edit));
        }
    }
    if edits.is_empty() {
        return Err(HyError::bad_request("no service_keys_to_tags or service_keys_to_actions_to_tags given"));
    }
    let lib = Arc::clone(&state.library);
    let actor = caller.tag_actor(None);
    let (role, prefix) = (caller.view.level, caller.key_prefix.clone());
    blocking(move || {
        // Files a tagging rule keeps from this key are left alone.
        let ids = lib.taggable(&ids, role, prefix.as_deref())?.allowed;
        for (service, edit) in &edits {
            lib.edit_tags_many_as(&ids, *service, edit, actor.as_deref())?;
        }
        Ok(())
    })
    .await?;
    Ok(done())
}

// ---- notes ----

async fn one_file(state: &SharedState, caller: &Caller, args: &Args) -> Result<FileId, HyError> {
    let ids = resolve_visible(state, caller, args).await?;
    ids.into_iter().next().ok_or_else(|| HyError::bad_request("no file given"))
}

pub async fn set_notes(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::EditFileNotes)?;
    let args = Args::from_json(body)?;
    let id = one_file(&state, &caller, &args).await?;
    let incoming = args.object("notes")?.ok_or_else(|| HyError::bad_request("missing parameter: notes"))?;
    let merge = args.flag("merge_cleverly", false)?;
    let extend = args.flag("extend_existing_note_if_possible", true)?;
    let conflict = args.number("conflict_resolution")?.unwrap_or(3);
    let lib = Arc::clone(&state.library);
    let saved = blocking(move || {
        let mut notes = lib.notes(id)?;
        let mut saved: Vec<(String, String)> = Vec::new();
        for (name, text) in &incoming {
            let text = match text {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let existing = notes.iter().position(|(n, _)| n == name);
            let (final_name, final_text) = match existing {
                None => (name.clone(), text),
                Some(i) if !merge => {
                    notes[i].1 = text.clone();
                    (name.clone(), text)
                }
                Some(i) => {
                    let current = notes[i].1.clone();
                    if current == text || (extend && text.starts_with(&current)) {
                        notes[i].1 = text.clone();
                        (name.clone(), text)
                    } else {
                        match conflict {
                            0 => {
                                notes[i].1 = text.clone();
                                (name.clone(), text)
                            }
                            1 => (name.clone(), current),
                            2 => {
                                let joined = format!("{current}\n\n{text}");
                                notes[i].1 = joined.clone();
                                (name.clone(), joined)
                            }
                            _ => {
                                let mut n = 1;
                                let mut candidate = format!("{name} ({n})");
                                while notes.iter().any(|(x, _)| *x == candidate) {
                                    n += 1;
                                    candidate = format!("{name} ({n})");
                                }
                                (candidate, text)
                            }
                        }
                    }
                }
            };
            if !notes.iter().any(|(n, _)| *n == final_name) {
                notes.push((final_name.clone(), final_text.clone()));
            }
            saved.push((final_name, final_text));
        }
        lib.set_notes(id, &notes)?;
        Ok(saved)
    })
    .await?;
    let notes: Map<String, Value> = saved.into_iter().map(|(n, t)| (n, json!(t))).collect();
    Ok(ok(json!({ "notes": notes })))
}

pub async fn delete_notes(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::EditFileNotes)?;
    let args = Args::from_json(body)?;
    let id = one_file(&state, &caller, &args).await?;
    let names = args.strings("note_names")?.unwrap_or_default();
    let lib = Arc::clone(&state.library);
    blocking(move || {
        let notes: Vec<(String, String)> = lib.notes(id)?.into_iter().filter(|(n, _)| !names.contains(n)).collect();
        lib.set_notes(id, &notes)
    })
    .await?;
    Ok(done())
}
