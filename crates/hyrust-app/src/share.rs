//! A collection as it travels between people (`CollectionShare.tsx`): the
//! site it is for and what it follows there, with the limits and tags
//! that go with it. Nothing of the sender's library goes along: no
//! history, no record of what was seen, no network route. The file is the
//! web app's, so one made by either is read by both.

use std::collections::HashSet;

use hyrust_api_types::{ImportJobParams, QueryBody, SubscriptionBody, SubscriptionInfo};
use serde::Serialize;
use serde_json::Value;

const MAX_QUERIES: usize = 5000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SharedQuery {
    pub text: String,
    pub name: String,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Shared {
    hyrust: &'static str,
    version: u32,
    pub name: String,
    /// The site, by the name of its downloader.
    pub site: String,
    pub queries: Vec<SharedQuery>,
    pub check_period_secs: u64,
    pub initial_file_limit: u32,
    pub periodic_file_limit: u32,
    /// Tags given to every file of the collection.
    pub tags: Vec<String>,
}

pub fn share_of(s: &SubscriptionInfo) -> Shared {
    Shared {
        hyrust: "collection",
        version: 1,
        name: s.name.clone(),
        site: s.gug.clone(),
        queries: s.queries.iter().map(|q| SharedQuery { text: q.text.clone(), name: q.name.clone(), tags: q.tags.clone() }).collect(),
        check_period_secs: s.check_period_secs,
        initial_file_limit: s.initial_file_limit,
        periodic_file_limit: s.periodic_file_limit,
        tags: s.params.tags.clone(),
    }
}

/// The file's text: the web app's, two spaces deep and ended by a line end.
pub fn to_text(shared: &Shared) -> String {
    let mut text = serde_json::to_string_pretty(shared).unwrap_or_default();
    text.push('\n');
    text
}

/// The name the file is offered under.
pub fn file_name(name: &str) -> String {
    let mut clean = String::new();
    let mut gap = false;
    for c in name.chars() {
        if c.is_alphanumeric() || matches!(c, ' ' | '_' | '.' | '-') {
            clean.push(c);
            gap = false;
        } else if !gap {
            clean.push('_');
            gap = true;
        }
    }
    let clean = clean.trim();
    format!("{}.hyrust-collection.json", if clean.is_empty() { "collection" } else { clean })
}

fn text(v: Option<&Value>, most: usize) -> String {
    v.and_then(Value::as_str).map(|s| s.trim().chars().take(most).collect()).unwrap_or_default()
}

fn count(v: Option<&Value>, fallback: u64) -> u64 {
    v.and_then(Value::as_f64).filter(|n| n.is_finite() && *n >= 0.0).map_or(fallback, |n| n.floor() as u64)
}

fn tags_of(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().map(|t| text(Some(t), 200)).filter(|t| !t.is_empty()).take(200).collect()).unwrap_or_default()
}

/// Read a collection file. `Err` says, in words for the person, why it is
/// not one.
pub fn parse(raw: &str) -> Result<Shared, String> {
    let j: Value = serde_json::from_str(raw).map_err(|_| "that file is not a Hyrust collection (it is not JSON)".to_string())?;
    let queries = j.get("queries").and_then(Value::as_array).filter(|_| j.get("hyrust").and_then(Value::as_str) == Some("collection")).ok_or("that file is not a Hyrust collection")?;
    if j.get("version").and_then(Value::as_f64).is_some_and(|v| v > 1.0) {
        return Err("that collection was made by a newer Hyrust; update this one to import it".to_string());
    }
    let site = text(j.get("site"), 200);
    if site.is_empty() {
        return Err("that collection does not say which site it is for".to_string());
    }
    let mut seen = HashSet::new();
    let mut list = Vec::new();
    for q in queries {
        let t = text(q.get("text"), 1000);
        if t.is_empty() || !seen.insert(t.to_lowercase()) {
            continue;
        }
        list.push(SharedQuery { text: t, name: text(q.get("name"), 200), tags: tags_of(q.get("tags")) });
        if list.len() >= MAX_QUERIES {
            break;
        }
    }
    let name = text(j.get("name"), 100);
    Ok(Shared {
        hyrust: "collection",
        version: 1,
        name: if name.is_empty() { "imported collection".to_string() } else { name },
        site,
        queries: list,
        check_period_secs: count(j.get("check_period_secs"), 0),
        initial_file_limit: count(j.get("initial_file_limit"), 100).min(u64::from(u32::MAX)) as u32,
        periodic_file_limit: count(j.get("periodic_file_limit"), 100).min(u64::from(u32::MAX)) as u32,
        tags: tags_of(j.get("tags")),
    })
}

fn body_of(q: &SharedQuery) -> QueryBody {
    QueryBody { text: q.text.clone(), name: q.name.clone(), tags: q.tags.clone(), paused: false }
}

/// The queries of `shared` that `into` does not follow yet.
pub fn new_queries(shared: &Shared, into: &SubscriptionInfo) -> Vec<QueryBody> {
    let have: HashSet<String> = into.queries.iter().map(|q| q.text.trim().to_lowercase()).collect();
    shared.queries.iter().filter(|q| !have.contains(&q.text.to_lowercase())).map(body_of).collect()
}

/// `shared` as a collection of its own, for the downloader `site`.
pub fn as_new(shared: &Shared, site: &str, name: &str, paused: bool) -> SubscriptionBody {
    SubscriptionBody {
        name: if name.trim().is_empty() { shared.name.clone() } else { name.trim().to_string() },
        gug: site.to_string(),
        queries: shared.queries.iter().map(body_of).collect(),
        check_period_secs: shared.check_period_secs,
        initial_file_limit: shared.initial_file_limit,
        periodic_file_limit: shared.periodic_file_limit,
        paused,
        params: ImportJobParams { tags: shared.tags.clone(), ..ImportJobParams::default() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"{ "hyrust": "collection", "version": 1, "name": " artists ", "site": "e621 tag search",
        "queries": [ { "text": "fox", "name": "", "tags": ["a", 3, ""] }, { "text": "FOX" }, { "text": "  " }, { "text": "wolf", "name": "w" } ],
        "check_period_secs": 3600.9, "initial_file_limit": -4, "tags": ["subscription:x"] }"#;

    #[test]
    fn a_file_is_read_as_the_web_app_reads_it() {
        let s = parse(FILE).unwrap();
        assert_eq!((s.name.as_str(), s.site.as_str()), ("artists", "e621 tag search"));
        // the same text twice (whatever its case) is one query; an empty one is none
        assert_eq!(s.queries.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(), vec!["fox", "wolf"]);
        assert_eq!(s.queries[0].tags, vec!["a"]);
        assert_eq!((s.check_period_secs, s.initial_file_limit, s.periodic_file_limit), (3600, 100, 100));
        assert_eq!(s.tags, vec!["subscription:x"]);
    }

    #[test]
    fn what_is_written_is_read_back_the_same() {
        let s = parse(FILE).unwrap();
        assert_eq!(parse(&to_text(&s)).unwrap(), s);
    }

    #[test]
    fn what_is_not_a_collection_says_so() {
        assert!(parse("not json").unwrap_err().contains("not JSON"));
        assert!(parse(r#"{"queries": []}"#).unwrap_err().contains("not a Hyrust collection"));
        assert!(parse(r#"{"hyrust":"collection","version":2,"site":"x","queries":[]}"#).unwrap_err().contains("newer"));
        assert!(parse(r#"{"hyrust":"collection","queries":[]}"#).unwrap_err().contains("which site"));
    }

    #[test]
    fn the_file_is_named_for_the_collection() {
        assert_eq!(file_name("my: artists / two"), "my_ artists _ two.hyrust-collection.json");
        assert_eq!(file_name("  "), "collection.hyrust-collection.json");
    }
}
