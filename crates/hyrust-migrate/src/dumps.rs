//! Hydrus's serialised objects: downloader definitions (the network domain
//! manager) and subscriptions with their query logs, from `json_dumps` and
//! `json_dumps_named`. A dump row holds the bare `serialisable_info` of one
//! object; its type and version are columns. Named objects keep several
//! timestamped versions, the newest wins.
//!
//! Nothing here prints a name, a query or a url; the report is counts.

use std::collections::{BTreeMap, HashMap, HashSet};

use hyrust_api_types::{ImportJobParams, SubscriptionInfo, SubscriptionQuery};
use hyrust_core::now_ms;
use hyrust_downloader::gug::NestedGug;
use hyrust_downloader::hydrus::{self as hobj, HObj, T_GUG, T_LIST, T_NESTED_GUG};
use hyrust_downloader::{DownloaderSet, Gug, PageParser, UrlClass};
use hyrust_sqlite::Database;
use hyrust_store::Store;
use serde_json::Value;

use crate::{MappedService, MigrateError, Options, Report, Result, col, scan};

const DUMP_DOMAIN_MANAGER: i64 = 53;
const DUMP_QUERY_LOG_CONTAINER: i64 = 86;
const DUMP_SUBSCRIPTION: i64 = 88;

// Import options container keys (ImportOptionsConstants.py).
const IMPORT_OPTIONS_FILE_FILTERING: i64 = 1;
const IMPORT_OPTIONS_LOCATIONS: i64 = 3;
const IMPORT_OPTIONS_TAGS: i64 = 4;

// File seed statuses (ClientConstants.py) that mean "never handled".
const SEED_STATUS_UNKNOWN: i64 = 0;
const SEED_STATUS_ERROR: i64 = 4;
const FILE_SEED_TYPE_URL: i64 = 1;
const CHECKER_STATUS_DEAD: i64 = 1;

fn invalid(msg: impl Into<String>) -> MigrateError {
    MigrateError::Invalid(msg.into())
}

fn json_dump(bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice(bytes).map_err(|e| invalid(format!("unreadable json dump: {e}")))
}

fn arr<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> {
    v.as_array().ok_or_else(|| invalid(format!("{what} is not a list")))
}

fn int(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).unwrap_or(0)
}

fn flag(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        other => int(other) != 0,
    }
}

/// The entries of a `[26, version, [[metatype, payload], ...]]` list.
fn list_entries<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> {
    let t = arr(v, what)?;
    if t.len() != 3 || int(&t[0]) != T_LIST as i64 {
        return Err(invalid(format!("{what} is not a serialisable list")));
    }
    arr(&t[2], what)
}

/// The object payload of a `[2, object]` list entry, if it is one.
fn entry_object(e: &Value) -> Option<&Value> {
    let pair = e.as_array()?;
    (pair.len() == 2 && int(&pair[0]) == 2).then_some(&pair[1])
}

fn with_entries(list: &Value, entries: Vec<Value>) -> Value {
    let mut t = list.clone();
    if let Some(a) = t.as_array_mut()
        && a.len() >= 3
    {
        a[2] = Value::Array(entries);
    }
    t
}

/// The dumps the migration reads, newest version of each named object.
#[derive(Default)]
struct Dumps {
    domain_manager: Option<Value>,
    subscriptions: BTreeMap<String, Value>,
    query_logs: BTreeMap<String, Value>,
}

fn read_dumps(db: &Database, want_downloaders: bool, want_subscriptions: bool) -> Result<Dumps> {
    let mut dumps = Dumps::default();
    if want_downloaders {
        scan(db, "json_dumps", false, |t, row| {
            if row.i64(col(t, "dump_type")?)?.unwrap_or(-1) == DUMP_DOMAIN_MANAGER
                && let Some(bytes) = row.bytes(col(t, "dump")?)?
            {
                dumps.domain_manager = Some(json_dump(bytes)?);
            }
            Ok(())
        })?;
    }
    if want_subscriptions {
        let mut newest: BTreeMap<(i64, String), i64> = BTreeMap::new();
        scan(db, "json_dumps_named", false, |t, row| {
            let kind = row.i64(col(t, "dump_type")?)?.unwrap_or(-1);
            if kind != DUMP_SUBSCRIPTION && kind != DUMP_QUERY_LOG_CONTAINER {
                return Ok(());
            }
            let name = row.text(col(t, "dump_name")?)?.unwrap_or_default();
            // Older databases call the column `timestamp`.
            let ts_col = t.column("timestamp_ms").or_else(|_| t.column("timestamp"))?;
            let ts = row.i64(ts_col)?.unwrap_or(0);
            let key = (kind, name.clone());
            if newest.get(&key).is_some_and(|&seen| seen >= ts) {
                return Ok(());
            }
            let Some(bytes) = row.bytes(col(t, "dump")?)? else { return Ok(()) };
            let value = json_dump(bytes)?;
            newest.insert(key, ts);
            if kind == DUMP_SUBSCRIPTION {
                dumps.subscriptions.insert(name, value);
            } else {
                dumps.query_logs.insert(name, value);
            }
            Ok(())
        })?;
    }
    Ok(dumps)
}

// ---- Downloader definitions ------------------------------------------------

/// A domain manager cut down to what Hyrust will load: every gallery url
/// generator, and the url classes, parsers and links for sites the built-in
/// definitions do not cover. Objects Hyrust cannot read are left out so the
/// stored import always loads.
pub(crate) struct FilteredDownloaders {
    pub json: String,
    pub gugs: u64,
    pub url_classes: u64,
    pub parsers: u64,
    pub protected_classes: u64,
    /// Hydrus gallery url generators for built-in sites, by key and by
    /// name, each mapped to the built-in generator that replaces it.
    pub gug_map: HashMap<String, String>,
    pub unreadable: u64,
}

fn domain_protected(domain: &str, protected: &[String]) -> bool {
    let d = domain.to_ascii_lowercase();
    protected.iter().any(|p| d == *p || d.ends_with(&format!(".{p}")))
}

fn is_protected(class: &UrlClass, protected: &[String]) -> bool {
    class.domain_mask.raw_domains.iter().any(|d| domain_protected(d, protected))
}

/// The built-in generator for a site, by the domain its url template names.
fn builtin_gug_for(domain: &str, builtin: &DownloaderSet) -> Option<String> {
    let d = domain.to_ascii_lowercase();
    builtin
        .gugs
        .iter()
        .find(|g| {
            hyrust_downloader::urls::domain_of(&g.url_template)
                .map(|bd| {
                    let bd = bd.to_ascii_lowercase();
                    d == bd || d.ends_with(&format!(".{bd}"))
                })
                .unwrap_or(false)
        })
        .map(|g| g.name.clone())
}

pub(crate) fn filter_domain_manager(info: &Value, builtin: &DownloaderSet) -> Result<FilteredDownloaders> {
    let fields = arr(info, "domain manager")?;
    if fields.len() != 9 {
        return Err(invalid("domain manager dump does not have 9 fields"));
    }
    let protected: Vec<String> = builtin
        .url_classes
        .iter()
        .flat_map(|c| c.domain_mask.raw_domains.iter().map(|d| d.to_ascii_lowercase()))
        .collect();
    let mut out = FilteredDownloaders { json: String::new(), gugs: 0, url_classes: 0, parsers: 0, protected_classes: 0, gug_map: HashMap::new(), unreadable: 0 };

    // Generators for sites with built-in definitions are replaced by the
    // built-in generator (the Hydrus ones are stale, and a user's fixed
    // copy would be a duplicate); subscriptions are pointed at it.
    let mut gugs = Vec::new();
    for e in list_entries(&fields[0], "gugs")? {
        let Some(obj) = entry_object(e) else { continue };
        let readable = HObj::from_value(obj).and_then(|o| match o.type_id {
            T_GUG => Gug::from_hydrus(&o).map(Some),
            T_NESTED_GUG => NestedGug::from_hydrus(&o).map(|_| None),
            other => Err(hobj::bad(format!("not a gallery url generator (type {other})"))),
        });
        match readable {
            Ok(Some(g)) => {
                let replacement = hyrust_downloader::urls::domain_of(&g.url_template)
                    .ok()
                    .filter(|d| domain_protected(d, &protected))
                    .and_then(|d| builtin_gug_for(&d, builtin));
                match replacement {
                    Some(name) => {
                        out.gug_map.insert(g.key.clone(), name.clone());
                        out.gug_map.insert(g.name.clone(), name);
                    }
                    None => {
                        out.gugs += 1;
                        gugs.push(e.clone());
                    }
                }
            }
            Ok(None) => {
                out.gugs += 1;
                gugs.push(e.clone());
            }
            Err(_) => out.unreadable += 1,
        }
    }

    let mut classes = Vec::new();
    let mut kept_classes: HashSet<String> = HashSet::new();
    for e in list_entries(&fields[2], "url classes")? {
        let Some(obj) = entry_object(e) else { continue };
        match HObj::from_value(obj).and_then(|o| UrlClass::from_hydrus(&o)) {
            Ok(c) if is_protected(&c, &protected) => out.protected_classes += 1,
            Ok(c) => {
                kept_classes.insert(c.key);
                out.url_classes += 1;
                classes.push(e.clone());
            }
            Err(_) => out.unreadable += 1,
        }
    }

    let links = arr(&fields[4], "links")?;
    let mut kept_links = Vec::new();
    let mut wanted_parsers: HashSet<String> = HashSet::new();
    if links.len() == 3 {
        for pair in arr(&links[2], "link pairs")? {
            if let Some(p) = pair.as_array()
                && p.len() == 2
                && let (Some(class), Some(parser)) = (p[0].as_str(), p[1].as_str())
                && kept_classes.contains(class)
            {
                wanted_parsers.insert(parser.to_string());
                kept_links.push(pair.clone());
            }
        }
    }

    let mut parsers = Vec::new();
    for e in list_entries(&fields[7], "parsers")? {
        let Some(obj) = entry_object(e) else { continue };
        match HObj::from_value(obj).and_then(|o| PageParser::from_hydrus(&o)) {
            Ok(p) if wanted_parsers.contains(&p.key) => {
                out.parsers += 1;
                parsers.push(e.clone());
            }
            Ok(_) => {}
            Err(_) => {
                if let Some(key) = obj.get(3).and_then(|i| i.get(0)).and_then(Value::as_str)
                    && wanted_parsers.contains(key)
                {
                    out.unreadable += 1;
                }
            }
        }
    }

    let mut filtered = fields.clone();
    filtered[0] = with_entries(&fields[0], gugs);
    filtered[2] = with_entries(&fields[2], classes);
    filtered[4] = with_entries(&fields[4], kept_links);
    filtered[7] = with_entries(&fields[7], parsers);
    let filtered = Value::Array(filtered);
    // It has to load on top of the built-ins, or it is useless in the store.
    let mut trial = builtin.clone();
    trial
        .import_hydrus_json(&filtered)
        .map_err(|e| invalid(format!("filtered downloader definitions do not load: {e}")))?;
    out.json = serde_json::to_string(&filtered).map_err(|e| invalid(e.to_string()))?;
    Ok(out)
}

// ---- Subscriptions ---------------------------------------------------------

/// What a Hydrus import options container says that Hyrust can honour.
#[derive(Default)]
struct ImportOptions {
    /// Extra tags per service: (service name, tags).
    additional: Vec<(String, Vec<String>)>,
    /// Services that take parsed tags.
    parsed_to: Vec<String>,
    archived: bool,
    allow_deleted: bool,
}

fn service_name(services: &[MappedService], key_hex: &str) -> Option<String> {
    let key: Vec<u8> = (0..key_hex.len() / 2)
        .filter_map(|i| u8::from_str_radix(key_hex.get(2 * i..2 * i + 2)?, 16).ok())
        .collect();
    services
        .iter()
        .find(|s| s.key[..] == key[..] && s.kind.is_tag_domain())
        .map(|s| s.name.clone())
}

/// `[151, 1, [[service key hex, [65, 4, [get_tags, filter, additional, ...]]], ...]]`
fn tag_import_options(v: &Value, services: &[MappedService], into: &mut ImportOptions) {
    let Some(entries) = v.get(2).and_then(Value::as_array) else { return };
    for e in entries {
        let Some(pair) = e.as_array() else { continue };
        let (Some(key), Some(opts)) = (pair.first().and_then(Value::as_str), pair.get(1).and_then(|o| o.get(2))) else {
            continue;
        };
        let Some(name) = service_name(services, key) else { continue };
        if opts.get(0).is_some_and(flag) && !into.parsed_to.contains(&name) {
            into.parsed_to.push(name.clone());
        }
        let tags: Vec<String> = opts
            .get(2)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        if !tags.is_empty() {
            into.additional.push((name, tags));
        }
    }
}

/// `[143, 1, [21, 2, [[[0, type], [2, options object]], ...]]]`
fn import_options(container: &Value, services: &[MappedService]) -> ImportOptions {
    let mut out = ImportOptions::default();
    let Some(pairs) = container.get(2).and_then(|d| d.get(2)).and_then(Value::as_array) else { return out };
    for pair in pairs {
        let Some(p) = pair.as_array() else { continue };
        let (Some(k), Some(v)) = (p.first().and_then(|k| k.get(1)), p.get(1).and_then(|v| v.get(1))) else {
            continue;
        };
        match int(k) {
            IMPORT_OPTIONS_TAGS => tag_import_options(v, services, &mut out),
            IMPORT_OPTIONS_LOCATIONS => out.archived = v.get(2).and_then(|i| i.get(1)).is_some_and(flag),
            IMPORT_OPTIONS_FILE_FILTERING => out.allow_deleted = !v.get(2).and_then(|i| i.get(0)).is_none_or(flag),
            _ => {}
        }
    }
    out
}

/// Post urls a query has handled, from its log container's file seed cache,
/// plus the earliest time it saw one (seconds).
fn seen_urls(container: &Value) -> (Vec<String>, Option<i64>) {
    let mut urls = Vec::new();
    let mut earliest = None;
    let Some(entries) = container.get(1).and_then(|c| c.get(2)).and_then(|l| l.get(2)).and_then(Value::as_array) else {
        return (urls, earliest);
    };
    for e in entries {
        let Some(seed) = entry_object(e).and_then(|o| o.get(2)) else { continue };
        if seed.get(0).map(int) != Some(FILE_SEED_TYPE_URL) {
            continue;
        }
        let status = seed.get(6).map(int).unwrap_or(SEED_STATUS_UNKNOWN);
        if status == SEED_STATUS_UNKNOWN || status == SEED_STATUS_ERROR {
            continue;
        }
        if let Some(created) = seed.get(3).map(int).filter(|c| *c > 0) {
            earliest = Some(earliest.map_or(created, |e: i64| e.min(created)));
        }
        if let Some(u) = seed.get(1).and_then(Value::as_str) {
            urls.push(u.to_string());
        }
        if let Some(u) = seed.get(2).and_then(Value::as_str)
            && seed.get(1).and_then(Value::as_str) != Some(u)
        {
            urls.push(u.to_string());
        }
        if let Some(primary) = seed.get(12).and_then(Value::as_array) {
            urls.extend(primary.iter().filter_map(Value::as_str).map(str::to_string));
        }
    }
    urls.sort();
    urls.dedup();
    (urls, earliest)
}

struct QueryImport {
    query: SubscriptionQuery,
    urls: Vec<String>,
    earliest: Option<i64>,
    container_missing: bool,
}

/// One query header: `[87, 3, [log container name, text, display name,
/// check now, last check, next check, paused, checker status, log status,
/// cache status, _, _, tag import options, [files, secs], ...]]`.
fn query_import(header: &Value, dumps: &Dumps, services: &[MappedService], now: u64) -> Result<QueryImport> {
    let h = header.get(2).ok_or_else(|| invalid("query header has no info"))?;
    let field = |i: usize| h.get(i).unwrap_or(&Value::Null);
    let text = field(1).as_str().unwrap_or("").trim().to_string();
    if text.is_empty() {
        return Err(invalid("query without text"));
    }
    let container_name = field(0).as_str().unwrap_or("");
    let (urls, earliest, container_missing) = match dumps.query_logs.get(container_name) {
        Some(c) => {
            let (u, e) = seen_urls(c);
            (u, e, false)
        }
        None => (Vec::new(), None, true),
    };
    let mut options = ImportOptions::default();
    tag_import_options(field(12), services, &mut options);
    let last = int(field(4)).max(0) as u64 * 1000;
    let next = int(field(5)).max(0) as u64 * 1000;
    let dead = int(field(7)) == CHECKER_STATUS_DEAD;
    let velocity = field(13);
    let query = SubscriptionQuery {
        text,
        name: field(2).as_str().unwrap_or("").trim().to_string(),
        tags: options.additional.into_iter().flat_map(|(_, t)| t).collect(),
        enabled: true,
        paused: flag(field(6)),
        dead,
        velocity_files: velocity.get(0).map(int).unwrap_or(0).max(0) as u32,
        velocity_window_secs: velocity.get(1).map(int).unwrap_or(0).max(0) as u64,
        last_check_ms: (last > 0).then_some(last),
        next_check_ms: if dead { None } else { Some(next.max(now)) },
        last_job_id: None,
        last_new_files: 0,
        // `[89, 1, [generation time, [[status, count], ...], latest added time]]`
        last_new_file_ms: field(9).get(2).and_then(|c| c.get(2)).map(int).filter(|t| *t > 0).map(|t| t as u64 * 1000),
        last_status: if last > 0 { "migrated".into() } else { String::new() },
        seen: urls.len() as u64,
    };
    Ok(QueryImport { query, urls, earliest, container_missing })
}

/// A subscription dump: `[[gug key, gug name], [query headers], checker
/// options, initial limit, periodic limit, random sample, paused, import
/// options container, ...]`.
fn subscription_import(
    name: &str,
    info: &Value,
    dumps: &Dumps,
    services: &[MappedService],
    gug_map: &HashMap<String, String>,
    opts: &Options,
    now: u64,
) -> Result<(SubscriptionInfo, Vec<Vec<String>>, u64)> {
    let f = arr(info, "subscription")?;
    if f.len() < 8 {
        return Err(invalid("subscription dump is too short"));
    }
    let gug = {
        let pair = arr(&f[0], "gug key and name")?;
        let gug_name = pair.get(1).and_then(Value::as_str).unwrap_or("").trim();
        let gug_key = pair.first().and_then(Value::as_str).unwrap_or("");
        match gug_map.get(gug_key).or_else(|| gug_map.get(gug_name)) {
            Some(builtin) => builtin.clone(),
            None if gug_name.is_empty() => gug_key.to_string(),
            None => gug_name.to_string(),
        }
    };
    // `[52, 1, [intended per check, never faster than, never slower than, [n, secs]]]`
    let check_period_secs = {
        let c = f[2].get(2);
        let faster = c.and_then(|c| c.get(1)).map(int).unwrap_or(0);
        let slower = c.and_then(|c| c.get(2)).map(int).unwrap_or(-1);
        if faster > 0 && faster == slower { faster as u64 } else { 0 }
    };
    let options = import_options(&f[7], services);
    let (tag_service, tags) = match options.additional.into_iter().next() {
        Some((service, tags)) => (Some(service), tags),
        None => (None, Vec::new()),
    };
    let mut queries = Vec::new();
    let mut urls = Vec::new();
    let mut missing = 0u64;
    let mut created: Option<i64> = None;
    for header in arr(&f[1], "query headers")? {
        let q = query_import(header, dumps, services, now)?;
        if q.container_missing {
            missing += 1;
        }
        if let Some(e) = q.earliest {
            created = Some(created.map_or(e, |c| c.min(e)));
        }
        queries.push(q.query);
        urls.push(q.urls);
    }
    let info = SubscriptionInfo {
        id: 0,
        name: name.to_string(),
        gug,
        queries,
        check_period_secs,
        initial_file_limit: int(&f[3]).clamp(0, u32::MAX as i64) as u32,
        periodic_file_limit: int(&f[4]).clamp(0, u32::MAX as i64) as u32,
        paused: if opts.subscriptions_active { flag(&f[6]) } else { true },
        params: ImportJobParams {
            tags,
            tag_service,
            archived: options.archived,
            allow_deleted: options.allow_deleted,
            parsed_tag_service: options.parsed_to.into_iter().next(),
            ..Default::default()
        },
        created_ms: created.map(|c| c as u64 * 1000).unwrap_or(now),
        updated_ms: now,
        history: Vec::new(),
    };
    Ok((info, urls, missing))
}

/// Fill fields a stored subscription lacks (because it was imported before
/// they existed) from a fresh import of the same Hydrus subscription. Only
/// empty fields of queries with the same text are set.
fn refresh_subscription(store: &Store, id: u64, fresh: &SubscriptionInfo, gug_map: &HashMap<String, String>) -> Result<bool> {
    let mut w = store.write()?;
    let Some(json) = w.subscription(id)? else { return Ok(false) };
    let mut stored: SubscriptionInfo = serde_json::from_str(&json).map_err(|e| invalid(e.to_string()))?;
    let mut changed = false;
    // A generator that the built-ins replaced is swapped for the built-in.
    if let Some(builtin) = gug_map.get(&stored.gug)
        && stored.gug != *builtin
    {
        stored.gug = builtin.clone();
        changed = true;
    }
    for q in &mut stored.queries {
        if q.last_new_file_ms.is_none()
            && let Some(f) = fresh.queries.iter().find(|f| f.text == q.text)
            && f.last_new_file_ms.is_some()
        {
            q.last_new_file_ms = f.last_new_file_ms;
            changed = true;
        }
    }
    if changed {
        stored.id = id;
        w.put_subscription(id, &serde_json::to_string(&stored).map_err(|e| invalid(e.to_string()))?)?;
        w.commit()?;
    }
    Ok(changed)
}

/// Import downloader definitions and subscriptions. Already present ones
/// (an identical downloader import, a subscription of the same name) are
/// left alone, so `--update` runs are safe to repeat.
pub(crate) fn import_dumps(
    db: &Database,
    store: &Store,
    services: &[MappedService],
    opts: &Options,
    report: &mut Report,
    log: &mut dyn FnMut(String),
) -> Result<()> {
    let dumps = read_dumps(db, opts.downloaders || opts.subscriptions, opts.subscriptions)?;
    let mut gug_map: HashMap<String, String> = HashMap::new();

    if let Some(info) = &dumps.domain_manager {
        match filter_domain_manager(info, &hyrust_downloader::builtin()) {
            Err(e) => report.note(format!("downloader definitions not imported: {e}")),
            Ok(filtered) => {
                gug_map = filtered.gug_map.clone();
                if opts.downloaders {
                    // An earlier migration's import (a bare domain manager
                    // tuple) is replaced; imports the user made are kept.
                    let existing = store.read()?.downloader_imports()?;
                    let already = existing.iter().any(|(_, json)| *json == filtered.json);
                    let is_manager = |json: &str| {
                        serde_json::from_str::<Value>(json)
                            .ok()
                            .and_then(|v| v.as_array().map(|a| a.len() == 9 && a[0].get(0).and_then(Value::as_u64) == Some(T_LIST)))
                            .unwrap_or(false)
                    };
                    let stale: Vec<u64> = existing
                        .iter()
                        .filter(|(_, json)| *json != filtered.json && is_manager(json))
                        .map(|(id, _)| *id)
                        .collect();
                    if !already || !stale.is_empty() {
                        let mut w = store.write()?;
                        for id in &stale {
                            w.delete_downloader_import(*id)?;
                        }
                        if !already {
                            w.add_downloader_import(&filtered.json)?;
                        }
                        w.commit()?;
                    }
                    log(format!(
                        "downloader definitions: {} gallery url generators, {} url classes, {} parsers{}{}",
                        filtered.gugs,
                        filtered.url_classes,
                        filtered.parsers,
                        if already { " (already imported)" } else { "" },
                        if stale.is_empty() { String::new() } else { format!(" ({} earlier import replaced)", stale.len()) }
                    ));
                    report.line("downloader gallery url generators", filtered.gugs, filtered.gugs);
                    report.line("downloader url classes (sites without built-in definitions)", filtered.url_classes, filtered.url_classes);
                    report.line("downloader parsers (linked from those url classes)", filtered.parsers, filtered.parsers);
                    if filtered.protected_classes > 0 {
                        report.note(format!(
                            "{} url classes for sites with built-in definitions were left out; the built-ins are current",
                            filtered.protected_classes
                        ));
                    }
                    let replaced = filtered.gug_map.len() / 2;
                    if replaced > 0 {
                        report.note(format!("{replaced} gallery url generators for sites with built-in definitions were replaced by the built-in ones"));
                    }
                    if filtered.unreadable > 0 {
                        report.note(format!("{} downloader objects hyrust cannot read were left out", filtered.unreadable));
                    }
                }
            }
        }
    } else if opts.downloaders {
        report.note("no downloader definitions (network domain manager) in the hydrus database".to_string());
    }

    if opts.subscriptions {
        let existing_names: HashMap<String, u64> = store
            .read()?
            .subscriptions()?
            .iter()
            .filter_map(|(id, json)| serde_json::from_str::<Value>(json).ok().map(|v| (*id, v)))
            .filter_map(|(id, v)| v.get("name").and_then(Value::as_str).map(|n| (n.to_string(), id)))
            .collect();
        let now = now_ms();
        let total = dumps.subscriptions.len() as u64;
        let (mut written, mut present, mut unreadable) = (0u64, 0u64, 0u64);
        let (mut queries_total, mut queries_written, mut urls_total, mut urls_written) = (0u64, 0u64, 0u64, 0u64);
        let mut missing_containers = 0u64;
        let mut refreshed = 0u64;
        for (name, info) in &dumps.subscriptions {
            if let Some(id) = existing_names.get(name) {
                present += 1;
                // A subscription imported before a field existed gets that
                // field filled in; nothing the user may have changed is touched.
                if let Ok((fresh, _, _)) = subscription_import(name, info, &dumps, services, &gug_map, opts, now)
                    && refresh_subscription(store, *id, &fresh, &gug_map)?
                {
                    refreshed += 1;
                }
                continue;
            }
            let (sub, urls, missing) = match subscription_import(name, info, &dumps, services, &gug_map, opts, now) {
                Ok(x) => x,
                Err(e) => {
                    unreadable += 1;
                    log(format!("a subscription could not be read: {e}"));
                    continue;
                }
            };
            missing_containers += missing;
            queries_total += sub.queries.len() as u64;
            // The seen set is per subscription: a post two queries both found counts once.
            urls_total += urls.iter().flatten().collect::<HashSet<_>>().len() as u64;
            let mut w = store.write()?;
            let id = w.allocate_subscription_id()?;
            let mut sub = sub;
            sub.id = id;
            for list in &urls {
                urls_written += w.mark_subscription_seen(id, list, now)?;
            }
            queries_written += sub.queries.len() as u64;
            w.put_subscription(id, &serde_json::to_string(&sub).map_err(|e| invalid(e.to_string()))?)?;
            w.commit()?;
            written += 1;
        }
        log(format!(
            "subscriptions: {written} imported, {present} already present, {queries_written} queries, {urls_written} seen urls"
        ));
        report.line("subscriptions", total, written + present);
        if written > 0 {
            report.line("subscription queries", queries_total, queries_written);
            report.line("subscription seen urls", urls_total, urls_written);
            if !opts.subscriptions_active {
                report.note(format!("{written} imported subscriptions are paused; resume them when hydrus stops checking"));
            }
        }
        if present > 0 {
            report.note(format!(
                "{present} subscriptions were already present and were not changed{}",
                if refreshed > 0 { format!(" ({refreshed} had missing fields filled in)") } else { String::new() }
            ));
        }
        if unreadable > 0 {
            report.note(format!("{unreadable} subscriptions could not be read"));
        }
        if missing_containers > 0 {
            report.note(format!("{missing_containers} subscription queries have no log in hydrus; they start fresh"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seen_urls_skip_unhandled_seeds_and_take_primary_urls() {
        let seed = |url: &str, status: i64, primary: Vec<&str>| {
            serde_json::json!([2, [57, 8, [1, url, url, 1_700_000_000, 1_700_000_000, null, status, "", null, {}, [], [77, 1, []], primary, [], [], [], []]]])
        };
        let container = serde_json::json!([
            [67, 1, [26, 3, []]],
            [8, 8, [26, 3, [
                seed("https://a.test/p/1", 1, vec!["https://a.test/f/1.png"]),
                seed("https://a.test/p/2", 0, vec![]),
                seed("https://a.test/p/3", 4, vec![]),
                seed("https://a.test/p/4", 2, vec![]),
                seed("https://a.test/p/1", 3, vec![]),
            ]]]
        ]);
        let (urls, earliest) = seen_urls(&container);
        assert_eq!(urls, vec!["https://a.test/f/1.png", "https://a.test/p/1", "https://a.test/p/4"]);
        assert_eq!(earliest, Some(1_700_000_000));
    }

    #[test]
    fn protected_domains_cover_subdomains() {
        let mut class = hyrust_downloader::builtin().url_classes[0].clone();
        class.domain_mask.raw_domains = vec!["static1.e621.net".into()];
        assert!(is_protected(&class, &["e621.net".to_string()]));
        class.domain_mask.raw_domains = vec!["note621.net".into()];
        assert!(!is_protected(&class, &["e621.net".to_string()]));
    }
}
