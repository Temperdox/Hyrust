//! String processing steps, mirroring Hydrus's `ClientStrings`: match,
//! convert, split, sort, slice, join, tag filter, and the processor that
//! chains them.

use base64::Engine;
use jiff::fmt::strtime;
use jiff::tz::TimeZone;
use jiff::{Timestamp, civil};
use serde_json::Value;

use crate::hydrus::{self, HObj, ListEntry};
use crate::{DownloaderError, Result};

// String match

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatchType {
    Fixed(String),
    Flexible(u8),
    Regex(String),
    Any,
}

pub const FLEXIBLE_ALPHA: u8 = 0;
pub const FLEXIBLE_ALPHANUMERIC: u8 = 1;
pub const FLEXIBLE_NUMERIC: u8 = 2;
pub const FLEXIBLE_HEX: u8 = 3;
pub const FLEXIBLE_BASE64: u8 = 4;
pub const FLEXIBLE_BASE64URL: u8 = 5;
pub const FLEXIBLE_BASE64_URL_ENCODED: u8 = 6;

#[derive(Clone, Debug)]
pub struct StringMatch {
    pub kind: MatchType,
    pub min_chars: Option<usize>,
    pub max_chars: Option<usize>,
    pub example: String,
}

impl Default for StringMatch {
    fn default() -> Self {
        Self {
            kind: MatchType::Any,
            min_chars: None,
            max_chars: None,
            example: String::new(),
        }
    }
}

impl StringMatch {
    pub fn fixed(s: &str) -> Self {
        Self {
            kind: MatchType::Fixed(s.to_string()),
            ..Default::default()
        }
    }

    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_STRING_MATCH, "string match")?;
        let i = &o.info;
        let match_type = hydrus::num(hydrus::field(i, 0, "match type")?, "match type")?;
        let value = hydrus::field(i, 1, "match value")?;
        let kind = match match_type {
            0 => MatchType::Fixed(value.as_str().unwrap_or_default().to_string()),
            1 => MatchType::Flexible(hydrus::num(value, "flexible kind")? as u8),
            2 => MatchType::Regex(value.as_str().unwrap_or_default().to_string()),
            _ => MatchType::Any,
        };
        Ok(Self {
            kind,
            min_chars: hydrus::field(i, 2, "min")?.as_u64().map(|n| n as usize),
            max_chars: hydrus::field(i, 3, "max")?.as_u64().map(|n| n as usize),
            example: hydrus::field(i, 4, "example")?
                .as_str()
                .unwrap_or_default()
                .to_string(),
        })
    }

    pub fn makes_changes(&self) -> bool {
        self.min_chars.is_some() || self.max_chars.is_some() || self.kind != MatchType::Any
    }

    pub fn matches(&self, text: &str) -> bool {
        self.test(text).is_ok()
    }

    pub fn test(&self, text: &str) -> std::result::Result<(), String> {
        let len = text.chars().count();
        if let Some(min) = self.min_chars
            && len < min
        {
            return Err(format!("{text:?} had fewer than {min} characters"));
        }
        if let Some(max) = self.max_chars
            && len > max
        {
            return Err(format!("{text:?} had more than {max} characters"));
        }
        match &self.kind {
            MatchType::Any => Ok(()),
            MatchType::Fixed(v) => {
                if text == v {
                    Ok(())
                } else {
                    Err(format!("{text:?} did not exactly match {v:?}"))
                }
            }
            MatchType::Flexible(kind) => {
                let (pattern, reason) = match *kind {
                    FLEXIBLE_ALPHA => (r"^[a-zA-Z]+$", "had non-alpha characters"),
                    FLEXIBLE_ALPHANUMERIC => (r"^[a-zA-Z\d]+$", "had non-alphanumeric characters"),
                    FLEXIBLE_NUMERIC => (r"^\d+$", "had non-numeric characters"),
                    FLEXIBLE_HEX => (r"^[\da-fA-F]+$", "had non-hex characters"),
                    FLEXIBLE_BASE64 => (r"^[a-zA-Z\d+/]+={0,2}$", "had non-base64 characters"),
                    FLEXIBLE_BASE64_URL_ENCODED => (
                        r"^([a-zA-Z\d]|%2B|%2F)+(%3D){0,2}$",
                        "had non-base64 (url-encoded) characters",
                    ),
                    FLEXIBLE_BASE64URL => {
                        (r"^[a-zA-Z\d\-_]+={0,2}$", "had non-base64url characters")
                    }
                    _ => return Err("unknown flexible match".into()),
                };
                regex_search(pattern, text, reason)
            }
            MatchType::Regex(r) => regex_search(r, text, &format!("did not match {r:?}")),
        }
    }
}

fn regex_search(pattern: &str, text: &str, reason: &str) -> std::result::Result<(), String> {
    let re = compile(pattern).map_err(|e| format!("that regex did not work: {e}"))?;
    let joined: String = text.lines().collect::<Vec<_>>().join("");
    if re.is_match(joined.trim()) {
        Ok(())
    } else {
        Err(format!("{text:?} {reason}"))
    }
}

/// Compile a Python-flavoured regex. Hydrus patterns use `\1` style groups
/// only in replacements; the `regex` crate handles the search side.
pub fn compile(pattern: &str) -> std::result::Result<regex::Regex, regex::Error> {
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<String, regex::Regex>> = std::cell::RefCell::new(std::collections::HashMap::new());
    }
    CACHE.with(|c| {
        if let Some(r) = c.borrow().get(pattern) {
            return Ok(r.clone());
        }
        let r = regex::Regex::new(pattern)?;
        c.borrow_mut().insert(pattern.to_string(), r.clone());
        Ok(r)
    })
}

/// Translate a Python `re.sub` replacement (`\1`, `\g<name>`) into the
/// `regex` crate's `$1`, `${name}` form.
pub fn python_replacement(repl: &str) -> String {
    let mut out = String::with_capacity(repl.len() + 4);
    let chars: Vec<char> = repl.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '$' {
            out.push_str("$$");
            i += 1;
            continue;
        }
        if c == '\\' && i + 1 < chars.len() {
            let n = chars[i + 1];
            if n.is_ascii_digit() {
                let mut j = i + 1;
                let mut digits = String::new();
                while j < chars.len() && chars[j].is_ascii_digit() {
                    digits.push(chars[j]);
                    j += 1;
                }
                out.push_str(&format!("${{{digits}}}"));
                i = j;
                continue;
            }
            if n == 'g'
                && i + 2 < chars.len()
                && chars[i + 2] == '<'
                && let Some(end) = chars[i + 3..].iter().position(|&x| x == '>')
            {
                let name: String = chars[i + 3..i + 3 + end].iter().collect();
                out.push_str(&format!("${{{name}}}"));
                i = i + 3 + end + 1;
                continue;
            }
            match n {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '\\' => out.push('\\'),
                other => {
                    out.push(other);
                }
            }
            i += 2;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

// String converter

pub const ENCODING_URL_PERCENT: u8 = 0;
pub const ENCODING_UNICODE_ESCAPE: u8 = 1;
pub const ENCODING_HTML_ENTITIES: u8 = 2;
pub const ENCODING_HEX_UTF8: u8 = 3;
pub const ENCODING_BASE64_UTF8: u8 = 4;
pub const ENCODING_BASE64URL_UTF8: u8 = 5;

#[derive(Clone, Debug)]
pub enum Conversion {
    RemoveFromBeginning(usize),
    RemoveFromEnd(usize),
    PrependText(String),
    AppendText(String),
    Encode(u8),
    Decode(u8),
    ClipFromBeginning(usize),
    ClipFromEnd(usize),
    Reverse,
    RegexSub {
        pattern: String,
        repl: String,
    },
    /// `(strptime phrase, timezone, offset seconds)`; timezone 0 utc, 1 local, 2 offset.
    DateDecode {
        phrase: String,
        timezone: u8,
        offset: i64,
    },
    IntegerAddition(i64),
    DateEncode {
        phrase: String,
        timezone: u8,
    },
    HashFunction(String),
    DateparserDecode,
    AppendRandom {
        population: String,
        count: usize,
    },
    /// A transform written in Rust, for shapes the other conversions cannot
    /// express (see `crate::x`). Built-in definitions only; it has no Hydrus
    /// export form.
    Native(NativeConversion),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeConversion {
    /// X API responses: inline `includes` into each tweet and pick the best
    /// file url of every media item.
    XPrepare,
    /// A tweet id becomes the keyless syndication lookup url.
    XSyndicationLookup,
}

#[derive(Clone, Debug, Default)]
pub struct StringConverter {
    pub conversions: Vec<Conversion>,
    pub example: String,
}

impl StringConverter {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_STRING_CONVERTER, "string converter")?;
        let list = hydrus::array(hydrus::field(&o.info, 0, "conversions")?, "conversions")?;
        let mut conversions = Vec::new();
        for c in list {
            let pair = hydrus::array(c, "conversion")?;
            let t = hydrus::num(&pair[0], "conversion type")?;
            let data = pair.get(1).cloned().unwrap_or(Value::Null);
            let n = |v: &Value| v.as_i64().unwrap_or(0).max(0) as usize;
            let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
            conversions.push(match t {
                0 => Conversion::RemoveFromBeginning(n(&data)),
                1 => Conversion::RemoveFromEnd(n(&data)),
                2 => Conversion::PrependText(s(&data)),
                3 => Conversion::AppendText(s(&data)),
                4 => Conversion::Encode(data.as_u64().unwrap_or(0) as u8),
                5 => Conversion::Decode(data.as_u64().unwrap_or(0) as u8),
                6 => Conversion::ClipFromBeginning(n(&data)),
                7 => Conversion::ClipFromEnd(n(&data)),
                8 => Conversion::Reverse,
                9 => {
                    let a = hydrus::array(&data, "regex sub")?;
                    Conversion::RegexSub {
                        pattern: s(&a[0]),
                        repl: a.get(1).map(s).unwrap_or_default(),
                    }
                }
                10 => {
                    let a = hydrus::array(&data, "date decode")?;
                    Conversion::DateDecode {
                        phrase: s(&a[0]),
                        timezone: a.get(1).and_then(Value::as_u64).unwrap_or(0) as u8,
                        offset: a.get(2).and_then(Value::as_i64).unwrap_or(0),
                    }
                }
                11 => Conversion::IntegerAddition(data.as_i64().unwrap_or(0)),
                12 => {
                    let a = hydrus::array(&data, "date encode")?;
                    Conversion::DateEncode {
                        phrase: s(&a[0]),
                        timezone: a.get(1).and_then(Value::as_u64).unwrap_or(0) as u8,
                    }
                }
                13 => Conversion::HashFunction(s(&data)),
                14 => Conversion::DateparserDecode,
                15 => {
                    let a = hydrus::array(&data, "append random")?;
                    Conversion::AppendRandom {
                        population: s(&a[0]),
                        count: a.get(1).map(n).unwrap_or(0),
                    }
                }
                other => return Err(hydrus::bad(format!("unknown string conversion {other}"))),
            });
        }
        Ok(Self {
            conversions,
            example: hydrus::field(&o.info, 1, "example")?
                .as_str()
                .unwrap_or_default()
                .to_string(),
        })
    }

    pub fn makes_changes(&self) -> bool {
        !self.conversions.is_empty()
    }

    pub fn convert(&self, input: &str) -> Result<String> {
        let mut s = input.to_string();
        for c in &self.conversions {
            s = apply(c, &s).map_err(|e| {
                DownloaderError::Convert(format!("could not apply {c:?} to {s:?}: {e}"))
            })?;
        }
        Ok(s)
    }
}

fn take_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn apply(c: &Conversion, s: &str) -> std::result::Result<String, String> {
    Ok(match c {
        Conversion::RemoveFromBeginning(n) => s.chars().skip(*n).collect(),
        Conversion::RemoveFromEnd(n) => {
            let len = s.chars().count();
            take_chars(s, len.saturating_sub(*n))
        }
        Conversion::ClipFromBeginning(n) => take_chars(s, *n),
        Conversion::ClipFromEnd(n) => {
            let len = s.chars().count();
            s.chars().skip(len.saturating_sub(*n)).collect()
        }
        Conversion::PrependText(t) => format!("{t}{s}"),
        Conversion::AppendText(t) => format!("{s}{t}"),
        Conversion::Native(NativeConversion::XPrepare) => crate::x::prepare(s)?,
        Conversion::Native(NativeConversion::XSyndicationLookup) => crate::x::syndication_url(s),
        Conversion::AppendRandom { population, count } => {
            let chars: Vec<char> = population.chars().collect();
            let mut out = s.to_string();
            if !chars.is_empty() {
                for _ in 0..*count {
                    let i = (now_nanos() as usize).wrapping_mul(2654435761) % chars.len();
                    out.push(chars[i]);
                }
            }
            out
        }
        Conversion::Encode(kind) => match *kind {
            ENCODING_URL_PERCENT => crate::urls::quote(s, ""),
            ENCODING_UNICODE_ESCAPE => s
                .chars()
                .map(|c| {
                    if c.is_ascii() {
                        c.to_string()
                    } else {
                        format!("\\u{:04x}", c as u32)
                    }
                })
                .collect(),
            ENCODING_HTML_ENTITIES => html_escape::encode_safe(s).into_owned(),
            ENCODING_HEX_UTF8 => s.bytes().map(|b| format!("{b:02x}")).collect(),
            ENCODING_BASE64_UTF8 => base64::engine::general_purpose::STANDARD.encode(s.as_bytes()),
            ENCODING_BASE64URL_UTF8 => {
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s.as_bytes())
            }
            _ => return Err("unknown encode type".into()),
        },
        Conversion::Decode(kind) => match *kind {
            ENCODING_URL_PERCENT => crate::urls::unquote(s),
            ENCODING_UNICODE_ESCAPE => unescape_unicode(s),
            ENCODING_HTML_ENTITIES => html_escape::decode_html_entities(s).into_owned(),
            ENCODING_HEX_UTF8 => {
                // by bytes: a multi-byte character would split a string slice
                let bytes = s
                    .as_bytes()
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(crate::parser::hex_byte)
                    .collect::<Option<Vec<u8>>>()
                    .ok_or_else(|| "invalid hex".to_string())?;
                String::from_utf8_lossy(&bytes).into_owned()
            }
            ENCODING_BASE64_UTF8 | ENCODING_BASE64URL_UTF8 => {
                let trimmed = s.trim_end_matches('=');
                let engine = if *kind == ENCODING_BASE64_UTF8 {
                    base64::engine::general_purpose::STANDARD_NO_PAD
                } else {
                    base64::engine::general_purpose::URL_SAFE_NO_PAD
                };
                let bytes = engine.decode(trimmed).map_err(|e| e.to_string())?;
                String::from_utf8_lossy(&bytes).into_owned()
            }
            _ => return Err("unknown decode type".into()),
        },
        Conversion::Reverse => s.chars().rev().collect(),
        Conversion::RegexSub { pattern, repl } => {
            let re = compile(pattern).map_err(|e| e.to_string())?;
            re.replace_all(s, python_replacement(repl).as_str())
                .into_owned()
        }
        Conversion::DateDecode {
            phrase,
            timezone,
            offset,
        } => {
            let ts = decode_date(s, phrase, *timezone, *offset)?;
            ts.to_string()
        }
        Conversion::DateparserDecode => decode_date_auto(s)?.to_string(),
        Conversion::DateEncode { phrase, timezone } => {
            let ts: i64 = s
                .trim()
                .parse()
                .map_err(|_| format!("{s:?} was not an integer"))?;
            let fmt = python_strftime_to_jiff(phrase);
            let t = Timestamp::from_second(ts).map_err(|_| "bad timestamp")?;
            let tz = if *timezone == 1 { TimeZone::system() } else { TimeZone::UTC };
            strtime::format(fmt.as_str(), &jiff::ZonedDateTime::new(t, tz)).map_err(|e| e.to_string())?
        }
        Conversion::IntegerAddition(delta) => {
            let v: i64 = s
                .trim()
                .parse()
                .map_err(|_| format!("{s:?} was not an integer"))?;
            (v + delta).to_string()
        }
        Conversion::HashFunction(name) => {
            use sha2::Digest;
            let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
            match name.as_str() {
                "md5" => hex(&md5::Md5::digest(s.as_bytes())),
                "sha1" => hex(&sha1::Sha1::digest(s.as_bytes())),
                "sha256" => hex(&sha2::Sha256::digest(s.as_bytes())),
                "sha512" => hex(&sha2::Sha512::digest(s.as_bytes())),
                other => return Err(format!("unknown hash function {other:?}")),
            }
        }
    })
}

fn now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn unescape_unicode(s: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            match chars[i + 1] {
                'u' if i + 5 < chars.len() => {
                    let hex: String = chars[i + 2..i + 6].iter().collect();
                    if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        out.push(c);
                        i += 6;
                        continue;
                    }
                }
                'n' => {
                    out.push('\n');
                    i += 2;
                    continue;
                }
                't' => {
                    out.push('\t');
                    i += 2;
                    continue;
                }
                '\\' => {
                    out.push('\\');
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Python `strptime`/`strftime` directives to jiff's. `%f` is the main
/// difference: Python's is microseconds, jiff's `%.f` includes the dot.
pub fn python_strftime_to_jiff(phrase: &str) -> String {
    phrase.replace(".%f", "%.f").replace("%f", "%6f")
}

/// A parsed date and time without an offset; a date alone is midnight.
fn civil_datetime(fmt: &str, text: &str) -> std::result::Result<civil::DateTime, jiff::Error> {
    let tm = strtime::parse(fmt, text)?;
    tm.to_datetime().or_else(|_| tm.to_date().map(|d| d.to_datetime(civil::Time::midnight())))
}

/// A parsed instant, when the text carries an offset.
fn instant(fmt: &str, text: &str) -> Option<i64> {
    strtime::parse(fmt, text).and_then(|tm| tm.to_timestamp()).ok().map(|t| t.as_second())
}

fn utc_seconds(dt: civil::DateTime) -> std::result::Result<i64, String> {
    TimeZone::UTC.to_timestamp(dt).map(|t| t.as_second()).map_err(|e| e.to_string())
}

fn decode_date(
    s: &str,
    phrase: &str,
    timezone: u8,
    offset: i64,
) -> std::result::Result<i64, String> {
    let fmt = python_strftime_to_jiff(phrase);
    let text = s.trim();
    // Python accepts "+05:00" for %z as well as "+0500".
    let has_tz = fmt.contains("%z") || fmt.contains("%Z") || fmt.contains("%:z");
    if has_tz
        && let Some(ts) = instant(&fmt, text).or_else(|| instant(&fmt, &fix_colon_offset(text)))
    {
        return Ok(ts);
    }
    let dt = civil_datetime(&fmt, text).map_err(|e| format!("{text:?} did not match {phrase:?}: {e}"))?;
    let utc = utc_seconds(dt)?;
    Ok(match timezone {
        // local time; a time that is skipped or repeated by a clock change
        // falls back to UTC
        1 => TimeZone::system()
            .to_ambiguous_timestamp(dt)
            .unambiguous()
            .map(|t| t.as_second())
            .unwrap_or(utc),
        2 => utc - offset,
        _ => utc,
    })
}

fn fix_colon_offset(text: &str) -> String {
    // "...-05:00" -> "...-0500"
    let bytes = text.as_bytes();
    if bytes.len() >= 6
        && bytes[bytes.len() - 3] == b':'
        && (bytes[bytes.len() - 6] == b'+' || bytes[bytes.len() - 6] == b'-')
    {
        let mut s = text.to_string();
        s.remove(text.len() - 3);
        s
    } else {
        text.to_string()
    }
}

fn decode_date_auto(s: &str) -> std::result::Result<i64, String> {
    let t = s.trim();
    if let Ok(ts) = t.parse::<Timestamp>() {
        return Ok(ts.as_second());
    }
    if let Ok(z) = jiff::fmt::rfc2822::parse(t) {
        return Ok(z.timestamp().as_second());
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%Y-%m-%d %H:%M:%S%.f%z",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d",
        "%d/%m/%Y %H:%M",
        "%d/%m/%Y",
    ] {
        if let Some(ts) = instant(fmt, &fix_colon_offset(t)) {
            return Ok(ts);
        }
        if let Ok(dt) = civil_datetime(fmt, t) {
            return utc_seconds(dt);
        }
    }
    if let Ok(n) = t.parse::<i64>() {
        return Ok(n);
    }
    Err(format!("could not parse date {t:?}"))
}

// Splitter, sorter, slicer, joiner, tag filter

#[derive(Clone, Debug)]
pub struct StringSplitter {
    pub separator: String,
    pub max_splits: Option<usize>,
}

impl StringSplitter {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_STRING_SPLITTER, "string splitter")?;
        Ok(Self {
            separator: hydrus::string(hydrus::field(&o.info, 0, "separator")?, "separator")?,
            max_splits: hydrus::field(&o.info, 1, "max splits")?
                .as_u64()
                .map(|n| n as usize),
        })
    }

    pub fn split(&self, text: &str) -> Vec<String> {
        let sep = unescape_unicode(&self.separator);
        if sep.is_empty() {
            return vec![text.to_string()];
        }
        match self.max_splits {
            None => text.split(sep.as_str()).map(str::to_string).collect(),
            Some(n) => text
                .splitn(n + 1, sep.as_str())
                .map(str::to_string)
                .collect(),
        }
    }
}

pub const SORT_HUMAN: u64 = 0;
pub const SORT_LEXICOGRAPHIC: u64 = 1;
pub const SORT_REVERSE: u64 = 2;

#[derive(Clone, Debug)]
pub struct StringSorter {
    pub sort_type: u64,
    pub asc: bool,
    pub regex: Option<String>,
}

impl StringSorter {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_STRING_SORTER, "string sorter")?;
        Ok(Self {
            sort_type: hydrus::num(hydrus::field(&o.info, 0, "sort type")?, "sort type")?,
            asc: hydrus::boolean(hydrus::field(&o.info, 1, "asc")?, "asc")?,
            regex: hydrus::opt_string(hydrus::field(&o.info, 2, "regex")?),
        })
    }

    pub fn sort(&self, texts: &[String]) -> Vec<String> {
        let mut list = texts.to_vec();
        if self.sort_type == SORT_REVERSE {
            list.reverse();
            return list;
        }
        let re = self.regex.as_deref().and_then(|r| compile(r).ok());
        let extract = |s: &str| -> String {
            match &re {
                Some(r) => r
                    .find(s)
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_default(),
                None => s.to_string(),
            }
        };
        let (mut valid, mut invalid): (Vec<String>, Vec<String>) = list
            .into_iter()
            .partition(|s| re.is_none() || !extract(s).is_empty());
        let human = self.sort_type == SORT_HUMAN;
        let cmp = |a: &String, b: &String| {
            if human {
                human_cmp(&extract(a), &extract(b))
            } else {
                extract(a).cmp(&extract(b))
            }
        };
        valid.sort_by(cmp);
        invalid.sort_by(|a, b| if human { human_cmp(a, b) } else { a.cmp(b) });
        if !self.asc {
            valid.reverse();
            invalid.reverse();
        }
        valid.extend(invalid);
        valid
    }
}

/// Hydrus's human sort: digit runs compare numerically, the rest
/// case-insensitively.
pub fn human_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let ka = human_key(a);
    let kb = human_key(b);
    ka.cmp(&kb)
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Chunk {
    Num(u128),
    Text(String),
}

fn human_key(s: &str) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut digits = false;
    for c in s.chars() {
        if c.is_ascii_digit() != digits && !buf.is_empty() {
            out.push(if digits {
                Chunk::Num(buf.parse().unwrap_or(0))
            } else {
                Chunk::Text(buf.to_lowercase())
            });
            buf.clear();
        }
        digits = c.is_ascii_digit();
        buf.push(c);
    }
    if !buf.is_empty() {
        out.push(if digits {
            Chunk::Num(buf.parse().unwrap_or(0))
        } else {
            Chunk::Text(buf.to_lowercase())
        });
    }
    out
}

#[derive(Clone, Debug)]
pub struct StringSlicer {
    pub start: Option<i64>,
    pub end: Option<i64>,
}

impl StringSlicer {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_STRING_SLICER, "string slicer")?;
        Ok(Self {
            start: hydrus::opt_int(hydrus::field(&o.info, 0, "start")?),
            end: hydrus::opt_int(hydrus::field(&o.info, 1, "end")?),
        })
    }

    pub fn slice(&self, texts: &[String]) -> Vec<String> {
        let len = texts.len() as i64;
        let norm = |i: i64| -> usize { (if i < 0 { len + i } else { i }).clamp(0, len) as usize };
        let start = self.start.map(norm).unwrap_or(0);
        let end = self.end.map(norm).unwrap_or(len as usize);
        if start >= end {
            return Vec::new();
        }
        texts[start..end].to_vec()
    }
}

#[derive(Clone, Debug)]
pub struct StringJoiner {
    pub joiner: String,
    pub tuple_size: Option<usize>,
}

impl StringJoiner {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_STRING_JOINER, "string joiner")?;
        Ok(Self {
            joiner: hydrus::string(hydrus::field(&o.info, 0, "joiner")?, "joiner")?,
            tuple_size: hydrus::field(&o.info, 1, "tuple size")?
                .as_u64()
                .map(|n| n as usize),
        })
    }

    pub fn join(&self, texts: &[String]) -> Vec<String> {
        let joiner = unescape_unicode(&self.joiner);
        match self.tuple_size {
            None | Some(0) => vec![texts.join(&joiner)],
            Some(n) => texts.chunks(n).map(|c| c.join(&joiner)).collect(),
        }
    }
}

/// A tag filter reduced to what downloaders use: namespace or tag rules with
/// whitelist (1) or blacklist (0) actions, plus the "everything" slice.
#[derive(Clone, Debug, Default)]
pub struct StringTagFilter {
    pub rules: Vec<(String, u8)>,
}

impl StringTagFilter {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_STRING_TAG_FILTER, "string tag filter")?;
        let filter = HObj::from_value(hydrus::field(&o.info, 0, "tag filter")?)?;
        let mut rules = Vec::new();
        if let Some(items) = filter.info.as_array() {
            for item in items {
                if let Some(pair) = item.as_array()
                    && pair.len() == 2
                {
                    rules.push((
                        pair[0].as_str().unwrap_or_default().to_string(),
                        pair[1].as_u64().unwrap_or(0) as u8,
                    ));
                }
            }
        }
        Ok(Self { rules })
    }

    fn allowed(&self, tag: &str) -> bool {
        let (ns, _sub) = match tag.split_once(':') {
            Some((n, s)) => (format!("{n}:"), s),
            None => (String::new(), tag),
        };
        let rule = |slice: &str| self.rules.iter().find(|(s, _)| s == slice).map(|(_, a)| *a);
        if let Some(a) = rule(tag) {
            return a == 1;
        }
        if let Some(a) = rule(&ns) {
            return a == 1;
        }
        if let Some(a) = rule(if ns.is_empty() { "" } else { ":" }) {
            return a == 1;
        }
        true
    }

    pub fn convert_and_filter(&self, texts: &[String]) -> Vec<String> {
        let mut out: Vec<String> = texts
            .iter()
            .filter_map(|t| hyrust_core::Tag::parse(t).ok().map(|t| t.to_string()))
            .filter(|t| self.allowed(t))
            .collect();
        out.sort_by(|a, b| human_cmp(a, b));
        out.dedup();
        out
    }
}

// Processor

#[derive(Clone, Debug)]
pub enum Step {
    Converter(StringConverter),
    Match(StringMatch),
    Splitter(StringSplitter),
    Sorter(StringSorter),
    Slicer(StringSlicer),
    Joiner(StringJoiner),
    TagFilter(StringTagFilter),
    Processor(StringProcessor),
}

#[derive(Clone, Debug, Default)]
pub struct StringProcessor {
    pub steps: Vec<Step>,
}

impl StringProcessor {
    pub fn from_hydrus(o: &HObj) -> Result<Self> {
        o.expect(hydrus::T_STRING_PROCESSOR, "string processor")?;
        let list = HObj::from_value(&o.info)?;
        let mut steps = Vec::new();
        for entry in list.list_entries()? {
            let ListEntry::Object(s) = entry else {
                continue;
            };
            steps.push(match s.type_id {
                hydrus::T_STRING_CONVERTER => Step::Converter(StringConverter::from_hydrus(&s)?),
                hydrus::T_STRING_MATCH => Step::Match(StringMatch::from_hydrus(&s)?),
                hydrus::T_STRING_SPLITTER => Step::Splitter(StringSplitter::from_hydrus(&s)?),
                hydrus::T_STRING_SORTER => Step::Sorter(StringSorter::from_hydrus(&s)?),
                hydrus::T_STRING_SLICER => Step::Slicer(StringSlicer::from_hydrus(&s)?),
                hydrus::T_STRING_JOINER => Step::Joiner(StringJoiner::from_hydrus(&s)?),
                hydrus::T_STRING_TAG_FILTER => Step::TagFilter(StringTagFilter::from_hydrus(&s)?),
                hydrus::T_STRING_PROCESSOR => Step::Processor(StringProcessor::from_hydrus(&s)?),
                other => {
                    return Err(hydrus::bad(format!(
                        "unknown string processing step type {other}"
                    )));
                }
            });
        }
        Ok(Self { steps })
    }

    pub fn process(&self, input: &[String]) -> Vec<String> {
        let mut current: Vec<String> = input.to_vec();
        for step in &self.steps {
            current = match step {
                Step::Sorter(s) => s.sort(&current),
                Step::Slicer(s) => s.slice(&current),
                Step::TagFilter(f) => f.convert_and_filter(&current),
                Step::Joiner(j) => j.join(&current),
                Step::Processor(p) => p.process(&current),
                Step::Converter(c) => current.iter().filter_map(|s| c.convert(s).ok()).collect(),
                Step::Match(m) => current.into_iter().filter(|s| m.matches(s)).collect(),
                Step::Splitter(sp) => current.iter().flat_map(|s| sp.split(s)).collect(),
            };
        }
        current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: serde_json::Value) -> HObj {
        HObj::from_value(&v).unwrap()
    }

    #[test]
    fn matches_fixed_flexible_regex() {
        let m = StringMatch::from_hydrus(&obj(serde_json::json!([
            51,
            1,
            [0, "posts", null, null, "posts"]
        ])))
        .unwrap();
        assert!(m.matches("posts") && !m.matches("post"));
        let n =
            StringMatch::from_hydrus(&obj(serde_json::json!([51, 1, [1, 2, null, null, "123"]])))
                .unwrap();
        assert!(n.matches("4117611") && !n.matches("4117611.json"));
        let r = StringMatch::from_hydrus(&obj(serde_json::json!([
            51,
            1,
            [2, "^\\d+\\.json", null, null, "1.json"]
        ])))
        .unwrap();
        assert!(r.matches("4117611.json") && !r.matches("x.json"));
        let any =
            StringMatch::from_hydrus(&obj(serde_json::json!([51, 1, [3, "", 2, 4, ""]]))).unwrap();
        assert!(any.matches("abc") && !any.matches("a") && !any.matches("abcde"));
    }

    #[test]
    fn converts_like_hydrus() {
        let c = StringConverter::from_hydrus(&obj(serde_json::json!([
            55,
            2,
            [[[9, ["(https://e...\\.net/posts/\\d+)", "\\1.json"]]], "x"]
        ])))
        .unwrap();
        assert_eq!(
            c.convert("https://e926.net/posts/123").unwrap(),
            "https://e926.net/posts/123.json"
        );
        let c = StringConverter::from_hydrus(&obj(serde_json::json!([
            55,
            2,
            [[[2, "https://e621.net/posts/"], [3, "?x"], [11, 5]], "x"]
        ])))
        .unwrap();
        assert!(c.convert("7").is_err(), "integer addition on a url fails");
        let c = StringConverter::from_hydrus(&obj(serde_json::json!([
            55,
            2,
            [[[11, 5], [2, "https://e621.net/posts/"]], "x"]
        ])))
        .unwrap();
        assert_eq!(c.convert("7").unwrap(), "https://e621.net/posts/12");
        let c = StringConverter::from_hydrus(&obj(serde_json::json!([
            55,
            2,
            [[[6, 3], [8, null], [4, 0]], "x"]
        ])))
        .unwrap();
        assert_eq!(c.convert("abc def").unwrap(), "cba");
        let c = StringConverter::from_hydrus(&obj(serde_json::json!([55, 2, [[[4, 0]], "x"]])))
            .unwrap();
        assert_eq!(c.convert("a b/c").unwrap(), "a%20b%2Fc");
        let c =
            StringConverter::from_hydrus(&obj(serde_json::json!([55, 2, [[[13, "md5"]], "x"]])))
                .unwrap();
        assert_eq!(
            c.convert("abc").unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
    }

    #[test]
    fn decodes_dates() {
        let c = StringConverter::from_hydrus(&obj(serde_json::json!([
            55,
            2,
            [[[10, ["%Y-%m-%dT%H:%M:%S.%f%z", 0, 0]]], "x"]
        ])))
        .unwrap();
        assert_eq!(
            c.convert("2024-01-02T03:04:05.123-04:00").unwrap(),
            "1704179045"
        );
        let c = StringConverter::from_hydrus(&obj(serde_json::json!([
            55,
            2,
            [[[10, ["%Y-%m-%d", 0, 0]]], "x"]
        ])))
        .unwrap();
        assert_eq!(c.convert("2024-01-02").unwrap(), "1704153600");
        let c = StringConverter::from_hydrus(&obj(serde_json::json!([55, 2, [[[14, null]], "x"]])))
            .unwrap();
        assert_eq!(
            c.convert("2024-01-02T03:04:05.123-04:00").unwrap(),
            "1704179045"
        );
        assert_eq!(c.convert("2024-01-02 03:04:05").unwrap(), "1704164645");
    }

    /// Written against the chrono implementation before the move to jiff,
    /// so the swap keeps every behaviour these pin down.
    #[test]
    fn date_conversions_keep_their_behaviour() {
        let decode = |phrase: &str, tz: u8, offset: i64, text: &str| {
            StringConverter::from_hydrus(&obj(serde_json::json!([55, 2, [[[10, [phrase, tz, offset]]], "x"]])))
                .unwrap()
                .convert(text)
        };
        let auto = |text: &str| {
            StringConverter::from_hydrus(&obj(serde_json::json!([55, 2, [[[14, null]], "x"]])))
                .unwrap()
                .convert(text)
        };
        let encode = |phrase: &str, text: &str| {
            StringConverter::from_hydrus(&obj(serde_json::json!([55, 2, [[[12, [phrase, 0]]], "x"]])))
                .unwrap()
                .convert(text)
        };
        // offsets with and without a colon, microseconds with and without the dot
        assert_eq!(decode("%Y-%m-%d %H:%M:%S%z", 0, 0, "2024-01-02 03:04:05+0530").unwrap(), "1704144845");
        assert_eq!(decode("%Y-%m-%d %H:%M:%S%z", 0, 0, "2024-01-02 03:04:05+05:30").unwrap(), "1704144845");
        assert_eq!(decode("%Y-%m-%d %H:%M:%S.%f", 0, 0, "2024-01-02 03:04:05.123456").unwrap(), "1704164645");
        assert_eq!(decode("%Y%m%d%H%M%S%f", 0, 0, "20240102030405123456").unwrap(), "1704164645");
        // names of months and days, 12-hour clock
        assert_eq!(decode("%b %d, %Y %I:%M %p", 0, 0, "Jan 02, 2024 03:04 PM").unwrap(), "1704207840");
        assert_eq!(decode("%A, %d %B %Y", 0, 0, "Tuesday, 02 January 2024").unwrap(), "1704153600");
        // timezone 2: a fixed offset in seconds, subtracted
        assert_eq!(decode("%Y-%m-%d %H:%M", 2, 3600, "2024-01-02 03:04").unwrap(), "1704161040");
        // trailing text is a mismatch, not ignored
        assert!(decode("%Y-%m-%d", 0, 0, "2024-01-02 junk").is_err());
        assert!(decode("%Y-%m-%d", 0, 0, "not a date").is_err());
        // the automatic parser
        assert_eq!(auto("2024-01-02T03:04:05Z").unwrap(), "1704164645");
        assert_eq!(auto("Tue, 02 Jan 2024 03:04:05 +0000").unwrap(), "1704164645");
        assert_eq!(auto("2024-01-02 03:04:05.5+05:30").unwrap(), "1704144845");
        assert_eq!(auto("2024-01-02 03:04").unwrap(), "1704164640");
        assert_eq!(auto("02/01/2024").unwrap(), "1704153600");
        assert_eq!(auto("1704164645").unwrap(), "1704164645");
        assert!(auto("yesterday-ish").is_err());
        // encoding a timestamp, in UTC
        assert_eq!(encode("%Y-%m-%d %H:%M:%S", "1704164645").unwrap(), "2024-01-02 03:04:05");
        assert_eq!(encode("%d %b %Y", "1704164645").unwrap(), "02 Jan 2024");
        assert_eq!(encode("%Y-%m-%dT%H:%M:%S%z", "1704164645").unwrap(), "2024-01-02T03:04:05+0000");
        assert!(encode("%Y", "soon").is_err());
    }

    #[test]
    fn processor_chains_steps() {
        let p = StringProcessor::from_hydrus(&obj(serde_json::json!([
            84,
            1,
            [
                26,
                3,
                [
                    [2, [83, 2, [",", null]]],
                    [2, [51, 1, [3, "", 1, null, ""]]],
                    [2, [99, 1, [0, true, null]]],
                    [2, [100, 1, [0, 2]]]
                ]
            ]
        ])))
        .unwrap();
        assert_eq!(
            p.process(&["b10,a2,,c1".to_string()]),
            vec!["a2".to_string(), "b10".to_string()]
        );
        let j = StringProcessor::from_hydrus(&obj(serde_json::json!([
            84,
            1,
            [26, 3, [[2, [125, 2, ["-", null]]]]]
        ])))
        .unwrap();
        assert_eq!(
            j.process(&["a".into(), "b".into()]),
            vec!["a-b".to_string()]
        );
    }

    #[test]
    fn human_sort_orders_numbers() {
        let mut v = vec!["img10".to_string(), "img2".to_string(), "Img1".to_string()];
        v.sort_by(|a, b| human_cmp(a, b));
        assert_eq!(v, vec!["Img1", "img2", "img10"]);
    }

    #[test]
    fn python_replacements_translate() {
        assert_eq!(python_replacement("\\1.json"), "${1}.json");
        assert_eq!(python_replacement("\\g<name>-x"), "${name}-x");
        assert_eq!(python_replacement("$5"), "$$5");
    }
}
