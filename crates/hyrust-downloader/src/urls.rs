//! URL helpers mirroring Hydrus's `ClientNetworkingFunctions`: the split into
//! scheme, netloc, path, query and fragment, path and query conversions, and
//! the idempotent percent-encoding Hydrus applies before matching.

use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};

use crate::{DownloaderError, Result};

/// RFC 3986 characters Hydrus leaves alone inside a query parameter.
const PARAM_EXCEPTION_CHARS: &str = "!$&'()*+,;=@:/?";
/// Characters Hydrus leaves alone inside a path component.
const PATH_EXCEPTION_CHARS: &str = "!$&'()*+,;=@:";

/// Python's `urllib.parse.quote` with `safe=''` encodes everything except
/// unreserved characters.
const QUOTE_ALL: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'$')
    .add(b'%')
    .add(b'&')
    .add(b'\'')
    .add(b'(')
    .add(b')')
    .add(b'*')
    .add(b'+')
    .add(b',')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}')
    .add(b'!');

/// `urllib.parse.quote(s, safe=safe)`: unreserved characters and `safe` pass.
pub fn quote(s: &str, safe: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in utf8_percent_encode(s, QUOTE_ALL) {
        out.push_str(ch);
    }
    if safe.is_empty() {
        return out;
    }
    // Undo the encoding of the safe characters.
    let mut result = out;
    for c in safe.chars() {
        let enc = format!("%{:02X}", c as u32);
        if result.contains(&enc) {
            result = result.replace(&enc, &c.to_string());
        }
    }
    result
}

/// `urllib.parse.unquote`.
pub fn unquote(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}

/// Hydrus's `ensure_component_is_encoded`: encode what is not yet encoded,
/// never double-encode an existing `%XX`.
pub fn ensure_component_is_encoded(mixed: &str, safe: &str) -> String {
    let parts: Vec<&str> = mixed.split('%').collect();
    let mut out = String::with_capacity(mixed.len() + 8);
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push('%');
            let hex2 = part.len() >= 2 && part.as_bytes()[..2].iter().all(u8::is_ascii_hexdigit);
            if !hex2 {
                out.push_str("25");
            }
        }
        out.push_str(&quote(part, safe));
    }
    out
}

pub fn ensure_param_component_is_encoded(s: &str) -> String {
    ensure_component_is_encoded(s, PARAM_EXCEPTION_CHARS)
}

pub fn ensure_path_component_is_encoded(s: &str) -> String {
    ensure_component_is_encoded(s, PATH_EXCEPTION_CHARS)
}

/// The pieces `urllib.parse.urlparse` yields (params are ignored).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
    pub query: String,
    pub fragment: String,
}

impl Parsed {
    pub fn unparse(&self) -> String {
        let mut s = String::new();
        if !self.scheme.is_empty() {
            s.push_str(&self.scheme);
            s.push(':');
        }
        if !self.netloc.is_empty() || self.scheme == "file" {
            s.push_str("//");
            s.push_str(&self.netloc);
        }
        if !self.path.is_empty() && !self.path.starts_with('/') && !self.netloc.is_empty() {
            s.push('/');
        }
        s.push_str(&self.path);
        if !self.query.is_empty() {
            s.push('?');
            s.push_str(&self.query);
        }
        if !self.fragment.is_empty() {
            s.push('#');
            s.push_str(&self.fragment);
        }
        s
    }
}

/// Split a URL the way `urllib.parse.urlparse` does. No validation beyond
/// finding a scheme.
pub fn parse_url(url: &str) -> Result<Parsed> {
    let url = url.trim();
    let (scheme, rest) = match url.find("://") {
        Some(i)
            if url[..i]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
                && i > 0 =>
        {
            (url[..i].to_ascii_lowercase(), &url[i + 3..])
        }
        _ => return Err(DownloaderError::Url(format!("no scheme in {url:?}"))),
    };
    let (rest, fragment) = match rest.find('#') {
        Some(i) => (&rest[..i], rest[i + 1..].to_string()),
        None => (rest, String::new()),
    };
    let (rest, query) = match rest.find('?') {
        Some(i) => (&rest[..i], rest[i + 1..].to_string()),
        None => (rest, String::new()),
    };
    let (netloc, path) = match rest.find('/') {
        Some(i) => (rest[..i].to_string(), rest[i..].to_string()),
        None => (rest.to_string(), String::new()),
    };
    Ok(Parsed {
        scheme,
        netloc,
        path,
        query,
        fragment,
    })
}

pub fn looks_like_full_url(text: &str) -> bool {
    let t = text.trim();
    match parse_url(t) {
        Ok(p) => !p.netloc.is_empty() && (p.scheme == "http" || p.scheme == "https"),
        Err(_) => false,
    }
}

/// The host part, lower-cased.
pub fn domain_of(url: &str) -> Result<String> {
    let p = parse_url(url)?;
    if p.netloc.is_empty() {
        return Err(DownloaderError::Url(format!("no host in {url:?}")));
    }
    Ok(p.netloc.to_ascii_lowercase())
}

/// `/a/b/c` -> `["a", "b", "c"]`; one leading slash is dropped.
pub fn path_components(path: &str) -> Vec<String> {
    let p = path.strip_prefix('/').unwrap_or(path);
    p.split('/').map(str::to_string).collect()
}

/// A parsed query string: named parameters, bare single values, and the
/// original order (`None` marks a single value's slot).
#[derive(Clone, Debug, Default)]
pub struct Query {
    pub dict: Vec<(String, String)>,
    pub singles: Vec<String>,
    pub order: Vec<Option<String>>,
}

impl Query {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.dict
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn set(&mut self, name: &str, value: String) {
        if let Some(slot) = self.dict.iter_mut().find(|(k, _)| k == name) {
            slot.1 = value;
        } else {
            self.dict.push((name.to_string(), value));
            self.order.push(Some(name.to_string()));
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.dict.retain(|(k, _)| k != name);
    }
}

pub fn parse_query(text: &str) -> Query {
    let mut q = Query::default();
    for pair in text.split('&') {
        match pair.split_once('=') {
            Some((k, v)) => {
                q.order.push(Some(k.to_string()));
                if let Some(slot) = q.dict.iter_mut().find(|(kk, _)| kk == k) {
                    slot.1 = v.to_string();
                } else {
                    q.dict.push((k.to_string(), v.to_string()));
                }
            }
            None => {
                if pair.is_empty() {
                    continue;
                }
                q.singles.push(pair.to_string());
                q.order.push(None);
            }
        }
    }
    q
}

/// Rebuild a query string. With `order` None the names are alphabetised and
/// single values follow, as Hydrus does when it alphabetises parameters.
pub fn build_query(
    dict: &[(String, String)],
    singles: &[String],
    order: Option<&[Option<String>]>,
) -> String {
    let owned_order: Vec<Option<String>>;
    let order: &[Option<String>] = match order {
        Some(o) => o,
        None => {
            let mut names: Vec<Option<String>> =
                dict.iter().map(|(k, _)| Some(k.clone())).collect();
            names.sort();
            let mut s = singles.to_vec();
            s.sort();
            names.extend(s.iter().map(|_| None));
            owned_order = names;
            &owned_order
        }
    };
    let mut sorted_singles = singles.to_vec();
    let singles_in_order: Vec<&String> =
        if order.iter().filter(|o| o.is_none()).count() == singles.len() {
            singles.iter().collect()
        } else {
            sorted_singles.sort();
            sorted_singles.iter().collect()
        };
    let mut single_i = 0;
    let mut params = Vec::new();
    for key in order {
        match key {
            None => {
                if let Some(s) = singles_in_order.get(single_i) {
                    params.push((*s).clone());
                    single_i += 1;
                }
            }
            Some(k) => {
                if let Some((_, v)) = dict.iter().find(|(kk, _)| kk == k)
                    && !params
                        .iter()
                        .any(|p: &String| p.starts_with(&format!("{k}=")))
                {
                    params.push(format!("{k}={v}"));
                }
            }
        }
    }
    params.join("&")
}

/// Hydrus's `EnsureURLIsEncoded`: percent-encode each path component and
/// query part without double-encoding, dropping the fragment if asked.
pub fn ensure_url_is_encoded(url: &str, keep_fragment: bool) -> String {
    if !looks_like_full_url(url) {
        return url.to_string();
    }
    let Ok(mut p) = parse_url(url) else {
        return url.to_string();
    };
    let comps: Vec<String> = path_components(&p.path)
        .iter()
        .map(|c| ensure_path_component_is_encoded(c))
        .collect();
    p.path = format!("/{}", comps.join("/"));
    let q = parse_query(&p.query);
    let dict: Vec<(String, String)> = q
        .dict
        .iter()
        .map(|(k, v)| {
            (
                ensure_param_component_is_encoded(k),
                ensure_param_component_is_encoded(v),
            )
        })
        .collect();
    let singles: Vec<String> = q
        .singles
        .iter()
        .map(|s| ensure_param_component_is_encoded(s))
        .collect();
    let order: Vec<Option<String>> = q
        .order
        .iter()
        .map(|o| o.as_ref().map(|k| ensure_param_component_is_encoded(k)))
        .collect();
    p.query = build_query(&dict, &singles, Some(&order));
    if !keep_fragment {
        p.fragment.clear();
    }
    p.unparse()
}

/// `urllib.parse.urljoin` for the cases parsers hit: absolute URLs pass
/// through, otherwise resolve against the base.
pub fn urljoin(base: &str, link: &str) -> String {
    if looks_like_full_url(link) {
        return link.to_string();
    }
    match url::Url::parse(base).and_then(|b| b.join(link)) {
        Ok(u) => u.to_string(),
        Err(_) => link.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_unparses() {
        let p = parse_url("https://e926.net/posts/123?tags=a+b&page=2#frag").unwrap();
        assert_eq!(p.scheme, "https");
        assert_eq!(p.netloc, "e926.net");
        assert_eq!(p.path, "/posts/123");
        assert_eq!(p.query, "tags=a+b&page=2");
        assert_eq!(p.fragment, "frag");
        assert_eq!(
            p.unparse(),
            "https://e926.net/posts/123?tags=a+b&page=2#frag"
        );
        assert!(parse_url("not a url").is_err());
        assert_eq!(path_components("/posts/123"), vec!["posts", "123"]);
    }

    #[test]
    fn query_round_trip_and_alphabetise() {
        let q = parse_query("tags=x&page=1&bare");
        assert_eq!(q.get("page"), Some("1"));
        assert_eq!(q.singles, vec!["bare"]);
        assert_eq!(
            build_query(&q.dict, &q.singles, Some(&q.order)),
            "tags=x&page=1&bare"
        );
        assert_eq!(build_query(&q.dict, &q.singles, None), "page=1&tags=x&bare");
    }

    #[test]
    fn encoding_is_idempotent() {
        assert_eq!(
            ensure_path_component_is_encoded("kogenta (onmyou)"),
            "kogenta%20(onmyou)"
        );
        assert_eq!(
            ensure_path_component_is_encoded("kogenta%20(onmyou)"),
            "kogenta%20(onmyou)"
        );
        assert_eq!(ensure_param_component_is_encoded("100%"), "100%25");
        assert_eq!(ensure_component_is_encoded("6+girls", ""), "6%2Bgirls");
        assert_eq!(
            ensure_url_is_encoded(
                "https://e926.net/posts?tags=kogenta_(onmyou taisenki)&page=1",
                true
            ),
            "https://e926.net/posts?tags=kogenta_(onmyou%20taisenki)&page=1"
        );
        assert_eq!(
            ensure_url_is_encoded("https://x.net/a#f", false),
            "https://x.net/a"
        );
    }

    #[test]
    fn joins_relative_links() {
        assert_eq!(
            urljoin("https://e926.net/posts?page=1", "/posts/5"),
            "https://e926.net/posts/5"
        );
        assert_eq!(
            urljoin("https://e926.net/posts", "https://other/x"),
            "https://other/x"
        );
    }
}
