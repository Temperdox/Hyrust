//! The downloader set: every URL class, parser and gallery URL generator the
//! daemon knows, with Hydrus's lookup rules for which class a URL belongs
//! to and which parser handles it.

use std::collections::HashMap;

use serde_json::Value;

use crate::gug::{Gug, NestedGug};
use crate::hydrus::{self, HObj, ListEntry};
use crate::parser::{Context, PageParser, ParsedPost};
use crate::url_class::{self, UrlClass};
use crate::urls;
use crate::{DownloaderError, Result};

#[derive(Clone, Debug, Default)]
pub struct DownloaderSet {
    pub url_classes: Vec<UrlClass>,
    pub parsers: Vec<PageParser>,
    pub gugs: Vec<Gug>,
    pub nested_gugs: Vec<NestedGug>,
    /// URL class key -> parser key.
    pub links: HashMap<String, String>,
}

/// What to do with a URL.
#[derive(Clone, Debug)]
pub enum Plan<'a> {
    /// No URL class: download the bytes as they are.
    Unknown,
    /// A direct file URL.
    File { class: &'a UrlClass },
    /// A page to fetch and parse (post, gallery or watchable).
    Parse {
        class: &'a UrlClass,
        fetch_url: String,
        parser: &'a PageParser,
    },
}

/// Names Hydrus downloaders go by for sites Hyrust has its own downloader
/// for: (the Hydrus name, the built-in one).
const HYDRUS_GUG_NAMES: &[(&str, &str)] = &[
    ("fanbox.cc artist lookup", "fanbox creator lookup"),
    ("fanbox artist lookup", "fanbox creator lookup"),
    ("pixiv fanbox artist lookup", "fanbox creator lookup"),
];

impl DownloaderSet {
    /// Add objects from any Hydrus JSON: a single object, a serialisable
    /// list of objects, or a domain manager's info tuple. Returns how many
    /// objects were taken.
    pub fn import_hydrus_json(&mut self, v: &Value) -> Result<usize> {
        if let Some(arr) = v.as_array()
            && arr.len() == 9
            && arr
                .first()
                .and_then(Value::as_array)
                .is_some_and(|l| l.first().and_then(Value::as_u64) == Some(hydrus::T_LIST))
        {
            return self.import_domain_manager_info(v);
        }
        let obj = HObj::from_value(v)?;
        self.import_object(&obj)
    }

    fn import_object(&mut self, o: &HObj) -> Result<usize> {
        match o.type_id {
            hydrus::T_LIST => {
                let mut n = 0;
                for e in o.list_entries()? {
                    if let ListEntry::Object(inner) = e {
                        n += self.import_object(&inner)?;
                    }
                }
                Ok(n)
            }
            hydrus::T_URL_CLASS => {
                self.add_url_class(UrlClass::from_hydrus(o)?);
                Ok(1)
            }
            hydrus::T_PAGE_PARSER => {
                self.add_parser(PageParser::from_hydrus(o)?);
                Ok(1)
            }
            hydrus::T_GUG => {
                self.add_gug(Gug::from_hydrus(o)?);
                Ok(1)
            }
            hydrus::T_NESTED_GUG => {
                let g = NestedGug::from_hydrus(o)?;
                self.nested_gugs.retain(|x| x.key != g.key);
                self.nested_gugs.push(g);
                Ok(1)
            }
            hydrus::T_NETWORK_DOMAIN_MANAGER => self.import_domain_manager_info(&o.info),
            other => Err(hydrus::bad(format!(
                "not a downloader object (type {other})"
            ))),
        }
    }

    /// The 9-tuple inside a Hydrus network domain manager.
    pub fn import_domain_manager_info(&mut self, info: &Value) -> Result<usize> {
        let mut n = 0;
        n += self.import_object(&HObj::from_value(hydrus::field(info, 0, "gugs")?)?)?;
        n += self.import_object(&HObj::from_value(hydrus::field(info, 2, "url classes")?)?)?;
        n += self.import_object(&HObj::from_value(hydrus::field(info, 7, "parsers")?)?)?;
        let links = HObj::from_value(hydrus::field(info, 4, "links")?)?;
        if links.type_id == hydrus::T_BYTES_DICT
            && let Some(pairs) = links.info.as_array()
        {
            for p in pairs {
                if let Some(pair) = p.as_array()
                    && pair.len() == 2
                    && let (Some(k), Some(v)) = (pair[0].as_str(), pair[1].as_str())
                {
                    self.links.insert(k.to_string(), v.to_string());
                }
            }
        }
        Ok(n)
    }

    pub fn add_url_class(&mut self, c: UrlClass) {
        self.url_classes.retain(|x| x.key != c.key);
        self.url_classes.push(c);
    }

    pub fn add_parser(&mut self, p: PageParser) {
        self.parsers.retain(|x| x.key != p.key);
        self.parsers.push(p);
    }

    pub fn add_gug(&mut self, g: Gug) {
        self.gugs.retain(|x| x.key != g.key);
        self.gugs.push(g);
    }

    pub fn link(&mut self, url_class_key: &str, parser_key: &str) {
        self.links
            .insert(url_class_key.to_string(), parser_key.to_string());
    }

    /// Everything from `other` on top of `self`; same keys are replaced.
    pub fn merge(&mut self, other: DownloaderSet) {
        for c in other.url_classes {
            self.add_url_class(c);
        }
        for p in other.parsers {
            self.add_parser(p);
        }
        for g in other.gugs {
            self.add_gug(g);
        }
        for g in other.nested_gugs {
            self.nested_gugs.retain(|x| x.key != g.key);
            self.nested_gugs.push(g);
        }
        self.links.extend(other.links);
    }

    pub fn gug_by_name(&self, name: &str) -> Option<&Gug> {
        let find = |name: &str| self.gugs.iter().find(|g| g.name.eq_ignore_ascii_case(name) || g.key == name);
        // A subscription moved over from Hydrus keeps the name its
        // downloader had there; the built-in one takes its place.
        find(name).or_else(|| HYDRUS_GUG_NAMES.iter().find(|(old, _)| old.eq_ignore_ascii_case(name)).and_then(|(_, ours)| find(ours)))
    }

    pub fn parser_by_key(&self, key: &str) -> Option<&PageParser> {
        self.parsers.iter().find(|p| p.key == key)
    }

    /// Hydrus's lookup: masks that match the host, most complex first, then
    /// the most complex class within each mask that accepts the URL.
    pub fn url_class_for(&self, url: &str) -> Option<&UrlClass> {
        let domain = urls::domain_of(url).ok()?;
        self.classes_for_domain(&domain).into_iter().find(|c| c.matches(url))
    }

    /// The url classes that can hold a url of `domain`, in the order they
    /// are tried. Worth keeping per domain when many urls are classified.
    pub fn classes_for_domain(&self, domain: &str) -> Vec<&UrlClass> {
        // Group by mask in first-seen order.
        let mut groups: Vec<(usize, Vec<&UrlClass>)> = Vec::new();
        let mut mask_keys: Vec<String> = Vec::new();
        for c in &self.url_classes {
            let mk = format!(
                "{:?}|{:?}|{}",
                c.domain_mask.raw_domains,
                c.domain_mask.domain_regexes,
                c.domain_mask.match_subdomains
            );
            match mask_keys.iter().position(|k| k == &mk) {
                Some(i) => groups[i].1.push(c),
                None => {
                    mask_keys.push(mk);
                    groups.push((c.domain_mask.sorting_complexity(), vec![c]));
                }
            }
        }
        let mut matching: Vec<(usize, Vec<&UrlClass>)> = groups
            .into_iter()
            .filter(|(_, cs)| cs[0].domain_mask.matches(domain))
            .collect();
        matching.sort_by_key(|(complexity, _)| std::cmp::Reverse(*complexity));
        let mut out = Vec::new();
        for (_, mut classes) in matching {
            classes.sort_by_cached_key(|c| std::cmp::Reverse(c.sorting_complexity_key()));
            out.extend(classes);
        }
        out
    }

    pub fn parser_for(&self, class: &UrlClass) -> Option<&PageParser> {
        self.links
            .get(&class.key)
            .and_then(|k| self.parser_by_key(k))
    }

    /// What a URL is to these downloaders, in a word: `gallery` (a
    /// listing it reads), `post` (a page it parses), `file` (downloaded as
    /// it is), or `None` for an address none of them knows.
    pub fn kind_of(&self, url: &str) -> Option<&'static str> {
        match self.plan(url) {
            Ok(Plan::Parse { class, .. }) => Some(if class.is_gallery() { "gallery" } else { "post" }),
            Ok(Plan::File { .. }) => Some("file"),
            _ => None,
        }
    }

    /// Decide how to handle a URL: direct download, or fetch (maybe via the
    /// API form) and parse.
    pub fn plan(&self, url: &str) -> Result<Plan<'_>> {
        let Some(class) = self.url_class_for(url) else {
            return Ok(Plan::Unknown);
        };
        if class.is_file() {
            return Ok(Plan::File { class });
        }
        if !class.is_parsable() {
            return Ok(Plan::Unknown);
        }
        let (fetch_url, parse_class) = if class.uses_api_url() {
            let api = class.api_url(url)?;
            let api_class = self.url_class_for(&api).ok_or_else(|| {
                DownloaderError::NoParser(format!(
                    "{} converts to {api}, which no url class recognises",
                    class.name
                ))
            })?;
            (api, api_class)
        } else {
            (class.normalise(url, true)?, class)
        };
        let parser = self.parser_for(parse_class).ok_or_else(|| {
            DownloaderError::NoParser(format!(
                "no parser is linked to url class {}",
                parse_class.name
            ))
        })?;
        Ok(Plan::Parse {
            class,
            fetch_url,
            parser,
        })
    }

    /// The canonical form of a URL for storage and dedupe.
    pub fn normalise(&self, url: &str) -> String {
        match self.url_class_for(url) {
            Some(c) => c
                .normalise(url, false)
                .unwrap_or_else(|_| urls::ensure_url_is_encoded(url, false)),
            None => urls::ensure_url_is_encoded(url, false),
        }
    }

    /// Parse fetched text with a plan's parser; `url` seeds the context.
    pub fn parse(&self, parser: &PageParser, url: &str, text: &str) -> Result<Vec<ParsedPost>> {
        let mut ctx = Context::new();
        ctx.insert("url".into(), url.to_string());
        parser.parse(&mut ctx, text)
    }

    /// The gallery page after `url`: a parsed "next" URL if the page gave
    /// one, else the class's own page counter.
    pub fn next_gallery_url(
        &self,
        class: &UrlClass,
        url: &str,
        posts: &[ParsedPost],
    ) -> Option<String> {
        for p in posts {
            if let Some(next) = p.urls(&[crate::parser::URL_NEXT], true).into_iter().next() {
                return Some(next);
            }
        }
        if class.can_generate_next_gallery_page() {
            return class.next_gallery_page(url).ok();
        }
        None
    }

    pub fn summary(&self) -> SetSummary {
        SetSummary {
            url_classes: self.url_classes.len(),
            parsers: self.parsers.len(),
            gugs: self
                .gugs
                .iter()
                .map(|g| GugSummary {
                    key: g.key.clone(),
                    name: g.name.clone(),
                    initial_search_text: g.initial_search_text.clone(),
                    example_search_text: g.example_search_text.clone(),
                    example_url: g.example_url().unwrap_or_default(),
                    functional: self.gug_is_functional(g),
                })
                .collect(),
        }
    }

    fn gug_is_functional(&self, g: &Gug) -> bool {
        g.example_url()
            .ok()
            .is_some_and(|u| matches!(self.plan(&u), Ok(Plan::Parse { .. })))
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct GugSummary {
    pub key: String,
    pub name: String,
    pub initial_search_text: String,
    pub example_search_text: String,
    pub example_url: String,
    /// Whether the example URL resolves to a class with a parser.
    pub functional: bool,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct SetSummary {
    pub url_classes: usize,
    pub parsers: usize,
    pub gugs: Vec<GugSummary>,
}

pub use url_class::{URL_TYPE_FILE, URL_TYPE_GALLERY, URL_TYPE_POST};
