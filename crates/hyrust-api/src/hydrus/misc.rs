//! Cookies and headers, pages, and the small informational calls.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Extension, Request, State};
use axum::response::{Html, IntoResponse, Response};
use hyrust_api_types::{DomainCookie, DomainHeader};
use hyrust_core::{FileId, Permission};
use hyrust_library::network::domain_matches;
use serde_json::{Map, Value, json};

use super::args::Args;
use super::files::resolve_visible;
use super::reply::{HyError, HyResult, done, ok};
use super::services;
use crate::{Caller, SharedState, blocking};

pub async fn welcome() -> Response {
    Html(
        "<!doctype html><title>Hyrust client API</title><p>This is Hyrust's Hydrus-compatible client API. \
         Point Hydrus Companion, Hydrus Web or any Client API tool here with an access key from the agents &amp; keys page.</p>",
    )
    .into_response()
}

// ---- cookies ----

fn cookie_row(c: &DomainCookie) -> Value {
    json!([c.name, c.value, c.domain, c.path, c.expires_ms.map(|ms| ms / 1000)])
}

pub async fn get_cookies(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::ManageCookiesAndHeaders)?;
    let args = Args::from_query(req.uri().query());
    let domain = args.required_text("domain")?;
    let lib = Arc::clone(&state.library);
    let cookies = blocking(move || lib.cookies()).await?;
    let host = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    let rows: Vec<Value> = cookies
        .iter()
        .filter(|c| domain_matches(&c.domain, &host) || domain_matches(&host, c.domain.trim_start_matches('.')))
        .map(cookie_row)
        .collect();
    Ok(ok(json!({ "cookies": rows })))
}

pub async fn set_cookies(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::ManageCookiesAndHeaders)?;
    let args = Args::from_json(body)?;
    let rows: Vec<Vec<Value>> = args.typed("cookies")?.ok_or_else(|| HyError::bad_request("missing parameter: cookies"))?;
    let mut put: Vec<DomainCookie> = Vec::new();
    let mut drop: Vec<(String, String)> = Vec::new();
    for row in rows {
        if row.len() < 5 {
            return Err(HyError::bad_request("each cookie is [name, value, domain, path, expires]"));
        }
        let text = |v: &Value| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let name = text(&row[0]);
        let domain = text(&row[2]);
        if row[1].is_null() {
            drop.push((domain, name));
            continue;
        }
        put.push(DomainCookie {
            domain,
            name,
            value: text(&row[1]),
            path: if row[3].is_null() { "/".into() } else { text(&row[3]) },
            expires_ms: row[4].as_f64().map(|s| (s * 1000.0) as u64),
            secure: false,
            http_only: false,
            updated_ms: 0,
        });
    }
    let lib = Arc::clone(&state.library);
    blocking(move || {
        for (domain, name) in &drop {
            lib.delete_cookies(domain, Some(name))?;
        }
        if !put.is_empty() {
            lib.put_cookies(&put, false)?;
        }
        Ok(())
    })
    .await?;
    crate::handlers::reapply_network(&state).await?;
    Ok(done())
}

// ---- headers ----

fn header_object(h: &DomainHeader) -> Value {
    json!({ "value": h.value, "approved": "approved", "reason": "Set by Client API" })
}

pub async fn get_headers(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::ManageCookiesAndHeaders)?;
    let args = Args::from_query(req.uri().query());
    let domain = args.text("domain").map(|d| d.trim().to_ascii_lowercase()).filter(|d| !d.is_empty());
    let lib = Arc::clone(&state.library);
    let settings = blocking(move || lib.network_settings()).await?;
    let mut headers = Map::new();
    match &domain {
        Some(d) => {
            for h in settings.headers.iter().filter(|h| h.domain.eq_ignore_ascii_case(d)) {
                headers.insert(h.name.clone(), header_object(h));
            }
        }
        None => {
            headers.insert("User-Agent".into(), json!({ "value": state.jobs.fetcher().user_agent(), "approved": "approved", "reason": "Hyrust default" }));
        }
    }
    let context = match domain {
        Some(d) => json!({ "type": 2, "data": d }),
        None => json!({ "type": 0, "data": Value::Null }),
    };
    Ok(ok(json!({ "network_context": context, "headers": headers })))
}

pub async fn set_headers(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::ManageCookiesAndHeaders)?;
    let args = Args::from_json(body)?;
    let Some(domain) = args.text("domain").map(|d| d.trim().to_ascii_lowercase()).filter(|d| !d.is_empty()) else {
        return Err(HyError::unsupported("Hyrust keeps headers per domain; give a domain"));
    };
    let headers = args.object("headers")?.ok_or_else(|| HyError::bad_request("missing parameter: headers"))?;
    let lib = Arc::clone(&state.library);
    blocking(move || {
        let mut settings = lib.network_settings()?;
        for (name, spec) in &headers {
            let value = spec.get("value").cloned().unwrap_or(Value::Null);
            settings.headers.retain(|h| !(h.domain.eq_ignore_ascii_case(&domain) && h.name.eq_ignore_ascii_case(name)));
            if let Value::String(v) = value {
                settings.headers.push(DomainHeader { domain: domain.clone(), name: name.clone(), value: v });
            }
        }
        lib.set_network_settings(settings).map(|_| ())
    })
    .await?;
    crate::handlers::reapply_network(&state).await?;
    Ok(done())
}

pub async fn set_user_agent(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::ManageCookiesAndHeaders)?;
    Err(HyError::unsupported("the global User-Agent is set in hyrust.toml; per-domain headers go through /manage_headers/set_headers"))
}

// ---- pages ----

fn page_key(id: &str) -> String {
    id.bytes().map(|b| format!("{b:02x}")).collect()
}

fn page_id(key: &str) -> Result<String, HyError> {
    let bytes: Result<Vec<u8>, _> = (0..key.len()).step_by(2).map(|i| u8::from_str_radix(key.get(i..i + 2).unwrap_or("zz"), 16)).collect();
    bytes
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or_else(|| HyError::not_found("no page with that key"))
}

fn page_type(kind: &str) -> (u32, bool) {
    match kind {
        "search" => (6, true),
        "downloader" => (7, false),
        _ => (10, false),
    }
}

fn page_object(p: &hyrust_api_types::PageInfo, selected: bool) -> Value {
    let (t, media) = page_type(&p.kind);
    let mut v = json!({
        "name": p.name,
        "page_key": page_key(&p.id),
        "page_state": 0,
        "page_type": t,
        "is_media_page": media,
        "selected": selected,
    });
    if t == 10 {
        v["pages"] = json!([]);
    }
    v
}

pub async fn get_pages(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::ManagePages)?;
    let lib = Arc::clone(&state.library);
    let pages = blocking(move || lib.pages()).await?;
    let children: Vec<Value> = pages.iter().enumerate().map(|(i, p)| page_object(p, i == 0)).collect();
    Ok(ok(json!({
        "pages": {
            "name": "top pages notebook",
            "page_key": page_key("top"),
            "page_state": 0,
            "page_type": 10,
            "is_media_page": false,
            "selected": true,
            "pages": children,
        }
    })))
}

pub async fn get_page_info(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::ManagePages)?;
    let args = Args::from_query(req.uri().query());
    let id = page_id(&args.required_text("page_key")?)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let (page, ids) = blocking(move || {
        let page = lib.page(&id)?;
        let ids = if page.kind == "search" { lib.page_files(&id, 0, 10_000, hidden.as_deref())?.ids } else { Vec::new() };
        Ok((page, ids))
    })
    .await?;
    let mut info = page_object(&page, false);
    info.as_object_mut().expect("object").remove("selected");
    info["management"] = json!({});
    Ok(ok(json!({ "page_info": info, "media": { "num_files": ids.len(), "hash_ids": ids } })))
}

pub async fn add_files(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::ManagePages)?;
    let args = Args::from_json(body)?;
    let id = page_id(&args.required_text("page_key")?)?;
    let _ids = resolve_visible(&state, &caller, &args).await?;
    let lib = Arc::clone(&state.library);
    let page = blocking(move || lib.page(&id)).await?;
    Err(HyError::bad_request(format!(
        "page {:?} is a search; Hyrust pages show a query rather than a dropped list of files",
        page.name
    )))
}

pub async fn focus_page(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::ManagePages)?;
    let args = Args::from_json(body)?;
    let id = page_id(&args.required_text("page_key")?)?;
    let lib = Arc::clone(&state.library);
    blocking(move || lib.page(&id).map(|_| ())).await?;
    Ok(done())
}

pub async fn refresh_page(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    focus_page(State(state), Extension(caller), Json(body)).await
}

pub async fn close_page(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::ManagePages)?;
    let args = Args::from_json(body)?;
    let key = args.required_text("page_key")?;
    if key == page_key("top") {
        return Err(HyError::bad_request("the top notebook cannot be closed"));
    }
    let id = page_id(&key)?;
    let lib = Arc::clone(&state.library);
    let existed = blocking(move || lib.delete_page(&id, Some("hydrus api"))).await?;
    if !existed {
        return Err(HyError::not_found("no page with that key"));
    }
    Ok(done())
}

pub async fn get_media_viewers(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::ManagePages)?;
    Ok(ok(json!({ "media_viewers": [] })))
}

pub async fn new_page(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::ManagePages)?;
    Err(HyError::unsupported("make pages in the Hyrust app or with /add_urls/add_url and a destination_page_name"))
}

// ---- popups, pending, relationships, database ----

pub async fn get_popups(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::ManagePopups)?;
    Ok(ok(json!({ "job_statuses": [] })))
}

pub async fn popup_action(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::ManagePopups)?;
    Err(HyError::unsupported("Hyrust shows job toasts in its own app; there are no Hydrus popups to drive"))
}

pub async fn get_pending_counts(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::CommitPending)?;
    let services = services::load(&state.library).await?;
    Ok(ok(json!({ "pending_counts": {}, "services": services::services_object(&services) })))
}

pub async fn pending_action(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::CommitPending)?;
    Ok(done())
}

pub async fn get_file_relationships(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::EditFileRelationships)?;
    let args = Args::from_query(req.uri().query());
    let ids = resolve_visible(&state, &caller, &args).await?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let entries = blocking(move || {
        let mut out = Vec::new();
        for id in ids {
            let r = lib.relationships(id)?;
            let hex = |ids: &[u32]| -> hyrust_library::Result<Vec<String>> {
                let fids: Vec<FileId> = ids
                    .iter()
                    .copied()
                    .filter(|i| !crate::visibility::is_hidden(&hidden, *i))
                    .map(FileId::new)
                    .collect();
                Ok(lib.sha256s(&fids)?.into_iter().flatten().collect())
            };
            let Some(me) = lib.sha256s(&[id])?.into_iter().next().flatten() else { continue };
            // a king this caller may not see is not named (nor is this file
            // passed off as the king): null, and not here
            let king = if crate::visibility::is_hidden(&hidden, r.king) {
                None
            } else {
                Some(lib.sha256s(&[FileId::new(r.king)])?.into_iter().next().flatten().unwrap_or_else(|| me.clone()))
            };
            let seen = king.is_some();
            out.push((
                me,
                json!({
                    "is_king": r.king == id.raw(),
                    "king": king,
                    "king_is_on_file_domain": seen,
                    "king_is_local": seen,
                    "0": hex(&r.potentials)?,
                    "1": hex(&r.false_positives)?,
                    "3": hex(&r.alternates)?,
                    "8": hex(&r.duplicates)?,
                }),
            ));
        }
        Ok(out)
    })
    .await?;
    let mut out = Map::new();
    for (h, v) in entries {
        out.insert(h, v);
    }
    Ok(ok(json!({ "file_relationships": out })))
}

/// Hydrus's relationship codes: 0 potential, 1 false positive, 2 same
/// quality, 3 alternates, 4 a is better, 7 b is better.
pub async fn set_file_relationships(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::EditFileRelationships)?;
    let list = body.get("relationships").and_then(Value::as_array).cloned().ok_or_else(|| HyError::bad_request("missing parameter: relationships"))?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    blocking(move || {
        for r in &list {
            let a = r.get("hash_a").and_then(Value::as_str).ok_or_else(|| hyrust_library::LibraryError::Invalid("hash_a missing".into()))?;
            let b = r.get("hash_b").and_then(Value::as_str).ok_or_else(|| hyrust_library::LibraryError::Invalid("hash_b missing".into()))?;
            let (fa, fb) = (lib.resolve_file(a)?, lib.resolve_file(b)?);
            if hyrust_library::visibility::is_hidden(fa, hidden.as_deref()) || hyrust_library::visibility::is_hidden(fb, hidden.as_deref()) {
                return Err(hyrust_library::LibraryError::Invalid("no such file".into()));
            }
            let code = r.get("relationship").and_then(Value::as_i64).unwrap_or(0);
            let merge = r.get("do_default_content_merge").and_then(Value::as_bool).unwrap_or(false);
            let (del_a, del_b) = (r.get("delete_a").and_then(Value::as_bool).unwrap_or(false), r.get("delete_b").and_then(Value::as_bool).unwrap_or(false));
            let decide = |decision: hyrust_api_types::DuplicateDecision, king: FileId| {
                lib.decide_pair(&hyrust_api_types::DuplicateDecisionBody {
                    a: fa.raw(),
                    b: fb.raw(),
                    decision,
                    king: Some(king.raw()),
                    merge_content: merge,
                    merge_tags: None,
                    merge_urls: None,
                    delete_other: false,
                })
            };
            match code {
                0 => {
                    lib.add_potential_pair(fa.raw(), fb.raw())?;
                }
                1 => decide(hyrust_api_types::DuplicateDecision::FalsePositive, fa)?,
                2 | 4 => decide(hyrust_api_types::DuplicateDecision::Same, fa)?,
                7 => decide(hyrust_api_types::DuplicateDecision::Same, fb)?,
                3 => decide(hyrust_api_types::DuplicateDecision::Alternates, fa)?,
                other => return Err(hyrust_library::LibraryError::Invalid(format!("unknown relationship {other}"))),
            }
            let mut doomed = Vec::new();
            if del_a {
                doomed.push(fa);
            }
            if del_b {
                doomed.push(fb);
            }
            if !doomed.is_empty() {
                lib.trash(&doomed, Some("duplicate filter"))?;
            }
        }
        Ok(())
    })
    .await?;
    Ok(done())
}

pub async fn set_kings(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::EditFileRelationships)?;
    let args = Args::from_json(body)?;
    let ids = resolve_visible(&state, &caller, &args).await?;
    let lib = Arc::clone(&state.library);
    blocking(move || {
        for id in ids {
            lib.set_king(id)?;
        }
        Ok(())
    })
    .await?;
    Ok(done())
}

pub async fn get_potentials_count(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::EditFileRelationships)?;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let n = blocking(move || lib.potential_pairs(0, 1, hidden.as_deref()).map(|p| p.total)).await?;
    Ok(ok(json!({ "potential_duplicates_count": n })))
}

pub async fn get_potential_pairs(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::EditFileRelationships)?;
    let args = Args::from_query(req.uri().query());
    let want = args.number("max_num_pairs")?.unwrap_or(100).clamp(1, 200) as usize;
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let pairs = blocking(move || {
        let listing = lib.potential_pairs(0, want, hidden.as_deref())?;
        let mut out = Vec::new();
        for p in listing.pairs {
            out.push(json!([p.a.sha256, p.b.sha256]));
        }
        Ok(out)
    })
    .await?;
    Ok(ok(json!({ "pairs_of_hashes": pairs })))
}

pub async fn relationships_unsupported(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::EditFileRelationships)?;
    Err(HyError::unsupported("that duplicate action is not available through the compatible API yet"))
}

pub async fn mr_bones(State(state): State<SharedState>, Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::ManageDatabase)?;
    let lib = Arc::clone(&state.library);
    let stats = blocking(move || lib.stats()).await?;
    Ok(ok(json!({ "boned_stats": {
        "num_inbox": stats.inbox,
        "num_archive": stats.archive,
        "num_deleted": stats.known_files.saturating_sub(stats.files),
        "size_inbox": 0,
        "size_archive": 0,
        "size_deleted": 0,
        "earliest_import_time": 0,
        "total_viewtime": [0, 0, 0, 0],
        "total_alternate_files": 0,
        "total_alternate_groups": 0,
        "total_duplicate_files": 0,
        "total_potential_pairs": 0,
    } })))
}

pub async fn get_client_options(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::ManageDatabase)?;
    Ok(ok(json!({
        "old_options": {},
        "options": { "booleans": {}, "strings": {}, "noneable_strings": {}, "integers": {}, "noneable_integers": {}, "keys": {}, "colors": {}, "default_tag_sort": {} },
        "services": [],
    })))
}

pub async fn database_action(Extension(caller): Extension<Caller>) -> HyResult {
    caller.require(Permission::ManageDatabase)?;
    Ok(done())
}
