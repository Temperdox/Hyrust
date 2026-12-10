//! `/add_urls/*`: what the downloader knows about a url, which files carry
//! it, importing one, and attaching urls to files.

use std::sync::Arc;

use axum::extract::{Extension, Request, State};
use axum::Json;
use hyrust_api_types::{ImportJobParams, PageBody, PageQuery};
use hyrust_core::{JobKind, Permission};
use hyrust_downloader::DownloaderSet;
use serde_json::{Value, json};

use super::args::Args;
use super::files::resolve_visible;
use super::reply::{HyError, HyResult, done, ok};
use super::services;
use crate::{Caller, SharedState, blocking};

fn url_type_string(t: u8) -> &'static str {
    match t {
        0 => "post url",
        2 => "file url",
        3 => "gallery url",
        4 => "watchable url",
        _ => "unknown url",
    }
}

/// What `/add_urls/get_url_info` says about one url.
pub fn url_info(set: &DownloaderSet, url: &str) -> Value {
    match set.url_class_for(url) {
        Some(class) => {
            let normalised = class.normalise(url, false).unwrap_or_else(|_| url.to_string());
            let request_url = class.normalise(url, true).unwrap_or_else(|_| normalised.clone());
            json!({
                "request_url": request_url,
                "normalised_url": normalised,
                "url_type": class.url_type,
                "url_type_string": url_type_string(class.url_type),
                "match_name": class.name,
                "can_parse": set.parser_for(class).is_some(),
            })
        }
        None => json!({
            "request_url": url,
            "normalised_url": url,
            "url_type": 5,
            "url_type_string": "unknown url",
            "match_name": "unknown url",
            "can_parse": false,
        }),
    }
}

pub async fn get_url_info(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::ImportAndEditUrls)?;
    let args = Args::from_query(req.uri().query());
    let url = args.required_text("url")?;
    let set = state.jobs.downloaders().read().unwrap_or_else(|p| p.into_inner());
    Ok(ok(url_info(&set, &url)))
}

pub async fn get_url_files(State(state): State<SharedState>, Extension(caller): Extension<Caller>, req: Request) -> HyResult {
    caller.require(Permission::ImportAndEditUrls)?;
    let args = Args::from_query(req.uri().query());
    let url = args.required_text("url")?;
    let normalised = {
        let set = state.jobs.downloaders().read().unwrap_or_else(|p| p.into_inner());
        set.normalise(&url)
    };
    let hidden = crate::visibility::hidden(&state, &caller).await?;
    let lib = Arc::clone(&state.library);
    let n = normalised.clone();
    let statuses = blocking(move || {
        let mut out = Vec::new();
        let mut ids = lib.files_with_url(&n)?;
        if ids.is_empty() && n != url {
            ids = lib.files_with_url(&url)?;
        }
        for id in ids {
            if crate::visibility::is_hidden(&hidden, id.raw()) {
                continue;
            }
            let Some(d) = lib.detail(id)? else { continue };
            let local = !d.domains.is_empty();
            let (status, note) = if local {
                (2, format!("url recognised: imported at {}", d.summary.import_time_ms / 1000))
            } else if !d.deleted_from.is_empty() {
                (3, "url recognised: previously deleted".to_string())
            } else {
                (0, String::new())
            };
            out.push(json!({ "status": status, "hash": d.summary.sha256, "note": note }));
        }
        Ok(out)
    })
    .await?;
    Ok(ok(json!({ "normalised_url": normalised, "url_file_statuses": statuses })))
}

/// A page id from a Hydrus page name: the name, cleaned, plus a short random
/// suffix so two pages with one name do not collide.
fn page_id_for(name: &str) -> String {
    let mut base: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    base.truncate(40);
    let suffix: [u8; 4] = rand::random();
    format!("hy-{}-{}", base.trim_matches('-'), suffix.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

pub async fn add_url(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::ImportAndEditUrls)?;
    let args = Args::from_json(body)?;
    let url = args.required_text("url")?;
    if hyrust_net::host_of(&url).is_none() {
        return Err(HyError::bad_request(format!("not a url: {url}")));
    }
    let services = services::load(&state.library).await?;
    let mut tags: Vec<String> = Vec::new();
    let mut tag_service: Option<String> = None;
    if let Some(map) = args.object("service_keys_to_additional_tags")? {
        caller.require(Permission::EditFileTags)?;
        for (key, list) in map {
            let domain = services::resolve(&services, Some(&key), None)?;
            let services::Domain::Service(s) = domain else {
                return Err(HyError::bad_request("additional tags need a real tag service"));
            };
            if !s.kind.is_tag_domain() {
                return Err(HyError::bad_request(format!("{} is not a tag service", s.name)));
            }
            tag_service.get_or_insert(s.id.raw().to_string());
            let list: Vec<String> = serde_json::from_value(list).map_err(|e| HyError::bad_request(e.to_string()))?;
            tags.extend(list);
        }
    }
    if let Some(filterable) = args.strings("filterable_tags")? {
        if !filterable.is_empty() {
            caller.require(Permission::EditFileTags)?;
        }
        tags.extend(filterable);
    }
    let page_name = args.text("destination_page_name").map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let host = hyrust_net::host_of(&url).unwrap_or_default();
    let job_name = page_name.clone().unwrap_or_else(|| format!("urls from {host}"));
    let normalised = {
        let set = state.jobs.downloaders().read().unwrap_or_else(|p| p.into_inner());
        set.normalise(&url)
    };
    let params = ImportJobParams { tags, tag_service, ..Default::default() };
    let rec = state.jobs.create(JobKind::ImportUrls, &job_name, &params, vec![url.clone()]).await?;
    // A named destination page becomes a page showing the job's files, if
    // no page of that name exists yet.
    let mut note = String::new();
    if let Some(name) = page_name {
        let lib = Arc::clone(&state.library);
        let job_id = rec.id;
        let created = blocking(move || {
            let pages = lib.pages()?;
            if pages.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
                return Ok(false);
            }
            let body = PageBody {
                position: pages.len() as u32,
                kind: "search".into(),
                name: name.clone(),
                query: PageQuery { terms: vec![format!("system:job={job_id}")], sort: "import_time".into(), descending: true, ..Default::default() },
            };
            lib.put_page(&page_id_for(&name), &body, Some("hydrus api"))?;
            Ok(true)
        })
        .await?;
        if !created {
            note = " A page of that name already exists; the job's files are in the inbox.".into();
        }
    }
    Ok(ok(json!({
        "human_result_text": format!("\"{url}\" URL added successfully.{note}"),
        "normalised_url": normalised,
    })))
}

pub async fn associate_url(State(state): State<SharedState>, Extension(caller): Extension<Caller>, Json(body): Json<Value>) -> HyResult {
    caller.require(Permission::ImportAndEditUrls)?;
    let args = Args::from_json(body)?;
    let ids = resolve_visible(&state, &caller, &args).await?;
    let normalise = args.flag("normalise_urls", true)?;
    let mut add: Vec<String> = args.strings("urls_to_add")?.unwrap_or_default();
    if let Some(u) = args.text("url_to_add") {
        add.push(u);
    }
    let mut remove: Vec<String> = args.strings("urls_to_delete")?.unwrap_or_default();
    if let Some(u) = args.text("url_to_delete") {
        remove.push(u);
    }
    if normalise {
        let set = state.jobs.downloaders().read().unwrap_or_else(|p| p.into_inner());
        add = add.iter().map(|u| set.normalise(u)).collect();
        remove = remove.iter().map(|u| set.normalise(u)).collect();
    }
    let lib = Arc::clone(&state.library);
    blocking(move || {
        for id in &ids {
            if !add.is_empty() {
                lib.add_file_urls(*id, &add)?;
            }
            if !remove.is_empty() {
                lib.remove_file_urls(*id, &remove)?;
            }
        }
        Ok(())
    })
    .await?;
    Ok(done())
}
