//! Page parsers: formulae pull strings out of a page, content parsers give
//! them meaning (tags, urls, hashes, timestamps, notes, vetoes), and a page
//! parser groups them into posts. Mirrors Hydrus's `ClientParsing`.

use std::collections::HashMap;

use serde_json::Value;

use crate::html::{HtmlFormula, HtmlRule};
use crate::hydrus::{self, HObj, ListEntry};
use crate::strings::{StringConverter, StringMatch, StringProcessor};
use crate::urls;
use crate::{DownloaderError, Result};

/// Variables available to context-variable formulae: `url`, `post_index`.
pub type Context = HashMap<String, String>;

pub const CONTENT_MAPPINGS: u8 = 0;
pub const CONTENT_URLS: u8 = 7;
pub const CONTENT_VETO: u8 = 8;
pub const CONTENT_VARIABLE: u8 = 14;
pub const CONTENT_HASH: u8 = 15;
pub const CONTENT_TIMESTAMP: u8 = 16;
pub const CONTENT_TITLE: u8 = 17;
pub const CONTENT_NOTES: u8 = 18;
pub const CONTENT_HTTP_HEADERS: u8 = 22;

/// URL roles a content parser can assign.
pub const URL_NEXT: u8 = 6;
pub const URL_DESIRED: u8 = 7;
pub const URL_SOURCE: u8 = 8;
pub const URL_SUB_GALLERY: u8 = 9;

pub const TIMESTAMP_MODIFIED_DOMAIN: u8 = 0;

// Formulae

#[derive(Clone, Debug)]
pub enum JsonRule {
    DictKey(StringMatch),
    AllItems,
    IndexedItem(i64),
    Deminify(i64),
    Ascend(usize),
    TestStringItems(StringMatch),
}

pub const JSON_CONTENT_STRING: u8 = 0;
pub const JSON_CONTENT_JSON: u8 = 1;
pub const JSON_CONTENT_DICT_KEYS: u8 = 2;

#[derive(Clone, Debug)]
pub struct JsonFormula {
    pub rules: Vec<JsonRule>,
    pub content_to_fetch: u8,
}

#[derive(Clone, Debug)]
pub enum FormulaKind {
    Html(HtmlFormula),
    Json(JsonFormula),
    ContextVariable(String),
    Zipper {
        formulae: Vec<Formula>,
        sub_phrase: String,
    },
    Nested {
        main: Box<Formula>,
        sub: Box<Formula>,
    },
    Static {
        text: String,
        num: usize,
    },
}

#[derive(Clone, Debug)]
pub struct Formula {
    pub kind: FormulaKind,
    pub name: String,
    pub processor: StringProcessor,
}

impl Formula {
    pub fn json(rules: Vec<JsonRule>) -> Self {
        Self {
            kind: FormulaKind::Json(JsonFormula {
                rules,
                content_to_fetch: JSON_CONTENT_STRING,
            }),
            name: String::new(),
            processor: StringProcessor::default(),
        }
    }

    pub fn with_processor(mut self, processor: StringProcessor) -> Self {
        self.processor = processor;
        self
    }

    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        let i = &o.info;
        let processor_at = |idx: usize| -> Result<StringProcessor> {
            StringProcessor::from_hydrus(&HObj::from_value(hydrus::field(
                i,
                idx,
                "string processor",
            )?)?)
        };
        let name_at = |idx: usize| {
            hydrus::field(i, idx, "name")
                .map(|v| v.as_str().unwrap_or_default().to_string())
                .unwrap_or_default()
        };
        Ok(match o.type_id {
            hydrus::T_PARSE_FORMULA_HTML => {
                let mut rules = Vec::new();
                for entry in HObj::from_value(hydrus::field(i, 0, "tag rules")?)?.list_entries()? {
                    if let ListEntry::Object(r) = entry {
                        rules.push(HtmlRule::from_hydrus(&r)?);
                    }
                }
                Self {
                    kind: FormulaKind::Html(HtmlFormula {
                        rules,
                        content_to_fetch: hydrus::num(
                            hydrus::field(i, 1, "content to fetch")?,
                            "content to fetch",
                        )? as u8,
                        attribute_to_fetch: hydrus::field(i, 2, "attribute")?
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                    }),
                    name: name_at(3),
                    processor: processor_at(4)?,
                }
            }
            hydrus::T_PARSE_FORMULA_JSON => {
                let mut rules = Vec::new();
                for r in hydrus::array(hydrus::field(i, 0, "parse rules")?, "parse rules")? {
                    let pair = hydrus::array(r, "parse rule")?;
                    let t = hydrus::num(&pair[0], "rule type")?;
                    let data = pair.get(1).cloned().unwrap_or(Value::Null);
                    rules.push(match t {
                        0 => {
                            JsonRule::DictKey(StringMatch::from_hydrus(&HObj::from_value(&data)?)?)
                        }
                        1 => JsonRule::AllItems,
                        2 => JsonRule::IndexedItem(data.as_i64().unwrap_or(0)),
                        3 => JsonRule::Deminify(data.as_i64().unwrap_or(0)),
                        4 => JsonRule::Ascend(data.as_u64().unwrap_or(1) as usize),
                        5 => JsonRule::TestStringItems(StringMatch::from_hydrus(
                            &HObj::from_value(&data)?,
                        )?),
                        other => {
                            return Err(hydrus::bad(format!("unknown json parse rule {other}")));
                        }
                    });
                }
                Self {
                    kind: FormulaKind::Json(JsonFormula {
                        rules,
                        content_to_fetch: hydrus::num(
                            hydrus::field(i, 1, "content to fetch")?,
                            "content to fetch",
                        )? as u8,
                    }),
                    name: name_at(2),
                    processor: processor_at(3)?,
                }
            }
            hydrus::T_PARSE_FORMULA_CONTEXT_VARIABLE => Self {
                kind: FormulaKind::ContextVariable(hydrus::string(
                    hydrus::field(i, 0, "variable")?,
                    "variable",
                )?),
                name: name_at(1),
                processor: processor_at(2)?,
            },
            hydrus::T_PARSE_FORMULA_ZIPPER => {
                let mut formulae = Vec::new();
                for entry in HObj::from_value(hydrus::field(i, 0, "formulae")?)?.list_entries()? {
                    if let ListEntry::Object(f) = entry {
                        formulae.push(Formula::from_hydrus(&f)?);
                    }
                }
                Self {
                    kind: FormulaKind::Zipper {
                        formulae,
                        sub_phrase: hydrus::string(
                            hydrus::field(i, 1, "sub phrase")?,
                            "sub phrase",
                        )?,
                    },
                    name: name_at(2),
                    processor: processor_at(3)?,
                }
            }
            hydrus::T_PARSE_FORMULA_NESTED => Self {
                kind: FormulaKind::Nested {
                    main: Box::new(Formula::from_hydrus(&HObj::from_value(hydrus::field(
                        i, 0, "main",
                    )?)?)?),
                    sub: Box::new(Formula::from_hydrus(&HObj::from_value(hydrus::field(
                        i, 1, "sub",
                    )?)?)?),
                },
                name: name_at(2),
                processor: processor_at(3)?,
            },
            hydrus::T_PARSE_FORMULA_STATIC => Self {
                kind: FormulaKind::Static {
                    text: hydrus::string(hydrus::field(i, 0, "static text")?, "static text")?,
                    num: hydrus::field(i, 1, "num")?.as_u64().unwrap_or(1) as usize,
                },
                name: name_at(2),
                processor: processor_at(3)?,
            },
            other => return Err(hydrus::bad(format!("unknown formula type {other}"))),
        })
    }

    fn raw_texts(&self, ctx: &Context, text: &str, collapse_newlines: bool) -> Result<Vec<String>> {
        Ok(match &self.kind {
            FormulaKind::Html(h) => h.raw_texts(text),
            FormulaKind::Json(j) => {
                let v: Value = serde_json::from_str(text).map_err(|e| {
                    if text.contains("<html") || text.contains("<!DOCTYPE") {
                        DownloaderError::Parse("received HTML instead of JSON".into())
                    } else {
                        DownloaderError::Parse(format!("unable to parse that JSON: {e}"))
                    }
                })?;
                json_raw_texts(j, &v)
            }
            FormulaKind::ContextVariable(name) => ctx.get(name).cloned().into_iter().collect(),
            FormulaKind::Zipper {
                formulae,
                sub_phrase,
            } => {
                let mut streams: Vec<Vec<String>> = Vec::new();
                for f in formulae {
                    let s = f.parse(ctx, text, collapse_newlines)?;
                    if s.is_empty() {
                        return Ok(Vec::new());
                    }
                    streams.push(s);
                }
                let n = streams.iter().map(Vec::len).max().unwrap_or(0);
                (0..n)
                    .map(|idx| {
                        let mut raw = sub_phrase.clone();
                        for (num, stream) in streams.iter().enumerate() {
                            let s = if stream.is_empty() {
                                ""
                            } else if idx >= stream.len() {
                                stream.last().map(String::as_str).unwrap_or("")
                            } else {
                                &stream[idx]
                            };
                            raw = raw.replace(&format!("\\{}", num + 1), s);
                        }
                        raw
                    })
                    .collect()
            }
            FormulaKind::Nested { main, sub } => {
                let mut all = Vec::new();
                for m in main.parse(ctx, text, collapse_newlines)? {
                    all.extend(sub.parse(ctx, &m, collapse_newlines)?);
                }
                all
            }
            FormulaKind::Static { text, num } => vec![text.clone(); *num],
        })
    }

    /// Raw texts, cleansed, newline-collapsed or trimmed, then processed.
    pub fn parse(&self, ctx: &Context, text: &str, collapse_newlines: bool) -> Result<Vec<String>> {
        let raw = self.raw_texts(ctx, text, collapse_newlines)?;
        let cleaned: Vec<String> = raw
            .into_iter()
            .map(|t| {
                let t = cleanse(&t);
                if collapse_newlines {
                    remove_newlines(&t)
                } else {
                    t.trim().to_string()
                }
            })
            .collect();
        Ok(self.processor.process(&cleaned))
    }
}

fn cleanse(t: &str) -> String {
    t.chars().filter(|c| *c != '\0').collect()
}

/// Hydrus's `RemoveNewlines`: strip each line, drop blanks, join with nothing.
fn remove_newlines(t: &str) -> String {
    t.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("")
}

fn python_str(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::Bool(b) => Some(if *b { "True".into() } else { "False".into() }),
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

fn sorted_pairs(map: &serde_json::Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut pairs: Vec<(&String, &Value)> = map.iter().collect();
    pairs.sort_by(|a, b| a.0.cmp(b.0));
    pairs
}

fn deminify(node: &[Value], item: &Value) -> Value {
    match item {
        Value::Array(a) => Value::Array(a.iter().map(|i| deminify(node, i)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), deminify(node, v)))
                .collect(),
        ),
        Value::Number(n) => match n.as_u64().and_then(|i| node.get(i as usize)) {
            Some(Value::Number(_)) | None => item.clone(),
            Some(target) => deminify(node, target),
        },
        other => other.clone(),
    }
}

fn json_raw_texts(f: &JsonFormula, root: &Value) -> Vec<String> {
    let mut nodes: Vec<(Value, Vec<Value>)> = vec![(root.clone(), Vec::new())];
    for rule in &f.rules {
        let mut next: Vec<(Value, Vec<Value>)> = Vec::new();
        for (node, stack) in &nodes {
            let mut next_stack = stack.clone();
            next_stack.push(node.clone());
            match rule {
                JsonRule::AllItems => match node {
                    Value::Array(a) => {
                        next.extend(a.iter().map(|i| (i.clone(), next_stack.clone())))
                    }
                    Value::Object(o) => next.extend(
                        sorted_pairs(o)
                            .into_iter()
                            .map(|(_, v)| (v.clone(), next_stack.clone())),
                    ),
                    _ => {}
                },
                JsonRule::IndexedItem(index) => match node {
                    Value::Array(a) => {
                        let len = a.len() as i64;
                        let i = if *index < 0 { len + index } else { *index };
                        if i >= 0 && i < len {
                            next.push((a[i as usize].clone(), next_stack.clone()));
                        }
                    }
                    Value::Object(o) => {
                        let mut keys: Vec<&String> = o.keys().collect();
                        keys.sort_by(|a, b| crate::strings::human_cmp(a, b));
                        let len = keys.len() as i64;
                        let i = if *index < 0 { len + index } else { *index };
                        if i >= 0 && i < len {
                            next.push((o[keys[i as usize]].clone(), next_stack.clone()));
                        }
                    }
                    _ => {}
                },
                JsonRule::DictKey(m) => {
                    if let Value::Object(o) = node {
                        for (k, v) in sorted_pairs(o) {
                            if m.matches(k) {
                                next.push((v.clone(), next_stack.clone()));
                            }
                        }
                    }
                }
                JsonRule::TestStringItems(m) => {
                    if !matches!(node, Value::Array(_) | Value::Object(_))
                        && let Some(text) = python_str(node)
                        && m.matches(&text)
                    {
                        next.push((node.clone(), stack.clone()));
                    }
                }
                JsonRule::Ascend(steps) => {
                    if stack.len() >= *steps && *steps > 0 {
                        let ancestor = stack[stack.len() - steps].clone();
                        let ancestor_stack = stack[..stack.len() - steps].to_vec();
                        next.push((ancestor, ancestor_stack));
                    }
                }
                JsonRule::Deminify(index) => {
                    if let Value::Array(a) = node
                        && let Some(item) = usize::try_from(*index).ok().and_then(|i| a.get(i))
                    {
                        next.push((deminify(a, item), next_stack.clone()));
                    }
                }
            }
        }
        nodes = next;
    }
    let mut out = Vec::new();
    for (node, _) in nodes {
        match f.content_to_fetch {
            JSON_CONTENT_STRING => {
                if !matches!(node, Value::Array(_) | Value::Object(_))
                    && let Some(s) = python_str(&node)
                {
                    out.push(s);
                }
            }
            JSON_CONTENT_JSON => out.push(node.to_string()),
            JSON_CONTENT_DICT_KEYS => {
                if let Value::Object(o) = &node {
                    out.extend(sorted_pairs(o).into_iter().map(|(k, _)| k.clone()));
                }
            }
            _ => {}
        }
    }
    out
}

// Content parsers

#[derive(Clone, Debug, PartialEq)]
pub enum ContentKind {
    Tags {
        namespace: Option<String>,
    },
    Urls {
        url_type: u8,
        priority: i64,
    },
    Veto {
        veto_if_matches: bool,
        string_match: StringMatchSpec,
    },
    Hash {
        hash_type: String,
        encoding: String,
    },
    Timestamp(u8),
    Title(i64),
    Notes(String),
    Variable(String),
    HttpHeaders(String),
}

/// A string match kept comparable for `ContentKind`.
#[derive(Clone, Debug)]
pub struct StringMatchSpec(pub StringMatch);

impl PartialEq for StringMatchSpec {
    fn eq(&self, other: &Self) -> bool {
        self.0.kind == other.0.kind
            && self.0.min_chars == other.0.min_chars
            && self.0.max_chars == other.0.max_chars
    }
}

#[derive(Clone, Debug)]
pub struct ContentParser {
    pub name: String,
    pub kind: ContentKind,
    pub formula: Formula,
}

impl ContentParser {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_CONTENT_PARSER, "content parser")?;
        let i = &o.info;
        let content_type = hydrus::num(hydrus::field(i, 1, "content type")?, "content type")? as u8;
        let add = hydrus::field(i, 3, "additional info")?;
        let kind = match content_type {
            CONTENT_MAPPINGS => ContentKind::Tags {
                namespace: hydrus::opt_string(add),
            },
            CONTENT_URLS => {
                let a = hydrus::array(add, "url info")?;
                ContentKind::Urls {
                    url_type: a
                        .first()
                        .and_then(Value::as_u64)
                        .unwrap_or(URL_DESIRED as u64) as u8,
                    priority: a.get(1).and_then(Value::as_i64).unwrap_or(50),
                }
            }
            CONTENT_VETO => {
                let a = hydrus::array(add, "veto info")?;
                ContentKind::Veto {
                    veto_if_matches: a.first().and_then(Value::as_bool).unwrap_or(true),
                    string_match: StringMatchSpec(StringMatch::from_hydrus(&HObj::from_value(
                        a.get(1).unwrap_or(&Value::Null),
                    )?)?),
                }
            }
            CONTENT_HASH => {
                let a = hydrus::array(add, "hash info")?;
                ContentKind::Hash {
                    hash_type: a
                        .first()
                        .and_then(Value::as_str)
                        .unwrap_or("md5")
                        .to_string(),
                    encoding: a
                        .get(1)
                        .and_then(Value::as_str)
                        .unwrap_or("hex")
                        .to_string(),
                }
            }
            CONTENT_TIMESTAMP => ContentKind::Timestamp(add.as_u64().unwrap_or(0) as u8),
            CONTENT_TITLE => ContentKind::Title(add.as_i64().unwrap_or(0)),
            CONTENT_NOTES => ContentKind::Notes(add.as_str().unwrap_or_default().to_string()),
            CONTENT_VARIABLE => ContentKind::Variable(add.as_str().unwrap_or_default().to_string()),
            CONTENT_HTTP_HEADERS => {
                ContentKind::HttpHeaders(add.as_str().unwrap_or_default().to_string())
            }
            other => return Err(hydrus::bad(format!("unknown content type {other}"))),
        };
        Ok(Self {
            name: hydrus::field(i, 0, "name")?
                .as_str()
                .unwrap_or_default()
                .to_string(),
            kind,
            formula: Formula::from_hydrus(&HObj::from_value(hydrus::field(i, 2, "formula")?)?)?,
        })
    }

    pub fn parse(&self, ctx: &Context, text: &str) -> Result<Vec<Content>> {
        let collapse = !matches!(self.kind, ContentKind::Notes(_));
        let mut texts = self
            .formula
            .parse(ctx, text, collapse)
            .map_err(|e| DownloaderError::Parse(format!("content parser {}: {e}", self.name)))?;
        match &self.kind {
            ContentKind::Notes(_) => {
                texts = texts
                    .iter()
                    .map(|t| clean_note(t))
                    .filter(|t| !t.is_empty())
                    .collect()
            }
            ContentKind::Urls { .. } => {
                let base = ctx.get("url").cloned();
                texts = texts
                    .iter()
                    .map(|u| {
                        let mut u = u.clone();
                        if !urls::looks_like_full_url(&u)
                            && (u.contains("http://") || u.contains("https://"))
                        {
                            u = remove_pre_url_gubbins(&u);
                        }
                        if !urls::looks_like_full_url(&u)
                            && let Some(b) = &base
                        {
                            u = urls::urljoin(b, &u);
                        }
                        urls::ensure_url_is_encoded(&u, true)
                    })
                    .collect();
            }
            ContentKind::Title(_) => {
                texts = texts
                    .iter()
                    .map(|t| html_escape::decode_html_entities(t).into_owned())
                    .collect()
            }
            ContentKind::Veto {
                veto_if_matches,
                string_match,
            } => {
                let found = texts.iter().any(|t| string_match.0.matches(t));
                let do_veto = (*veto_if_matches && found) || (!*veto_if_matches && !found);
                if do_veto {
                    return Err(DownloaderError::Veto(self.name.clone()));
                }
                return Ok(Vec::new());
            }
            _ => {}
        }
        Ok(texts
            .into_iter()
            .map(|text| Content {
                name: self.name.clone(),
                kind: self.kind.clone(),
                text,
            })
            .collect())
    }
}

fn clean_note(t: &str) -> String {
    let lines: Vec<&str> = t.trim().lines().map(str::trim_end).collect();
    let mut out: Vec<&str> = Vec::new();
    let mut blank_run = 0;
    for l in lines {
        if l.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                out.push("");
            }
        } else {
            blank_run = 0;
            out.push(l);
        }
    }
    out.join("\n").trim().to_string()
}

fn remove_pre_url_gubbins(u: &str) -> String {
    let mut s = u.to_string();
    if let Ok(re) = crate::strings::compile(r"^.*\s(?P<scheme>https?://)")
        && let Some(c) = re.captures(&s)
    {
        let scheme = c
            .name("scheme")
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        s = re.replace(&s, scheme.as_str()).into_owned();
    }
    if let Ok(re) = crate::strings::compile(r"^(?:https?://)+(?P<scheme>https?://)")
        && let Some(c) = re.captures(&s)
    {
        let scheme = c
            .name("scheme")
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        s = re.replace(&s, scheme.as_str()).into_owned();
    }
    s
}

/// One parsed value with its meaning.
#[derive(Clone, Debug)]
pub struct Content {
    pub name: String,
    pub kind: ContentKind,
    pub text: String,
}

/// Everything parsed for one post (file).
#[derive(Clone, Debug, Default)]
pub struct ParsedPost {
    pub contents: Vec<Content>,
}

impl ParsedPost {
    pub fn is_empty(&self) -> bool {
        self.contents.is_empty()
    }

    pub fn merge(&mut self, other: ParsedPost) {
        self.contents.extend(other.contents);
    }

    /// Tags with namespaces applied, cleaned and deduplicated in order.
    pub fn tags(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for c in &self.contents {
            if let ContentKind::Tags { namespace } = &c.kind {
                let combined = match namespace {
                    None => c.text.clone(),
                    Some(ns) if ns.is_empty() => {
                        if c.text.contains(':') {
                            format!(":{}", c.text)
                        } else {
                            c.text.clone()
                        }
                    }
                    Some(ns) => format!("{ns}:{}", c.text),
                };
                if let Ok(t) = hyrust_core::Tag::parse(&combined) {
                    let s = t.to_string();
                    if !out.contains(&s) {
                        out.push(s);
                    }
                }
            }
        }
        out
    }

    /// URLs of the given roles. With `top_priority` only the highest
    /// priority group is returned.
    pub fn urls(&self, types: &[u8], top_priority: bool) -> Vec<String> {
        let mut by_priority: Vec<(i64, Vec<String>)> = Vec::new();
        for c in &self.contents {
            if let ContentKind::Urls { url_type, priority } = &c.kind
                && types.contains(url_type)
            {
                match by_priority.iter_mut().find(|(p, _)| p == priority) {
                    Some((_, list)) => list.push(c.text.clone()),
                    None => by_priority.push((*priority, vec![c.text.clone()])),
                }
            }
        }
        let mut list: Vec<String> = if top_priority {
            by_priority.sort_by_key(|(p, _)| std::cmp::Reverse(*p));
            by_priority
                .into_iter()
                .next()
                .map(|(_, l)| l)
                .unwrap_or_default()
        } else {
            by_priority.into_iter().flat_map(|(_, l)| l).collect()
        };
        let mut seen = std::collections::HashSet::new();
        list.retain(|u| seen.insert(u.clone()));
        list
    }

    pub fn has_pursuable_urls(&self) -> bool {
        self.contents.iter().any(|c| {
            matches!(
                c.kind,
                ContentKind::Urls {
                    url_type: URL_DESIRED,
                    ..
                }
            )
        })
    }

    /// `(hash type, bytes)` for every hash that decoded.
    pub fn hashes(&self) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        for c in &self.contents {
            if let ContentKind::Hash {
                hash_type,
                encoding,
            } = &c.kind
            {
                let decoded = match encoding.as_str() {
                    "base64" => {
                        use base64::Engine;
                        base64::engine::general_purpose::STANDARD
                            .decode(c.text.trim())
                            .ok()
                    }
                    _ => hex_decode(c.text.trim()),
                };
                if let Some(bytes) = decoded {
                    out.push((hash_type.clone(), bytes));
                }
            }
        }
        out
    }

    pub fn timestamp(&self, timestamp_type: u8) -> Option<i64> {
        let now = hyrust_core::now_ms() as i64 / 1000;
        self.contents
            .iter()
            .filter_map(|c| match &c.kind {
                ContentKind::Timestamp(t) if *t == timestamp_type => {
                    c.text.trim().parse::<i64>().ok()
                }
                _ => None,
            })
            .map(|ts| {
                if timestamp_type == TIMESTAMP_MODIFIED_DOMAIN {
                    ts.min(now - 5)
                } else {
                    ts
                }
            })
            .min()
    }

    pub fn notes(&self) -> Vec<(String, String)> {
        let mut rows: Vec<(String, String, String)> = self
            .contents
            .iter()
            .filter_map(|c| match &c.kind {
                ContentKind::Notes(name) => {
                    let text = clean_note(&c.text);
                    (!text.is_empty()).then(|| (c.name.clone(), name.clone(), text))
                }
                _ => None,
            })
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows.into_iter().map(|(_, n, t)| (n, t)).collect()
    }

    pub fn title(&self) -> Option<String> {
        self.contents
            .iter()
            .filter_map(|c| match &c.kind {
                ContentKind::Title(p) => Some((*p, c.text.clone())),
                _ => None,
            })
            .max_by_key(|(p, _)| *p)
            .map(|(_, t)| t)
    }
}

/// What an importer needs from a parsed post, serialisable so a gallery
/// page's posts can be queued as job items.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct PostData {
    /// Best file URL first.
    pub file_urls: Vec<String>,
    pub source_urls: Vec<String>,
    pub tags: Vec<String>,
    pub md5: Option<String>,
    pub sha256: Option<String>,
    pub timestamp: Option<i64>,
    pub notes: Vec<(String, String)>,
    pub title: Option<String>,
    /// One file of a post that has several: its source urls belong to the
    /// whole post, so dedupe by the file url alone.
    #[serde(default)]
    pub shared_source: bool,
    /// The page the file was seen on, sent as the Referer when the file's
    /// own url class asks for none (a browser's "send to Hyrust").
    #[serde(default)]
    pub referer: Option<String>,
    /// The site the post was read from, as its files are tagged
    /// (`source:e621`). None for a bare file address.
    #[serde(default)]
    pub site: Option<String>,
}

impl PostData {
    pub fn from_post(p: &ParsedPost) -> Self {
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let hashes = p.hashes();
        Self {
            file_urls: p.urls(&[URL_DESIRED], true),
            source_urls: p.urls(&[URL_SOURCE], false),
            tags: p.tags(),
            md5: hashes
                .iter()
                .find(|(t, b)| t == "md5" && b.len() == 16)
                .map(|(_, b)| hex(b)),
            sha256: hashes
                .iter()
                .find(|(t, b)| t == "sha256" && b.len() == 32)
                .map(|(_, b)| hex(b)),
            timestamp: p.timestamp(TIMESTAMP_MODIFIED_DOMAIN),
            notes: p.notes(),
            title: p.title(),
            shared_source: false,
            referer: None,
            site: None,
        }
    }
}

/// Pairs of hex digits to bytes. Works on bytes, not string slices: page
/// text can hold multi-byte characters, and slicing one in half panics.
fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if !b.len().is_multiple_of(2) {
        return None;
    }
    b.as_chunks::<2>().0.iter().map(hex_byte).collect()
}

/// One byte from two hex digits; None for anything else.
pub(crate) fn hex_byte(&[hi, lo]: &[u8; 2]) -> Option<u8> {
    let digit = |c: u8| (c as char).to_digit(16);
    Some((digit(hi)? * 16 + digit(lo)?) as u8)
}

// Page parsers

#[derive(Clone, Debug)]
pub struct Subsidiary {
    pub formula: Formula,
    pub sort_by_source_time: bool,
    pub parser: PageParser,
}

#[derive(Clone, Debug)]
pub struct PageParser {
    pub key: String,
    pub name: String,
    pub pre_converter: StringConverter,
    pub subsidiaries: Vec<Subsidiary>,
    pub content_parsers: Vec<ContentParser>,
    pub example_urls: Vec<String>,
}

impl PageParser {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_PAGE_PARSER, "page parser")?;
        let i = &o.info;
        let mut subsidiaries = Vec::new();
        for entry in HObj::from_value(hydrus::field(i, 3, "subsidiary parsers")?)?.list_entries()? {
            let ListEntry::Object(s) = entry else {
                continue;
            };
            s.expect(hydrus::T_SUBSIDIARY_PAGE_PARSER, "subsidiary page parser")?;
            subsidiaries.push(Subsidiary {
                formula: Formula::from_hydrus(&HObj::from_value(hydrus::field(
                    &s.info, 0, "formula",
                )?)?)?,
                sort_by_source_time: hydrus::field(&s.info, 1, "sort")
                    .map(|v| v.as_bool().unwrap_or(false))
                    .unwrap_or(false),
                parser: PageParser::from_hydrus(&HObj::from_value(hydrus::field(
                    &s.info,
                    2,
                    "page parser",
                )?)?)?,
            });
        }
        let mut content_parsers = Vec::new();
        for entry in HObj::from_value(hydrus::field(i, 4, "content parsers")?)?.list_entries()? {
            if let ListEntry::Object(c) = entry {
                content_parsers.push(ContentParser::from_hydrus(&c)?);
            }
        }
        Ok(Self {
            key: hydrus::string(hydrus::field(i, 1, "parser key")?, "parser key")?,
            name: hydrus::field(i, 0, "name")?
                .as_str()
                .map(str::to_string)
                .or_else(|| o.name.clone())
                .unwrap_or_default(),
            pre_converter: StringConverter::from_hydrus(&HObj::from_value(hydrus::field(
                i,
                2,
                "pre converter",
            )?)?)?,
            subsidiaries,
            content_parsers,
            example_urls: hydrus::field(i, 5, "example urls")?
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    /// Parse a page into posts. A veto on the top level aborts the page.
    pub fn parse(&self, ctx: &mut Context, text: &str) -> Result<Vec<ParsedPost>> {
        let converted = self.pre_converter.convert(text)?;
        ctx.entry("post_index".into()).or_insert_with(|| "0".into());
        let mut my_post = ParsedPost::default();
        for cp in &self.content_parsers {
            my_post.contents.extend(cp.parse(ctx, &converted)?);
        }
        if my_post.has_pursuable_urls() {
            let n: u64 = ctx
                .get("post_index")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            ctx.insert("post_index".into(), (n + 1).to_string());
        }
        if self.subsidiaries.is_empty() {
            return Ok(if my_post.is_empty() {
                Vec::new()
            } else {
                vec![my_post]
            });
        }
        let mut subs: Vec<&Subsidiary> = self.subsidiaries.iter().collect();
        subs.sort_by_key(|s| s.parser.name.to_lowercase());
        let mut posts = Vec::new();
        for sub in subs {
            let Ok(snippets) = sub.formula.parse(ctx, &converted, false) else {
                continue;
            };
            for snippet in snippets.into_iter().filter(|s| !s.is_empty()) {
                match sub.parser.parse(ctx, &snippet) {
                    Ok(sub_posts) => {
                        for mut p in sub_posts {
                            p.merge(my_post.clone());
                            posts.push(p);
                        }
                    }
                    Err(DownloaderError::Veto(_)) => continue,
                    Err(e) => {
                        return Err(DownloaderError::Parse(format!(
                            "subsidiary page parser {}: {e}",
                            sub.parser.name
                        )));
                    }
                }
            }
            if sub.sort_by_source_time {
                posts.sort_by_key(|p| p.timestamp(TIMESTAMP_MODIFIED_DOMAIN).unwrap_or(0));
            }
        }
        Ok(posts)
    }

    /// Namespaces this parser can produce, for display.
    pub fn namespaces(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for cp in &self.content_parsers {
            if let ContentKind::Tags {
                namespace: Some(ns),
            } = &cp.kind
                && !out.contains(ns)
            {
                out.push(ns.clone());
            }
        }
        for s in &self.subsidiaries {
            for ns in s.parser.namespaces() {
                if !out.contains(&ns) {
                    out.push(ns);
                }
            }
        }
        out.sort();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_decode_refuses_non_hex_without_panicking() {
        assert_eq!(hex_decode("48690a"), Some(vec![0x48, 0x69, 0x0a]));
        assert_eq!(hex_decode("4"), None);
        assert_eq!(hex_decode("+f"), None);
        // "é" is two bytes: byte slicing at 2 would split "aé" mid-character
        assert_eq!(hex_decode("aé"), None);
        assert_eq!(hex_decode("ééé"), None);
    }

    fn obj(v: serde_json::Value) -> HObj {
        HObj::from_value(&v).unwrap()
    }

    const SM_ANY: &str = r#"[51, 1, [3, "", null, null, ""]]"#;

    fn sm_fixed(s: &str) -> serde_json::Value {
        serde_json::json!([51, 1, [0, s, null, null, s]])
    }

    #[test]
    fn json_formula_walks_keys_and_items() {
        let any: serde_json::Value = serde_json::from_str(SM_ANY).unwrap();
        let f = Formula::from_hydrus(&obj(serde_json::json!([
            31,
            4,
            [
                [[0, sm_fixed("tags")], [0, sm_fixed("artist")], [1, null]],
                0,
                "",
                [84, 1, [26, 3, []]]
            ]
        ])))
        .unwrap();
        let ctx = Context::new();
        let got = f
            .parse(
                &ctx,
                r#"{"tags": {"artist": ["a", "b"], "general": ["c"]}, "n": 1}"#,
                true,
            )
            .unwrap();
        assert_eq!(got, vec!["a", "b"]);
        let f = Formula::from_hydrus(&obj(serde_json::json!([
            31,
            4,
            [
                [[1, null], [0, sm_fixed("id")]],
                0,
                "",
                [84, 1, [26, 3, []]]
            ]
        ])))
        .unwrap();
        assert_eq!(
            f.parse(&ctx, r#"[{"id": 5, "x": true}, {"id": 7}]"#, true)
                .unwrap(),
            vec!["5", "7"]
        );
        let f = Formula::from_hydrus(&obj(serde_json::json!([
            31,
            4,
            [
                [[0, sm_fixed("flags")], [0, sm_fixed("deleted")]],
                0,
                "",
                [84, 1, [26, 3, []]]
            ]
        ])))
        .unwrap();
        assert_eq!(
            f.parse(&ctx, r#"{"flags": {"deleted": true}}"#, true)
                .unwrap(),
            vec!["True"]
        );
        let f = Formula::from_hydrus(&obj(serde_json::json!([
            31,
            4,
            [
                [
                    [0, sm_fixed("a")],
                    [5, any.clone()],
                    [4, 1],
                    [0, sm_fixed("b")]
                ],
                0,
                "",
                [84, 1, [26, 3, []]]
            ]
        ])))
        .unwrap();
        assert_eq!(
            f.parse(&ctx, r#"{"a": "x", "b": "y"}"#, true).unwrap(),
            vec!["y"]
        );
        let f = Formula::from_hydrus(&obj(serde_json::json!([
            31,
            4,
            [[[2, -1]], 1, "", [84, 1, [26, 3, []]]]
        ])))
        .unwrap();
        assert_eq!(
            f.parse(&ctx, r#"[1, {"k": 2}]"#, true).unwrap(),
            vec![r#"{"k":2}"#]
        );
    }

    #[test]
    fn zipper_static_and_context() {
        let ctx: Context = [("url".to_string(), "https://e926.net/posts/9".to_string())]
            .into_iter()
            .collect();
        let f = Formula::from_hydrus(&obj(serde_json::json!([
            59,
            3,
            [
                [
                    26,
                    3,
                    [
                        [2, [60, 3, ["url", "", [84, 1, [26, 3, []]]]]],
                        [2, [136, 1, ["suffix", 1, "", [84, 1, [26, 3, []]]]]]
                    ]
                ],
                "\\1/\\2",
                "",
                [84, 1, [26, 3, []]]
            ]
        ])))
        .unwrap();
        assert_eq!(
            f.parse(&ctx, "", true).unwrap(),
            vec!["https://e926.net/posts/9/suffix"]
        );
    }

    #[test]
    fn content_parsers_assign_meaning_and_veto() {
        let ctx: Context = [("url".to_string(), "https://e926.net/posts/9".to_string())]
            .into_iter()
            .collect();
        let json = r#"{"files": {"original": {"url": "https://static1.e926.net/x.png"}, "meta": {"md5": "ab"}}, "tags": {"artist": ["someone"]}, "rel": "/posts/3", "flags": {"deleted": false}}"#;
        let empty_proc = serde_json::json!([84, 1, [26, 3, []]]);
        let tags = ContentParser::from_hydrus(&obj(serde_json::json!([
            30,
            7,
            [
                "artist",
                0,
                [
                    31,
                    4,
                    [
                        [[0, sm_fixed("tags")], [0, sm_fixed("artist")], [1, null]],
                        0,
                        "",
                        empty_proc.clone()
                    ]
                ],
                "creator"
            ]
        ])))
        .unwrap();
        let urls = ContentParser::from_hydrus(&obj(serde_json::json!([
            30,
            7,
            [
                "file",
                7,
                [
                    31,
                    4,
                    [
                        [
                            [0, sm_fixed("files")],
                            [0, sm_fixed("original")],
                            [0, sm_fixed("url")]
                        ],
                        0,
                        "",
                        empty_proc.clone()
                    ]
                ],
                [7, 50]
            ]
        ])))
        .unwrap();
        let rel = ContentParser::from_hydrus(&obj(serde_json::json!([
            30,
            7,
            [
                "rel",
                7,
                [31, 4, [[[0, sm_fixed("rel")]], 0, "", empty_proc.clone()]],
                [8, 50]
            ]
        ])))
        .unwrap();
        let hash = ContentParser::from_hydrus(&obj(serde_json::json!([
            30,
            7,
            [
                "md5",
                15,
                [
                    31,
                    4,
                    [
                        [
                            [0, sm_fixed("files")],
                            [0, sm_fixed("meta")],
                            [0, sm_fixed("md5")]
                        ],
                        0,
                        "",
                        empty_proc.clone()
                    ]
                ],
                ["md5", "hex"]
            ]
        ])))
        .unwrap();
        let veto = ContentParser::from_hydrus(&obj(serde_json::json!([
            30,
            7,
            [
                "deleted",
                8,
                [
                    31,
                    4,
                    [
                        [[0, sm_fixed("flags")], [0, sm_fixed("deleted")]],
                        0,
                        "",
                        empty_proc.clone()
                    ]
                ],
                [true, sm_fixed("True")]
            ]
        ])))
        .unwrap();
        let mut post = ParsedPost::default();
        for cp in [&tags, &urls, &rel, &hash, &veto] {
            post.contents.extend(cp.parse(&ctx, json).unwrap());
        }
        assert_eq!(post.tags(), vec!["creator:someone"]);
        assert_eq!(
            post.urls(&[URL_DESIRED], true),
            vec!["https://static1.e926.net/x.png"]
        );
        assert_eq!(
            post.urls(&[URL_SOURCE], false),
            vec!["https://e926.net/posts/3"]
        );
        assert_eq!(post.hashes(), vec![("md5".to_string(), vec![0xab])]);
        let deleted = json.replace("false", "true");
        assert!(matches!(
            veto.parse(&ctx, &deleted),
            Err(DownloaderError::Veto(_))
        ));
    }
}
