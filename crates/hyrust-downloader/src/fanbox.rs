//! Built-in definitions for pixiv FANBOX (fanbox.cc), against its JSON API.
//! The API wants `Origin: https://www.fanbox.cc` on every call and a
//! `FANBOXSESSID` cookie for anything beyond free public posts; posts for
//! supporters answer `isRestricted: true` with no body and are vetoed.
//!
//! Shapes used:
//! - `GET /post.paginateCreator?creatorId={creator}`: `body[]` are the urls
//!   of the creator's listing pages, newest first.
//! - `GET /post.listCreator?creatorId=...&limit=10[&maxPublishedDatetime=&maxId=]`:
//!   `body[]` (or, in the older shape, `body.items[]` with `body.nextUrl`)
//!   are post summaries with an `id`.
//! - `GET /post.info?postId={id}`: `body.body.images[]`, `body.body.imageMap`
//!   (article posts), `body.body.files[]` and `body.body.fileMap` hold the
//!   originals on `downloads.fanbox.cc`; `body.tags[]`, `body.user.name`,
//!   `body.creatorId`, `body.title`, `body.publishedDatetime`,
//!   `body.body.text`.
//!
//! Built for a [`Site`] so the tests can point everything at one local
//! server. Rate: the network settings' built-in limit keeps fanbox.cc to one
//! request every few seconds.

use crate::engine::DownloaderSet;
use crate::gug::Gug;
use crate::parser::{
    ContentKind, ContentParser, Formula, FormulaKind, JSON_CONTENT_JSON, JsonFormula, JsonRule,
    PageParser, StringMatchSpec, Subsidiary, URL_DESIRED, URL_NEXT, URL_SOURCE,
};
use crate::strings::{Conversion, MatchType, Step, StringConverter, StringMatch, StringProcessor};
use crate::url_class::{
    DomainMask, Parameter, URL_TYPE_FILE, URL_TYPE_GALLERY, URL_TYPE_POST, UrlClass,
};

pub const ORIGIN: &str = "https://www.fanbox.cc";

#[derive(Clone, Debug)]
pub struct Site {
    pub scheme: String,
    /// `www.fanbox.cc`
    pub www_host: String,
    /// `api.fanbox.cc`
    pub api_host: String,
    /// `downloads.fanbox.cc`
    pub downloads_host: String,
    /// `fanbox.cc`: creators live on subdomains of it. Empty for a local
    /// test site, which has no subdomains.
    pub creator_domain: String,
}

impl Site {
    pub fn real() -> Self {
        Self {
            scheme: "https".into(),
            www_host: "www.fanbox.cc".into(),
            api_host: "api.fanbox.cc".into(),
            downloads_host: "downloads.fanbox.cc".into(),
            creator_domain: "fanbox.cc".into(),
        }
    }

    pub fn local(host_port: &str) -> Self {
        Self {
            scheme: "http".into(),
            www_host: host_port.into(),
            api_host: host_port.into(),
            downloads_host: host_port.into(),
            creator_domain: String::new(),
        }
    }

    fn api(&self) -> String {
        format!("{}://{}", self.scheme, self.api_host)
    }
}

fn key(what: &str) -> String {
    use sha2::Digest;
    let h = sha2::Sha256::digest(format!("hyrust builtin fanbox {what}").as_bytes());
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

fn regex(r: &str) -> StringMatch {
    StringMatch {
        kind: MatchType::Regex(r.to_string()),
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

fn api_headers() -> Vec<(String, String)> {
    vec![
        ("Origin".into(), ORIGIN.into()),
        ("Referer".into(), format!("{ORIGIN}/")),
    ]
}

fn url_class(site: &Site, host: &str, name: &str, url_type: u8, example: &str) -> UrlClass {
    UrlClass {
        key: key(name),
        name: format!("fanbox {name}"),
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

fn prepend(text: &str) -> StringProcessor {
    let mut p = StringProcessor::default();
    p.steps
        .push(Step::Converter(converter(vec![Conversion::PrependText(text.into())])));
    p
}

fn post_api_url_from_id(site: &Site) -> StringProcessor {
    prepend(&format!("{}/post.info?postId=", site.api()))
}

fn urls(name: &str, rules: Vec<JsonRule>, url_type: u8) -> ContentParser {
    ContentParser {
        name: name.into(),
        kind: ContentKind::Urls {
            url_type,
            priority: 50,
        },
        formula: Formula::json(rules),
    }
}

fn tag_parser(name: &str, rules: Vec<JsonRule>, namespace: Option<&str>) -> ContentParser {
    ContentParser {
        name: name.into(),
        kind: ContentKind::Tags {
            namespace: namespace.map(str::to_string),
        },
        formula: Formula::json(rules),
    }
}

/// `body.body.<section>[*].<field>` and the map form `body.body.<map>{*}.<field>`.
fn media(section: &str, field: &str) -> Vec<JsonRule> {
    let mut r = keys(&["body", "body", section]);
    r.push(JsonRule::AllItems);
    r.push(JsonRule::DictKey(fixed(field)));
    r
}

fn post_parser(site: &Site) -> PageParser {
    let mut published = StringProcessor::default();
    published
        .steps
        .push(Step::Converter(converter(vec![Conversion::DateparserDecode])));
    let mut tags = keys(&["body", "tags"]);
    tags.push(JsonRule::AllItems);
    PageParser {
        key: key("post api parser"),
        name: "fanbox post api parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: Vec::new(),
        content_parsers: vec![
            ContentParser {
                name: "post is for supporters only (not subscribed)".into(),
                kind: ContentKind::Veto {
                    veto_if_matches: true,
                    string_match: StringMatchSpec(fixed("True")),
                },
                formula: Formula::json(keys(&["body", "isRestricted"])),
            },
            urls("images", media("images", "originalUrl"), URL_DESIRED),
            urls("article images", media("imageMap", "originalUrl"), URL_DESIRED),
            urls("files", media("files", "url"), URL_DESIRED),
            urls("article files", media("fileMap", "url"), URL_DESIRED),
            ContentParser {
                name: "post api url".into(),
                kind: ContentKind::Urls {
                    url_type: URL_SOURCE,
                    priority: 50,
                },
                formula: Formula::json(keys(&["body", "id"])).with_processor(post_api_url_from_id(site)),
            },
            tag_parser("tags", tags, None),
            tag_parser("creator", keys(&["body", "user", "name"]), Some("creator")),
            tag_parser("creator id", keys(&["body", "creatorId"]), Some("fanbox creator")),
            tag_parser("post id", keys(&["body", "id"]), Some("fanbox id")),
            tag_parser("title", keys(&["body", "title"]), Some("title")),
            ContentParser {
                name: "published".into(),
                kind: ContentKind::Timestamp(0),
                formula: Formula::json(keys(&["body", "publishedDatetime"])).with_processor(published),
            },
            ContentParser {
                name: "text".into(),
                kind: ContentKind::Notes("fanbox text".into()),
                formula: Formula::json(keys(&["body", "body", "text"])),
            },
        ],
        example_urls: vec![format!("{}/post.info?postId=1234567", site.api())],
    }
}

/// `post.paginateCreator`: the listing page urls, each a gallery page.
fn paginate_parser(site: &Site) -> PageParser {
    let mut rules = keys(&["body"]);
    rules.push(JsonRule::AllItems);
    PageParser {
        key: key("paginate api parser"),
        name: "fanbox creator paginate api parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: Vec::new(),
        content_parsers: vec![urls("listing pages", rules, URL_DESIRED)],
        example_urls: vec![format!("{}/post.paginateCreator?creatorId=official", site.api())],
    }
}

/// `post.listCreator`: post summaries, in either shape, plus the older
/// shape's next page.
fn list_parser(site: &Site) -> PageParser {
    let sub = |name: &str, rules: Vec<JsonRule>| Subsidiary {
        formula: Formula {
            kind: FormulaKind::Json(JsonFormula {
                rules,
                content_to_fetch: JSON_CONTENT_JSON,
            }),
            name: name.into(),
            processor: StringProcessor::default(),
        },
        sort_by_source_time: false,
        parser: PageParser {
            key: key(&format!("{name} sub parser")),
            name: name.into(),
            pre_converter: converter(Vec::new()),
            subsidiaries: Vec::new(),
            content_parsers: vec![ContentParser {
                name: "post api url".into(),
                kind: ContentKind::Urls {
                    url_type: URL_DESIRED,
                    priority: 50,
                },
                formula: Formula::json(keys(&["id"])).with_processor(post_api_url_from_id(site)),
            }],
            example_urls: Vec::new(),
        },
    };
    let mut flat = keys(&["body"]);
    flat.push(JsonRule::AllItems);
    let mut items = keys(&["body", "items"]);
    items.push(JsonRule::AllItems);
    PageParser {
        key: key("list api parser"),
        name: "fanbox creator posts api parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: vec![sub("posts", flat), sub("posts (items)", items)],
        content_parsers: vec![urls("next page", keys(&["body", "nextUrl"]), URL_NEXT)],
        example_urls: vec![format!("{}/post.listCreator?creatorId=official&limit=10", site.api())],
    }
}

pub fn fanbox() -> DownloaderSet {
    fanbox_at(&Site::real())
}

pub fn fanbox_at(site: &Site) -> DownloaderSet {
    let mut set = DownloaderSet::default();
    let api = site.api();
    let www = format!("{}://{}", site.scheme, site.www_host);
    let scheme = "https?";

    // Post pages: creator subdomain form and www form, both looked up
    // through post.info.
    let post_lookup = converter(vec![Conversion::RegexSub {
        pattern: format!(r"^{scheme}://[^/]+/(?:@[^/]+/)?posts/(\d+).*$"),
        repl: format!("{api}/post.info?postId=\\1"),
    }]);
    let mut post_www = url_class(site, &site.www_host, "post page", URL_TYPE_POST, &format!("{www}/@official/posts/1234567"));
    post_www.path_components = vec![(regex("^@.+$"), None), (fixed("posts"), None), (numeric(), None)];
    post_www.api_lookup_converter = post_lookup.clone();
    let mut post_api = url_class(site, &site.api_host, "post api", URL_TYPE_POST, &format!("{api}/post.info?postId=1234567"));
    post_api.path_components = vec![(fixed("post.info"), None)];
    post_api.parameters = vec![param("postId", numeric(), None)];
    post_api.should_be_associated_with_files = false;
    post_api.header_overrides = api_headers();

    // Creator pages -> paginate api -> listing pages.
    let creator_lookup = converter(vec![Conversion::RegexSub {
        pattern: format!(r"^{scheme}://[^/]+/@([^/?#]+).*$"),
        repl: format!("{api}/post.paginateCreator?creatorId=\\1"),
    }]);
    let mut creator_www = url_class(site, &site.www_host, "creator page", URL_TYPE_GALLERY, &format!("{www}/@official"));
    creator_www.path_components = vec![(regex("^@.+$"), None)];
    creator_www.api_lookup_converter = creator_lookup;
    creator_www.should_be_associated_with_files = false;
    let mut paginate_api = url_class(
        site,
        &site.api_host,
        "creator paginate api",
        URL_TYPE_GALLERY,
        &format!("{api}/post.paginateCreator?creatorId=official"),
    );
    paginate_api.path_components = vec![(fixed("post.paginateCreator"), None)];
    paginate_api.parameters = vec![param("creatorId", any(), None)];
    paginate_api.should_be_associated_with_files = false;
    paginate_api.header_overrides = api_headers();
    let mut list_api = url_class(
        site,
        &site.api_host,
        "creator posts api",
        URL_TYPE_GALLERY,
        &format!("{api}/post.listCreator?creatorId=official&limit=10"),
    );
    list_api.path_components = vec![(fixed("post.listCreator"), None)];
    list_api.parameters = vec![param("creatorId", any(), None), param("limit", numeric(), Some("10"))];
    list_api.should_be_associated_with_files = false;
    list_api.header_overrides = api_headers();

    // Originals: images and files on the downloads host, cookie-gated.
    let mut image = url_class(
        site,
        &site.downloads_host,
        "image",
        URL_TYPE_FILE,
        &format!("{}://{}/images/post/1234567/abcdef0123456789.png", site.scheme, site.downloads_host),
    );
    image.path_components = vec![(fixed("images"), None), (fixed("post"), None), (numeric(), None), (any(), None)];
    image.header_overrides = vec![("Referer".into(), format!("{ORIGIN}/"))];
    let mut file = url_class(
        site,
        &site.downloads_host,
        "file",
        URL_TYPE_FILE,
        &format!("{}://{}/files/post/1234567/abcdef0123456789.zip", site.scheme, site.downloads_host),
    );
    file.path_components = vec![(fixed("files"), None), (fixed("post"), None), (numeric(), None), (any(), None)];
    file.header_overrides = vec![("Referer".into(), format!("{ORIGIN}/"))];

    let mut classes = vec![post_www, post_api, creator_www, paginate_api, list_api, image, file];
    if !site.creator_domain.is_empty() {
        // `{creator}.fanbox.cc` and `{creator}.fanbox.cc/posts/{id}`.
        let mask = DomainMask {
            raw_domains: vec![site.creator_domain.clone()],
            domain_regexes: Vec::new(),
            match_subdomains: true,
            keep_matched_subdomains: true,
        };
        let mut post_sub = url_class(site, &site.creator_domain, "post page (creator domain)", URL_TYPE_POST, "https://official.fanbox.cc/posts/1234567");
        post_sub.domain_mask = mask.clone();
        post_sub.path_components = vec![(fixed("posts"), None), (numeric(), None)];
        post_sub.api_lookup_converter = post_lookup;
        let mut creator_sub = url_class(site, &site.creator_domain, "creator page (creator domain)", URL_TYPE_GALLERY, "https://official.fanbox.cc/");
        creator_sub.domain_mask = mask;
        creator_sub.should_be_associated_with_files = false;
        creator_sub.api_lookup_converter = converter(vec![Conversion::RegexSub {
            pattern: format!(r"^{scheme}://([^./]+)\.{}.*$", regex::escape(&site.creator_domain)),
            repl: format!("{api}/post.paginateCreator?creatorId=\\1"),
        }]);
        classes.push(post_sub);
        classes.push(creator_sub);
    }

    let post_parser = post_parser(site);
    let paginate_parser = paginate_parser(site);
    let list_parser = list_parser(site);
    set.link(&key("post api"), &post_parser.key);
    set.link(&key("creator paginate api"), &paginate_parser.key);
    set.link(&key("creator posts api"), &list_parser.key);
    for c in classes {
        set.add_url_class(c);
    }
    for p in [post_parser, paginate_parser, list_parser] {
        set.add_parser(p);
    }
    set.add_gug(Gug {
        key: key("creator lookup"),
        name: "fanbox creator lookup".into(),
        url_template: format!("{api}/post.paginateCreator?creatorId=%id%"),
        replacement_phrase: "%id%".into(),
        search_terms_separator: " ".into(),
        initial_search_text: "creator id (the name in {creator}.fanbox.cc or fanbox.cc/@{creator})".into(),
        example_search_text: "official".into(),
    });
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Plan;

    #[test]
    fn pages_look_up_the_api_with_the_origin_header() {
        let s = fanbox();
        for url in [
            "https://www.fanbox.cc/@official/posts/1234567",
            "https://official.fanbox.cc/posts/1234567?x=1",
        ] {
            match s.plan(url).unwrap() {
                Plan::Parse { fetch_url, parser, .. } => {
                    assert_eq!(fetch_url, "https://api.fanbox.cc/post.info?postId=1234567", "{url}");
                    assert_eq!(parser.name, "fanbox post api parser");
                }
                other => panic!("{url}: {other:?}"),
            }
        }
        let api = s.url_class_for("https://api.fanbox.cc/post.info?postId=1234567").unwrap();
        assert_eq!(api.header_overrides[0], ("Origin".to_string(), ORIGIN.to_string()));
        for url in ["https://www.fanbox.cc/@official", "https://official.fanbox.cc/", "https://official.fanbox.cc/posts"] {
            match s.plan(url).unwrap() {
                Plan::Parse { fetch_url, class, .. } => {
                    assert_eq!(fetch_url, "https://api.fanbox.cc/post.paginateCreator?creatorId=official", "{url}");
                    assert!(class.is_gallery());
                }
                other => panic!("{url}: {other:?}"),
            }
        }
        // Listing pages keep their paging parameters for the server.
        let listing = "https://api.fanbox.cc/post.listCreator?creatorId=official&limit=10&maxId=5&maxPublishedDatetime=2024-01-01%2000%3A00%3A00";
        match s.plan(listing).unwrap() {
            Plan::Parse { fetch_url, parser, .. } => {
                assert!(fetch_url.contains("maxId=5"), "{fetch_url}");
                assert_eq!(parser.name, "fanbox creator posts api parser");
            }
            other => panic!("{other:?}"),
        }
        match s.plan("https://downloads.fanbox.cc/images/post/1234567/abcdef.png").unwrap() {
            Plan::File { class } => assert_eq!(class.header_overrides[0].0, "Referer"),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            s.gug_by_name("fanbox creator lookup").unwrap().generate("official").unwrap(),
            "https://api.fanbox.cc/post.paginateCreator?creatorId=official"
        );
    }

    #[test]
    fn listing_and_post_parsers() {
        let s = fanbox();
        let paginate = s.parser_by_key(&key("paginate api parser")).unwrap();
        let json = r#"{"body":["https://api.fanbox.cc/post.listCreator?creatorId=official&limit=10","https://api.fanbox.cc/post.listCreator?creatorId=official&limit=10&maxId=5&maxPublishedDatetime=x"]}"#;
        let posts = s.parse(paginate, "https://api.fanbox.cc/post.paginateCreator?creatorId=official", json).unwrap();
        assert_eq!(posts[0].urls(&[URL_DESIRED], true).len(), 2);

        let list = s.parser_by_key(&key("list api parser")).unwrap();
        for json in [
            r#"{"body":[{"id":"30","title":"a"},{"id":"20","title":"b"}]}"#,
            r#"{"body":{"items":[{"id":"30"},{"id":"20"}],"nextUrl":"https://api.fanbox.cc/post.listCreator?creatorId=official&limit=10&maxId=20"}}"#,
        ] {
            let posts = s.parse(list, "https://api.fanbox.cc/post.listCreator?creatorId=official&limit=10", json).unwrap();
            let urls: Vec<String> = posts.iter().flat_map(|p| p.urls(&[URL_DESIRED], true)).collect();
            assert_eq!(urls, vec!["https://api.fanbox.cc/post.info?postId=30", "https://api.fanbox.cc/post.info?postId=20"], "{json}");
        }
        let posts = s.parse(list, "https://api.fanbox.cc/post.listCreator?creatorId=official&limit=10", r#"{"body":{"items":[{"id":"1"}],"nextUrl":"https://api.fanbox.cc/next"}}"#).unwrap();
        let next: Vec<String> = posts.iter().flat_map(|p| p.urls(&[URL_NEXT], true)).collect();
        assert_eq!(next, vec!["https://api.fanbox.cc/next"]);

        let post = s.parser_by_key(&key("post api parser")).unwrap();
        let article = r#"{"body":{"id":"77","title":"News","feeRequired":0,"publishedDatetime":"2024-03-04T05:06:07+09:00","tags":["update","art"],"user":{"userId":"1","name":"Painter"},"creatorId":"official","isRestricted":false,"body":{"blocks":[],"imageMap":{"b":{"id":"b","originalUrl":"https://downloads.fanbox.cc/images/post/77/b.png"},"a":{"id":"a","originalUrl":"https://downloads.fanbox.cc/images/post/77/a.png"}},"fileMap":{"z":{"name":"pack","url":"https://downloads.fanbox.cc/files/post/77/z.zip"}},"text":null}}}"#;
        let p = &s.parse(post, "https://api.fanbox.cc/post.info?postId=77", article).unwrap()[0];
        let mut files = p.urls(&[URL_DESIRED], true);
        files.sort();
        assert_eq!(files, vec![
            "https://downloads.fanbox.cc/files/post/77/z.zip",
            "https://downloads.fanbox.cc/images/post/77/a.png",
            "https://downloads.fanbox.cc/images/post/77/b.png",
        ]);
        assert_eq!(p.urls(&[URL_SOURCE], false), vec!["https://api.fanbox.cc/post.info?postId=77"]);
        let tags = p.tags();
        for t in ["update", "art", "creator:painter", "fanbox creator:official", "fanbox id:77", "title:news"] {
            assert!(tags.contains(&t.to_string()), "{t} missing from {tags:?}");
        }
        assert_eq!(p.timestamp(0), Some(1_709_496_367));

        let image_post = r#"{"body":{"id":"78","title":"pic","publishedDatetime":"2024-03-04T05:06:07+09:00","tags":[],"user":{"name":"Painter"},"creatorId":"official","isRestricted":false,"body":{"text":"hello","images":[{"id":"q","originalUrl":"https://downloads.fanbox.cc/images/post/78/q.jpg"}]}}}"#;
        let p = &s.parse(post, "https://api.fanbox.cc/post.info?postId=78", image_post).unwrap()[0];
        assert_eq!(p.urls(&[URL_DESIRED], true), vec!["https://downloads.fanbox.cc/images/post/78/q.jpg"]);
        assert_eq!(p.notes(), vec![("fanbox text".to_string(), "hello".to_string())]);

        let restricted = r#"{"body":{"id":"79","title":"paid","tags":[],"user":{"name":"Painter"},"creatorId":"official","isRestricted":true,"body":null}}"#;
        let err = s.parse(post, "https://api.fanbox.cc/post.info?postId=79", restricted).unwrap_err();
        assert!(matches!(err, crate::DownloaderError::Veto(_)), "{err}");
    }

    #[test]
    fn a_local_site_gets_the_same_objects() {
        let s = fanbox_at(&Site::local("127.0.0.1:9"));
        match s.plan("http://127.0.0.1:9/@official/posts/5").unwrap() {
            Plan::Parse { fetch_url, .. } => assert_eq!(fetch_url, "http://127.0.0.1:9/post.info?postId=5"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(s.plan("http://127.0.0.1:9/images/post/5/a.png").unwrap(), Plan::File { .. }));
    }
}
