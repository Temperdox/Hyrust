//! A Model Context Protocol server for Hyrust.
//!
//! Speaks JSON-RPC 2.0 over stdio (one message per line, the MCP stdio
//! transport) and forwards every tool call to a running daemon through the
//! blocking client. The access key decides what the agent may do: the tool
//! list is filtered by the key's permissions, and the daemon enforces them
//! again on every request, so a tags-only key cannot delete even if a client
//! guesses a tool name.

use std::io::{BufRead, Write};

use base64::Engine;
use hyrust_api_types::{
    CreateJobBody, ImportJobParams, Place, SearchRequest, SortField, TagsBatchBody, TagsSummaryBody,
};
use hyrust_client::Client;
use hyrust_core::{JobKind, Permission};
use serde_json::{Value, json};

pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// Largest file the image tool will return inline (base64 grows it by a third).
const MAX_INLINE_IMAGE: u64 = 6 * 1024 * 1024;

pub struct Server {
    client: Client,
    permissions: Vec<Permission>,
    name: String,
}

#[derive(Clone)]
struct Tool {
    name: &'static str,
    description: &'static str,
    needs: Permission,
    schema: Value,
}

fn ids_schema(extra: Value) -> Value {
    let mut props = json!({ "ids": { "type": "array", "items": { "type": "integer" }, "description": "File ids" } });
    if let (Some(p), Some(e)) = (props.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            p.insert(k.clone(), v.clone());
        }
    }
    json!({ "type": "object", "properties": props, "required": ["ids"] })
}

fn tools() -> Vec<Tool> {
    use Permission as P;
    vec![
        Tool {
            name: "search_files",
            description: "Search the library. Terms use Hyrust syntax: plain tags, -tag to exclude, namespace:*, and system predicates such as system:inbox, system:archive, system:filetype=image, system:imported<7d, system:job=<id>. Returns file summaries (id, hashes, mime, size, dimensions, inbox flag, creator tags), newest first unless sorted otherwise.",
            needs: P::SearchForAndFetchFiles,
            schema: json!({
                "type": "object",
                "properties": {
                    "terms": { "type": "array", "items": { "type": "string" }, "description": "Search predicates, ANDed" },
                    "file_domain": { "type": "string", "description": "File service, e.g. \"my files\" (default) or \"trash\"; \"deleted\" finds the records of files deleted for good" },
                    "tag_domain": { "type": "string", "description": "Tag service, default all known tags" },
                    "sort": { "type": "string", "enum": ["import_time", "size", "width", "height", "duration", "num_frames", "id", "random"] },
                    "descending": { "type": "boolean" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 1000, "default": 50 },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 }
                },
                "required": ["terms"]
            }),
        },
        Tool {
            name: "get_file",
            description: "Everything known about one file: tags per service, urls, notes, hashes, dimensions, inbox and domain membership.",
            needs: P::SearchForAndFetchFiles,
            schema: json!({ "type": "object", "properties": { "id": { "type": "integer" } }, "required": ["id"] }),
        },
        Tool {
            name: "get_thumbnail",
            description: "The thumbnail of a file as an image, for looking at it. Small and fast; use get_file_image for full detail.",
            needs: P::SearchForAndFetchFiles,
            schema: json!({ "type": "object", "properties": { "id": { "type": "integer" } }, "required": ["id"] }),
        },
        Tool {
            name: "get_file_image",
            description: "The file itself as an image, when it is an image under 6 MB. Videos and larger files return the thumbnail with a note.",
            needs: P::SearchForAndFetchFiles,
            schema: json!({ "type": "object", "properties": { "id": { "type": "integer" } }, "required": ["id"] }),
        },
        Tool {
            name: "tag_summary",
            description: "Tags across a set of files with how many of them carry each tag, most common first.",
            needs: P::SearchForAndFetchFiles,
            schema: ids_schema(
                json!({ "service": { "type": "string" }, "limit": { "type": "integer", "default": 200 } }),
            ),
        },
        Tool {
            name: "autocomplete_tags",
            description: "Tags starting with a prefix, with file counts.",
            needs: P::SearchForAndFetchFiles,
            schema: json!({ "type": "object", "properties": { "prefix": { "type": "string" }, "service": { "type": "string" }, "limit": { "type": "integer", "default": 20 } }, "required": ["prefix"] }),
        },
        Tool {
            name: "library_stats",
            description: "File, inbox, tag and url counts, file domains and mime breakdown.",
            needs: P::SearchForAndFetchFiles,
            schema: json!({ "type": "object", "properties": {} }),
        },
        Tool {
            name: "list_services",
            description: "File and tag services with their ids and kinds.",
            needs: P::SearchForAndFetchFiles,
            schema: json!({ "type": "object", "properties": {} }),
        },
        Tool {
            name: "add_tags",
            description: "Add tags to files. Tags are \"namespace:subtag\" or plain. Defaults to the \"my tags\" service. Files a tagging rule keeps from this key are skipped and counted in the answer; see tagging_rules.",
            needs: P::EditFileTags,
            schema: ids_schema(
                json!({ "tags": { "type": "array", "items": { "type": "string" } }, "service": { "type": "string" } }),
            ),
        },
        Tool {
            name: "tagging_rules",
            description: "The owner's rules about what this key must not tag: files from certain sites, or carrying certain tags. Read these before tagging; edits to such files are refused.",
            needs: P::EditFileTags,
            schema: json!({ "type": "object", "properties": {} }),
        },
        Tool {
            name: "remove_tags",
            description: "Remove tags from files on a tag service (default \"my tags\").",
            needs: P::EditFileTags,
            schema: ids_schema(
                json!({ "tags": { "type": "array", "items": { "type": "string" } }, "service": { "type": "string" } }),
            ),
        },
        Tool {
            name: "archive_files",
            description: "Mark files as reviewed: remove them from the inbox.",
            needs: P::ImportAndDeleteFiles,
            schema: ids_schema(json!({})),
        },
        Tool {
            name: "inbox_files",
            description: "Send files back to the inbox.",
            needs: P::ImportAndDeleteFiles,
            schema: ids_schema(json!({})),
        },
        Tool {
            name: "trash_files",
            description: "Move files to the trash (reversible with restore_files until purged).",
            needs: P::ImportAndDeleteFiles,
            schema: ids_schema(json!({ "reason": { "type": "string" } })),
        },
        Tool {
            name: "restore_files",
            description: "Move files out of the trash back into my files.",
            needs: P::ImportAndDeleteFiles,
            schema: ids_schema(json!({})),
        },
        Tool {
            name: "purge_files",
            description: "Permanently delete trashed files from disk. Irreversible; only works on files already in the trash.",
            needs: P::ImportAndDeleteFiles,
            schema: ids_schema(json!({})),
        },
        Tool {
            name: "discard_files",
            description: "Remove files as if they were never imported: from any domain, deleting the bytes and leaving no deletion record, so the same files can be imported again later. Irreversible. For cleaning up after a test run; use trash_files then purge_files for normal deletion.",
            needs: P::ImportAndDeleteFiles,
            schema: ids_schema(json!({})),
        },
        Tool {
            name: "download_urls",
            description: "Queue a background job that downloads urls (direct files, post pages or gallery pages of known sites) with optional tags. Returns the job id.",
            needs: P::ImportAndDeleteFiles,
            schema: json!({ "type": "object", "properties": { "urls": { "type": "array", "items": { "type": "string" } }, "tags": { "type": "array", "items": { "type": "string" } }, "archived": { "type": "boolean" } }, "required": ["urls"] }),
        },
        Tool {
            name: "gallery_search",
            description: "Queue a gallery search on a downloader (see list_downloaders) with a query and an optional file limit. Returns the job id.",
            needs: P::ImportAndDeleteFiles,
            schema: json!({ "type": "object", "properties": { "gug": { "type": "string" }, "query": { "type": "string" }, "file_limit": { "type": "integer", "default": 0 }, "tags": { "type": "array", "items": { "type": "string" } } }, "required": ["gug", "query"] }),
        },
        Tool {
            name: "list_downloaders",
            description: "Gallery url generators available for gallery_search.",
            needs: P::ImportAndDeleteFiles,
            schema: json!({ "type": "object", "properties": {} }),
        },
        Tool {
            name: "list_jobs",
            description: "Background jobs with state and counts.",
            needs: P::ImportAndDeleteFiles,
            schema: json!({ "type": "object", "properties": {} }),
        },
        Tool {
            name: "job_items",
            description: "The items of a job with their status, note and file id.",
            needs: P::ImportAndDeleteFiles,
            schema: json!({ "type": "object", "properties": { "id": { "type": "integer" }, "status": { "type": "string", "enum": ["pending", "working", "done", "skipped", "failed"] }, "limit": { "type": "integer", "default": 200 } }, "required": ["id"] }),
        },
        Tool {
            name: "list_subscriptions",
            description: "Subscriptions with their queries, next checks and last results.",
            needs: P::ImportAndDeleteFiles,
            schema: json!({ "type": "object", "properties": {} }),
        },
        Tool {
            name: "list_pages",
            description: "The user's pages (tabs) in order: id, name, query and sort.",
            needs: P::SearchForAndFetchFiles,
            schema: json!({ "type": "object", "properties": {} }),
        },
        Tool {
            name: "page_files",
            description: "Files of a page in the page's sort, with summaries. Page ids come from list_pages.",
            needs: P::SearchForAndFetchFiles,
            schema: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Page id" },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 1000, "default": 100 }
                },
                "required": ["id"]
            }),
        },
        Tool {
            name: "notify",
            description: "Show the person a notice: a toast in every open Hyrust app, kept in its notification panel. title and body take a little markup for emphasis and colour: <b>bold</b>, <i>, <code>, <small>, <muted>, the state colours <good>, <warn>, <bad>, <info>, <accent>, a <tag>name</tag> pill, <c=#2fa36b>any colour</c>, <br> or a newline for a line break; write a literal < as &lt;. Say what happened in the title (short) and the details in the body, colouring counts by meaning: <good>41 new</good>, <warn>63 skipped</warn>, <bad>2 failed</bad>.",
            needs: P::ManagePopups,
            schema: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "One line, with markup allowed" },
                    "body": { "type": "string", "description": "Details, with markup allowed" },
                    "kind": { "type": "string", "enum": ["info", "success", "warn", "danger"], "description": "The card's colour and the panel's dot" },
                    "ttl_ms": { "type": "integer", "description": "How long the toast stays; 0 keeps it until dismissed; absent means a short while" },
                    "id": { "type": "string", "description": "A stable id so a later notice replaces this one (progress reports)" }
                },
                "required": ["title"]
            }),
        },
        Tool {
            name: "arrange_files",
            description: "Move files next to an anchor file in the newest-first order (for example to put a comic's pages in reading order). This edits the moved files' import times so the order holds in every view and viewer. ids are given newest first and keep their relative order.",
            needs: P::EditFileTimes,
            schema: json!({
                "type": "object",
                "properties": {
                    "ids": { "type": "array", "items": { "type": "integer" }, "description": "Files to move, newest first" },
                    "anchor": { "type": "integer", "description": "File to place them next to" },
                    "place": { "type": "string", "enum": ["newer", "older"], "description": "Which side of the anchor" }
                },
                "required": ["ids", "anchor", "place"]
            }),
        },
    ]
}

impl Server {
    /// Connect and learn the key's permissions.
    pub fn connect(server: &str, key: Option<&str>) -> anyhow::Result<Self> {
        let client = Client::new(server, key)?.with_agent(&format!("hyrust-mcp/{}", hyrust_core::VERSION));
        let v = client.verify()?;
        Ok(Self {
            client,
            permissions: v.permissions,
            name: v.name,
        })
    }

    pub fn permissions(&self) -> &[Permission] {
        &self.permissions
    }

    fn allowed(&self) -> Vec<Tool> {
        tools()
            .into_iter()
            .filter(|t| self.permissions.contains(&t.needs))
            .collect()
    }

    /// Handle one JSON-RPC message. Notifications return `None`.
    pub fn handle(&self, msg: &Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let result: Result<Value, (i64, String)> = match method {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "hyrust", "version": hyrust_core::VERSION },
                "instructions": format!(
                    "Hyrust media library. This connection uses access key {:?} with permissions: {}. Files are referred to by integer id. Tags look like \"creator:name\" or \"blue sky\". Deleting is two steps: trash_files, then purge_files.",
                    self.name,
                    self.permissions.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ")
                ),
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({
                "tools": self.allowed().iter().map(|t| json!({ "name": t.name, "description": t.description, "inputSchema": t.schema })).collect::<Vec<_>>()
            })),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                match self.allowed().iter().find(|t| t.name == name) {
                    None => Ok(
                        json!({ "content": [{ "type": "text", "text": format!("unknown tool or not permitted for this key: {name}") }], "isError": true }),
                    ),
                    Some(_) => match self.call(name, &args) {
                        Ok(content) => Ok(json!({ "content": content })),
                        Err(e) => Ok(
                            json!({ "content": [{ "type": "text", "text": e.to_string() }], "isError": true }),
                        ),
                    },
                }
            }
            _ if method.starts_with("notifications/") => return None,
            _ => Err((-32601, format!("method not found: {method}"))),
        };
        id.as_ref()?;
        Some(match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err((code, message)) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
            }
        })
    }

    fn call(&self, name: &str, a: &Value) -> anyhow::Result<Vec<Value>> {
        let ids = || -> anyhow::Result<Vec<u32>> {
            let v = a
                .get("ids")
                .and_then(Value::as_array)
                .ok_or_else(|| anyhow::anyhow!("ids required"))?;
            Ok(v.iter()
                .filter_map(Value::as_u64)
                .map(|n| n as u32)
                .collect())
        };
        let strings = |k: &str| -> Vec<String> {
            a.get(k)
                .and_then(Value::as_array)
                .map(|v| {
                    v.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        let text = |v: Value| -> Vec<Value> {
            vec![
                json!({ "type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default() }),
            ]
        };
        let one = |n: u64| -> Vec<Value> {
            vec![json!({ "type": "text", "text": format!("{n} file(s) affected") })]
        };
        Ok(match name {
            "search_files" => {
                let sort = a.get("sort").and_then(Value::as_str).map(|s| match s {
                    "size" => SortField::Size,
                    "width" => SortField::Width,
                    "height" => SortField::Height,
                    "duration" => SortField::Duration,
                    "num_frames" => SortField::NumFrames,
                    "id" => SortField::Id,
                    "random" => SortField::Random,
                    _ => SortField::ImportTime,
                });
                let req = SearchRequest {
                    scope: Default::default(),
                    terms: strings("terms"),
                    file_domain: a
                        .get("file_domain")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    tag_domain: a
                        .get("tag_domain")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    sort: sort.unwrap_or(SortField::ImportTime),
                    descending: a.get("descending").and_then(Value::as_bool).unwrap_or(true),
                    seed: None,
                    ids_only: false,
                    offset: a.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize,
                    limit: a
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(50)
                        .clamp(1, 1000) as usize,
                };
                let r = self.client.search(&req)?;
                text(serde_json::to_value(r)?)
            }
            "get_file" => {
                let id = a
                    .get("id")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| anyhow::anyhow!("id required"))? as u32;
                text(serde_json::to_value(self.client.detail(id)?)?)
            }
            "get_thumbnail" => {
                let id = a
                    .get("id")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| anyhow::anyhow!("id required"))? as u32;
                let bytes = self.client.thumbnail(id)?;
                vec![image_content(&bytes)]
            }
            "get_file_image" => {
                let id = a
                    .get("id")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| anyhow::anyhow!("id required"))? as u32;
                let d = self.client.detail(id)?;
                if d.summary.mime.starts_with("image/") && d.summary.size <= MAX_INLINE_IMAGE {
                    let mut buf = Vec::new();
                    self.client.content(id, &mut buf)?;
                    vec![
                        json!({ "type": "image", "data": base64::engine::general_purpose::STANDARD.encode(&buf), "mimeType": d.summary.mime }),
                    ]
                } else {
                    let bytes = self.client.thumbnail(id)?;
                    vec![
                        json!({ "type": "text", "text": format!("file {id} is {} of {} bytes; showing its thumbnail instead", d.summary.mime_name, d.summary.size) }),
                        image_content(&bytes),
                    ]
                }
            }
            "tag_summary" => text(serde_json::to_value(self.client.tags_summary(
                &TagsSummaryBody {
                    ids: ids()?,
                    service: a.get("service").and_then(Value::as_str).map(str::to_string),
                    limit: a.get("limit").and_then(Value::as_u64).map(|n| n as usize),
                    display: false,
                },
            )?)?),
            "autocomplete_tags" => {
                let prefix = a.get("prefix").and_then(Value::as_str).unwrap_or("");
                text(serde_json::to_value(self.client.autocomplete(
                    prefix,
                    a.get("service").and_then(Value::as_str),
                    a.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize,
                )?)?)
            }
            "library_stats" => text(serde_json::to_value(self.client.stats()?)?),
            "list_services" => text(serde_json::to_value(self.client.services()?)?),
            "add_tags" | "remove_tags" => {
                let tags = strings("tags");
                let body = TagsBatchBody {
                    ids: ids()?,
                    service: a.get("service").and_then(Value::as_str).map(str::to_string),
                    add: if name == "add_tags" {
                        tags.clone()
                    } else {
                        Vec::new()
                    },
                    source: Some("ai".into()),
                    remove: if name == "remove_tags" {
                        tags
                    } else {
                        Vec::new()
                    },
                };
                let r = self.client.edit_tags_many(&body)?;
                let mut said = format!("{} mapping change(s)", r.changes);
                if r.skipped > 0 {
                    said.push_str(&format!(
                        "; {} file(s) skipped: the tagging rule(s) \"{}\" keep this key from tagging them. Do not retry them.",
                        r.skipped,
                        r.skipped_by.join("\", \"")
                    ));
                }
                vec![json!({ "type": "text", "text": said })]
            }
            "tagging_rules" => {
                let rules = self.client.my_tagging_rules()?.rules;
                if rules.is_empty() {
                    vec![json!({ "type": "text", "text": "no tagging rule applies to this key: it may tag any file it can see" })]
                } else {
                    text(json!(rules.iter().map(|r| json!({ "name": r.name, "do_not_tag_files_from_sites": r.sites, "do_not_tag_files_from_subscription_ids": r.subscriptions, "do_not_tag_files_tagged": r.tags })).collect::<Vec<_>>()))
                }
            }
            "notify" => {
                let kind = match a.get("kind").and_then(Value::as_str).unwrap_or("info") {
                    "success" => hyrust_api_types::NoticeKind::Success,
                    "warn" => hyrust_api_types::NoticeKind::Warn,
                    "danger" => hyrust_api_types::NoticeKind::Danger,
                    _ => hyrust_api_types::NoticeKind::Info,
                };
                let n = self.client.notify(&hyrust_api_types::NoticeBody {
                    kind,
                    title: a.get("title").and_then(Value::as_str).unwrap_or_default().to_string(),
                    body: a.get("body").and_then(Value::as_str).map(str::to_string),
                    ttl_ms: a.get("ttl_ms").and_then(Value::as_u64),
                    id: a.get("id").and_then(Value::as_str).map(str::to_string),
                })?;
                vec![json!({ "type": "text", "text": format!("notice {} shown", n.id) })]
            }
            "archive_files" => one(self.client.archive(&ids()?)?.affected),
            "inbox_files" => one(self.client.inbox(&ids()?)?.affected),
            "trash_files" => one(self
                .client
                .trash(&ids()?, a.get("reason").and_then(Value::as_str))?
                .affected),
            "restore_files" => one(self.client.restore(&ids()?)?.affected),
            "purge_files" => text(serde_json::to_value(self.client.purge(&ids()?)?)?),
            "discard_files" => text(serde_json::to_value(self.client.discard(&ids()?)?)?),
            "download_urls" | "gallery_search" => {
                let params = ImportJobParams {
                    tags: strings("tags"),
                    archived: a.get("archived").and_then(Value::as_bool).unwrap_or(false),
                    gug: a.get("gug").and_then(Value::as_str).map(str::to_string),
                    query: a.get("query").and_then(Value::as_str).map(str::to_string),
                    file_limit: a.get("file_limit").and_then(Value::as_u64).unwrap_or(0) as u32,
                    ..Default::default()
                };
                let body = CreateJobBody {
                    kind: if name == "gallery_search" {
                        JobKind::Gallery
                    } else {
                        JobKind::ImportUrls
                    },
                    name: None,
                    urls: strings("urls"),
                    paths: Vec::new(),
                    params,
                };
                let job = self.client.create_job(&body)?;
                text(
                    json!({ "job_id": job.id, "name": job.name, "state": job.state, "total": job.total }),
                )
            }
            "list_downloaders" => text(serde_json::to_value(self.client.downloaders()?)?),
            "list_jobs" => text(serde_json::to_value(self.client.jobs()?)?),
            "job_items" => {
                let id = a
                    .get("id")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| anyhow::anyhow!("id required"))?;
                text(serde_json::to_value(self.client.job_items(
                    id,
                    0,
                    a.get("limit").and_then(Value::as_u64).unwrap_or(200) as usize,
                    a.get("status").and_then(Value::as_str),
                )?)?)
            }
            "list_subscriptions" => text(serde_json::to_value(self.client.subscriptions()?)?),
            "list_pages" => text(serde_json::to_value(self.client.pages()?)?),
            "page_files" => {
                let id = a
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow::anyhow!("id required"))?;
                text(serde_json::to_value(self.client.page_files(
                    id,
                    a.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize,
                    a.get("limit").and_then(Value::as_u64).unwrap_or(100) as usize,
                )?)?)
            }
            "arrange_files" => {
                let anchor = a
                    .get("anchor")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| anyhow::anyhow!("anchor required"))? as u32;
                let place = match a.get("place").and_then(Value::as_str) {
                    Some("older") => Place::Older,
                    _ => Place::Newer,
                };
                text(serde_json::to_value(self.client.arrange(&ids()?, anchor, place)?)?)
            }
            other => anyhow::bail!("unknown tool {other}"),
        })
    }

    /// Serve stdio until EOF.
    pub fn run_stdio(&self) -> anyhow::Result<()> {
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        for line in stdin.lock().lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let msg: Value = match serde_json::from_str(&line) {
                Ok(v) => v,
                Err(e) => {
                    let err = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": format!("parse error: {e}") } });
                    let mut out = stdout.lock();
                    writeln!(out, "{err}")?;
                    out.flush()?;
                    continue;
                }
            };
            if let Some(reply) = self.handle(&msg) {
                let mut out = stdout.lock();
                writeln!(out, "{reply}")?;
                out.flush()?;
            }
        }
        Ok(())
    }
}

fn image_content(bytes: &[u8]) -> Value {
    let mime = if bytes.starts_with(b"RIFF") {
        "image/webp"
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg"
    } else if bytes.starts_with(b"\x89PNG") {
        "image/png"
    } else {
        "application/octet-stream"
    };
    json!({ "type": "image", "data": base64::engine::general_purpose::STANDARD.encode(bytes), "mimeType": mime })
}
