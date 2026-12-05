//! Built-in definitions for rule34.xxx, against its Gelbooru-style "dapi"
//! JSON API. The API refuses anonymous calls ("Missing authentication"):
//! an account's `api_key` and `user_id` (from the account options page) go
//! in the network settings as query parameters for `api.rule34.xxx`, and
//! the fetcher appends them to every request there.
//!
//! Shapes used (`index.php?page=dapi&s=post&q=index&json=1`):
//! - `&tags=...&limit=100&pid=N`: a list of posts, `pid` the page (0-based)
//!   of `limit` posts.
//! - `&id=N`: one post as a one-element list.
//!
//! Post fields: `id`, `file_url`, `hash` (md5), `tags` (space separated),
//! `rating` (`s`/`q`/`e` or the word), `source`, `change` (unix seconds).

use crate::engine::DownloaderSet;
use crate::gug::Gug;
use crate::parser::{
    ContentKind, ContentParser, Formula, FormulaKind, JSON_CONTENT_JSON, JsonFormula, JsonRule,
    PageParser, Subsidiary, URL_DESIRED, URL_SOURCE,
};
use crate::strings::{
    Conversion, MatchType, Step, StringConverter, StringMatch, StringProcessor, StringSplitter,
};
use crate::url_class::{
    DomainMask, GALLERY_INDEX_PARAMETER, Parameter, URL_TYPE_FILE, URL_TYPE_GALLERY,
    URL_TYPE_POST, UrlClass,
};

#[derive(Clone, Debug)]
pub struct Site {
    pub scheme: String,
    /// `rule34.xxx`
    pub host: String,
    /// `api.rule34.xxx`
    pub api_host: String,
}

impl Site {
    pub fn real() -> Self {
        Self {
            scheme: "https".into(),
            host: "rule34.xxx".into(),
            api_host: "api.rule34.xxx".into(),
        }
    }

    pub fn local(host_port: &str) -> Self {
        Self {
            scheme: "http".into(),
            host: host_port.into(),
            api_host: host_port.into(),
        }
    }

    fn api(&self) -> String {
        format!("{}://{}/index.php?page=dapi&s=post&q=index&json=1", self.scheme, self.api_host)
    }
}

fn key(what: &str) -> String {
    use sha2::Digest;
    let h = sha2::Sha256::digest(format!("hyrust builtin rule34 {what}").as_bytes());
    h.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

fn fixed(s: &str) -> StringMatch {
    StringMatch::fixed(s)
}

fn numeric() -> StringMatch {
    StringMatch {
        kind: MatchType::Flexible(crate::strings::FLEXIBLE_NUMERIC),
        ..Default::default()
    }
}

fn any() -> StringMatch {
    StringMatch::default()
}

fn converter(conversions: Vec<Conversion>) -> StringConverter {
    StringConverter {
        conversions,
        example: String::new(),
    }
}

fn param(name: &str, m: StringMatch, default: Option<&str>) -> Parameter {
    Parameter {
        name: name.into(),
        value_match: m,
        is_ephemeral: false,
        default_value: default.map(str::to_string),
        default_processor: StringProcessor::default(),
    }
}

fn url_class(site: &Site, host: &str, name: &str, url_type: u8, example: &str) -> UrlClass {
    UrlClass {
        key: key(name),
        name: format!("rule34.xxx {name}"),
        url_type,
        preferred_scheme: site.scheme.clone(),
        domain_mask: DomainMask::single(host),
        alphabetise_get_parameters: true,
        no_more_path_components_than_this: false,
        no_more_parameters_than_this: false,
        keep_extra_parameters_for_server: true,
        can_produce_multiple_files: false,
        should_be_associated_with_files: true,
        keep_fragment: false,
        path_components: Vec::new(),
        parameters: Vec::new(),
        has_single_value_parameters: false,
        single_value_parameters_match: any(),
        header_overrides: Vec::new(),
        api_lookup_converter: converter(Vec::new()),
        send_referral_url: 0,
        referral_url_converter: converter(Vec::new()),
        gallery_index_type: None,
        gallery_index_identifier: None,
        gallery_index_delta: 1,
        example_url: example.into(),
    }
}

fn keys(path: &[&str]) -> Vec<JsonRule> {
    path.iter().map(|k| JsonRule::DictKey(fixed(k))).collect()
}

/// Content parsers for one post object.
fn post_content_parsers(site: &Site) -> Vec<ContentParser> {
    let mut split = StringProcessor::default();
    split.steps.push(Step::Splitter(StringSplitter {
        separator: " ".into(),
        max_splits: None,
    }));
    let mut rating = StringProcessor::default();
    rating.steps.push(Step::Converter(converter(vec![
        Conversion::RegexSub { pattern: "^s(afe)?$".into(), repl: "safe".into() },
        Conversion::RegexSub { pattern: "^q(uestionable)?$".into(), repl: "questionable".into() },
        Conversion::RegexSub { pattern: "^e(xplicit)?$".into(), repl: "explicit".into() },
    ])));
    let mut post_url = StringProcessor::default();
    post_url.steps.push(Step::Converter(converter(vec![Conversion::PrependText(format!(
        "{}://{}/index.php?page=post&s=view&id=",
        site.scheme, site.host
    ))])));
    let mut changed = StringProcessor::default();
    changed.steps.push(Step::Converter(converter(vec![Conversion::DateparserDecode])));
    let mut source = StringProcessor::default();
    source.steps.push(Step::Match(StringMatch {
        kind: MatchType::Regex("^https?://".into()),
        ..Default::default()
    }));
    vec![
        ContentParser {
            name: "file url".into(),
            kind: ContentKind::Urls { url_type: URL_DESIRED, priority: 50 },
            formula: Formula::json(keys(&["file_url"])),
        },
        ContentParser {
            name: "md5".into(),
            kind: ContentKind::Hash { hash_type: "md5".into(), encoding: "hex".into() },
            formula: Formula::json(keys(&["hash"])),
        },
        ContentParser {
            name: "post url".into(),
            kind: ContentKind::Urls { url_type: URL_SOURCE, priority: 50 },
            formula: Formula::json(keys(&["id"])).with_processor(post_url),
        },
        ContentParser {
            name: "source".into(),
            kind: ContentKind::Urls { url_type: URL_SOURCE, priority: 40 },
            formula: Formula::json(keys(&["source"])).with_processor(source),
        },
        ContentParser {
            name: "tags".into(),
            kind: ContentKind::Tags { namespace: None },
            formula: Formula::json(keys(&["tags"])).with_processor(split),
        },
        ContentParser {
            name: "rating".into(),
            kind: ContentKind::Tags { namespace: Some("rating".into()) },
            formula: Formula::json(keys(&["rating"])).with_processor(rating),
        },
        ContentParser {
            name: "post id".into(),
            kind: ContentKind::Tags { namespace: Some("rule34 id".into()) },
            formula: Formula::json(keys(&["id"])),
        },
        ContentParser {
            name: "changed".into(),
            kind: ContentKind::Timestamp(0),
            formula: Formula::json(keys(&["change"])).with_processor(changed),
        },
    ]
}

/// The API answers a list for both the gallery and the single-post form.
fn api_parser(site: &Site) -> PageParser {
    PageParser {
        key: key("api parser"),
        name: "rule34.xxx api parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: vec![Subsidiary {
            formula: Formula {
                kind: FormulaKind::Json(JsonFormula {
                    rules: vec![JsonRule::AllItems],
                    content_to_fetch: JSON_CONTENT_JSON,
                }),
                name: "posts".into(),
                processor: StringProcessor::default(),
            },
            sort_by_source_time: false,
            parser: PageParser {
                key: key("post sub parser"),
                name: "post".into(),
                pre_converter: converter(Vec::new()),
                subsidiaries: Vec::new(),
                content_parsers: post_content_parsers(site),
                example_urls: Vec::new(),
            },
        }],
        content_parsers: Vec::new(),
        example_urls: vec![format!("{}&tags=rating%3Asafe&limit=100&pid=0", site.api())],
    }
}

pub fn rule34() -> DownloaderSet {
    rule34_at(&Site::real())
}

pub fn rule34_at(site: &Site) -> DownloaderSet {
    let mut set = DownloaderSet::default();
    let site_base = format!("{}://{}", site.scheme, site.host);
    let api = site.api();
    let scheme = "https?";

    // Post page -> API by id.
    let mut post = url_class(site, &site.host, "post page", URL_TYPE_POST, &format!("{site_base}/index.php?page=post&s=view&id=1234567"));
    post.path_components = vec![(fixed("index.php"), None)];
    post.parameters = vec![param("page", fixed("post"), None), param("s", fixed("view"), None), param("id", numeric(), None)];
    post.api_lookup_converter = converter(vec![Conversion::RegexSub {
        pattern: format!(r"^{scheme}://[^/]+/index\.php\?.*\bid=(\d+).*$"),
        repl: format!("{api}&id=\\1"),
    }]);
    let mut post_api = url_class(site, &site.api_host, "post api", URL_TYPE_POST, &format!("{api}&id=1234567"));
    post_api.path_components = vec![(fixed("index.php"), None)];
    post_api.parameters = vec![
        param("page", fixed("dapi"), None),
        param("s", fixed("post"), None),
        param("q", fixed("index"), None),
        param("json", fixed("1"), Some("1")),
        param("id", numeric(), None),
    ];
    post_api.should_be_associated_with_files = false;

    // Gallery page (pid counts posts, 42 per page) -> API (pid counts pages).
    let mut gallery = url_class(site, &site.host, "gallery page", URL_TYPE_GALLERY, &format!("{site_base}/index.php?page=post&s=list&tags=rating%3Asafe"));
    gallery.path_components = vec![(fixed("index.php"), None)];
    gallery.parameters = vec![param("page", fixed("post"), None), param("s", fixed("list"), None), param("tags", any(), None)];
    gallery.should_be_associated_with_files = false;
    gallery.api_lookup_converter = converter(vec![Conversion::RegexSub {
        pattern: format!(r"^{scheme}://[^/]+/index\.php\?.*\btags=([^&]*).*$"),
        repl: format!("{api}&tags=\\1&limit=100&pid=0"),
    }]);
    let mut gallery_api = url_class(site, &site.api_host, "gallery api", URL_TYPE_GALLERY, &format!("{api}&tags=rating%3Asafe&limit=100&pid=0"));
    gallery_api.path_components = vec![(fixed("index.php"), None)];
    gallery_api.parameters = vec![
        param("page", fixed("dapi"), None),
        param("s", fixed("post"), None),
        param("q", fixed("index"), None),
        param("json", fixed("1"), Some("1")),
        param("tags", any(), None),
        param("limit", numeric(), Some("100")),
        param("pid", numeric(), Some("0")),
    ];
    gallery_api.gallery_index_type = Some(GALLERY_INDEX_PARAMETER);
    gallery_api.gallery_index_identifier = Some(serde_json::Value::String("pid".into()));
    gallery_api.should_be_associated_with_files = false;

    // Files live on the image hosts (`*.rule34.xxx` such as `wimg`, `api-cdn`).
    let mut file = url_class(site, &site.host, "file", URL_TYPE_FILE, &format!("https://wimg.{}/images/1234/abcdef0123456789abcdef0123456789.png", site.host));
    file.domain_mask = DomainMask {
        raw_domains: vec![site.host.clone()],
        domain_regexes: Vec::new(),
        match_subdomains: true,
        keep_matched_subdomains: true,
    };
    file.path_components = vec![(fixed("images"), None), (any(), None), (any(), None)];

    let parser = api_parser(site);
    set.link(&post_api.key, &parser.key);
    set.link(&gallery_api.key, &parser.key);
    for c in [post, post_api, gallery, gallery_api, file] {
        set.add_url_class(c);
    }
    set.add_parser(parser);
    set.add_gug(Gug {
        key: key("tag search"),
        name: "rule34.xxx tag search".into(),
        url_template: format!("{api}&tags=%tags%&limit=100&pid=0"),
        replacement_phrase: "%tags%".into(),
        search_terms_separator: " ".into(),
        initial_search_text: "search tags".into(),
        example_search_text: "rating:safe".into(),
    });
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Plan;

    #[test]
    fn pages_look_up_the_api_and_galleries_page_by_pid() {
        let s = rule34();
        match s.plan("https://rule34.xxx/index.php?page=post&s=view&id=1234567").unwrap() {
            Plan::Parse { fetch_url, parser, .. } => {
                assert!(fetch_url.starts_with("https://api.rule34.xxx/index.php?") && fetch_url.contains("id=1234567") && fetch_url.contains("json=1"), "{fetch_url}");
                assert_eq!(parser.name, "rule34.xxx api parser");
            }
            other => panic!("{other:?}"),
        }
        match s.plan("https://rule34.xxx/index.php?page=post&s=list&tags=blue_sky&pid=42").unwrap() {
            Plan::Parse { fetch_url, class, .. } => {
                assert!(fetch_url.contains("tags=blue_sky") && fetch_url.contains("pid=0"), "{fetch_url}");
                assert!(class.is_gallery());
            }
            other => panic!("{other:?}"),
        }
        let gug = s.gug_by_name("rule34.xxx tag search").unwrap();
        let u = gug.generate("blue_sky rating:safe").unwrap();
        let api = s.url_class_for(&u).unwrap();
        assert!(api.is_gallery(), "{u}");
        let next = api.next_gallery_page(&u).unwrap();
        assert!(next.contains("pid=1"), "{next}");
        assert!(matches!(s.plan("https://wimg.rule34.xxx/images/1234/abcdef.png").unwrap(), Plan::File { .. }));
    }

    #[test]
    fn posts_parse_with_split_tags() {
        let s = rule34();
        let parser = s.parser_by_key(&key("api parser")).unwrap();
        let json = r#"[{"id":99,"file_url":"https://wimg.rule34.xxx/images/1/ab.png","hash":"0123456789abcdef0123456789abcdef","tags":"blue_sky tree  big_tag","rating":"s","source":"https://example.org/p/1","change":1700000000,"owner":"x","score":3}]"#;
        let posts = s.parse(parser, "https://api.rule34.xxx/index.php?page=dapi&s=post&q=index&json=1&id=99", json).unwrap();
        assert_eq!(posts.len(), 1);
        let p = &posts[0];
        assert_eq!(p.urls(&[URL_DESIRED], true), vec!["https://wimg.rule34.xxx/images/1/ab.png"]);
        assert_eq!(p.urls(&[URL_SOURCE], false), vec!["https://rule34.xxx/index.php?page=post&s=view&id=99", "https://example.org/p/1"]);
        let tags = p.tags();
        for t in ["blue_sky", "tree", "big_tag", "rating:safe", "rule34 id:99"] {
            assert!(tags.contains(&t.to_string()), "{t} missing from {tags:?}");
        }
        assert_eq!(p.hashes()[0].0, "md5");
        assert_eq!(p.timestamp(0), Some(1_700_000_000));
    }
}
