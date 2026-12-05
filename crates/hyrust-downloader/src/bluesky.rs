//! Built-in definitions for Bluesky (bsky.app), against the public AppView
//! API at `public.api.bsky.app`, which answers without a login for public
//! accounts. Checked live 2026-12-02.
//!
//! Shapes used:
//! - `GET /xrpc/app.bsky.feed.getAuthorFeed?actor={handle}&filter=posts_with_media&limit=100[&cursor=]`:
//!   `feed[]` items with a `post` (and a `reason` on reposts, which are
//!   vetoed); `cursor` names the next page.
//! - `GET /xrpc/app.bsky.feed.getPostThread?uri=at://{actor}/app.bsky.feed.post/{rkey}&depth=0`:
//!   `thread.post`. A handle works in the at-uri here (it does not in
//!   `getPosts`).
//! - A post: `uri`, `author.did`, `author.handle`, `record.text`,
//!   `record.createdAt`, `record.facets[].features[].tag` (hashtags),
//!   `record.embed.images[].image.ref.$link` (or under `record.embed.media`
//!   when the post quotes another), `record.embed.video.ref.$link`.
//!
//! Files are the original blobs: `bsky.social/xrpc/com.atproto.sync.getBlob?did=&cid=`
//! redirects to the author's PDS and serves the uploaded bytes (a 1.2 MB
//! jpeg where the CDN's `feed_fullsize` is a 345 KB re-encode; videos come
//! back as mp4 where the feed only offers an HLS playlist). Search
//! (`app.bsky.feed.searchPosts`) needs a session and is not covered.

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

pub const APP_HOST: &str = "bsky.app";
pub const API_HOST: &str = "public.api.bsky.app";
pub const BLOB_HOST: &str = "bsky.social";

fn key(what: &str) -> String {
    use sha2::Digest;
    let h = sha2::Sha256::digest(format!("hyrust builtin bluesky {what}").as_bytes());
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

fn regex_sub(pattern: &str, repl: &str) -> StringProcessor {
    let mut p = StringProcessor::default();
    p.steps.push(Step::Converter(converter(vec![Conversion::RegexSub {
        pattern: pattern.into(),
        repl: repl.into(),
    }])));
    p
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

fn url_class(host: &str, name: &str, url_type: u8, example: &str) -> UrlClass {
    UrlClass {
        key: key(name),
        name: format!("bluesky {name}"),
        url_type,
        preferred_scheme: "https".into(),
        domain_mask: DomainMask::single(host),
        alphabetise_get_parameters: true,
        no_more_path_components_than_this: false,
        no_more_parameters_than_this: false,
        keep_extra_parameters_for_server: true,
        can_produce_multiple_files: true,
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

/// A JSON path; `*` walks every item of a list.
fn rules(path: &[&str]) -> Vec<JsonRule> {
    path.iter()
        .map(|k| match *k {
            "*" => JsonRule::AllItems,
            k => JsonRule::DictKey(fixed(k)),
        })
        .collect()
}

fn joined(root: &[&str], tail: &[&str]) -> Vec<JsonRule> {
    let mut all: Vec<&str> = root.to_vec();
    all.extend_from_slice(tail);
    rules(&all)
}

fn zipper(formulae: Vec<Formula>, sub_phrase: &str) -> Formula {
    Formula {
        kind: FormulaKind::Zipper {
            formulae,
            sub_phrase: sub_phrase.into(),
        },
        name: String::new(),
        processor: StringProcessor::default(),
    }
}

fn urls(name: &str, formula: Formula, url_type: u8) -> ContentParser {
    ContentParser {
        name: name.into(),
        kind: ContentKind::Urls {
            url_type,
            priority: 50,
        },
        formula,
    }
}

fn tags(name: &str, rules: Vec<JsonRule>, namespace: Option<&str>) -> ContentParser {
    ContentParser {
        name: name.into(),
        kind: ContentKind::Tags {
            namespace: namespace.map(str::to_string),
        },
        formula: Formula::json(rules),
    }
}

/// The content of one post object at `root`.
fn post_content_parsers(root: &[&str]) -> Vec<ContentParser> {
    let blob = |name: &str, cid_path: &[&str]| {
        urls(
            name,
            zipper(
                vec![
                    Formula::json(joined(root, &["author", "did"])),
                    Formula::json(joined(root, cid_path)),
                ],
                &format!("https://{BLOB_HOST}/xrpc/com.atproto.sync.getBlob?did=\\1&cid=\\2"),
            ),
            URL_DESIRED,
        )
    };
    let mut created = StringProcessor::default();
    created
        .steps
        .push(Step::Converter(converter(vec![Conversion::DateparserDecode])));
    vec![
        blob("images", &["record", "embed", "images", "*", "image", "ref", "$link"]),
        blob("images (quote post)", &["record", "embed", "media", "images", "*", "image", "ref", "$link"]),
        blob("video", &["record", "embed", "video", "ref", "$link"]),
        blob("video (quote post)", &["record", "embed", "media", "video", "ref", "$link"]),
        urls(
            "post page",
            zipper(
                vec![
                    Formula::json(joined(root, &["author", "handle"])),
                    Formula::json(joined(root, &["uri"])).with_processor(regex_sub("^.*/", "")),
                ],
                &format!("https://{APP_HOST}/profile/\\1/post/\\2"),
            ),
            URL_SOURCE,
        ),
        tags("creator", joined(root, &["author", "handle"]), Some("creator")),
        tags("hashtags", joined(root, &["record", "facets", "*", "features", "*", "tag"]), None),
        ContentParser {
            name: "created".into(),
            kind: ContentKind::Timestamp(0),
            formula: Formula::json(joined(root, &["record", "createdAt"])).with_processor(created),
        },
        ContentParser {
            name: "text".into(),
            kind: ContentKind::Notes("bluesky text".into()),
            formula: Formula::json(joined(root, &["record", "text"])),
        },
        ContentParser {
            name: "alt text".into(),
            kind: ContentKind::Notes("bluesky alt text".into()),
            formula: Formula::json(joined(root, &["record", "embed", "images", "*", "alt"])),
        },
    ]
}

fn thread_parser() -> PageParser {
    PageParser {
        key: key("thread api parser"),
        name: "bluesky post thread api parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: Vec::new(),
        content_parsers: post_content_parsers(&["thread", "post"]),
        example_urls: vec![format!(
            "https://{API_HOST}/xrpc/app.bsky.feed.getPostThread?uri=at://bsky.app/app.bsky.feed.post/3n2m24be4e223&depth=0"
        )],
    }
}

/// The next page: the current url with `cursor` replaced.
fn next_page() -> ContentParser {
    let mut f = zipper(
        vec![
            Formula {
                kind: FormulaKind::ContextVariable("url".into()),
                name: String::new(),
                processor: StringProcessor::default(),
            },
            Formula::json(rules(&["cursor"])),
        ],
        "\\1|\\2",
    );
    f.processor = regex_sub(r"^(.*?)(?:&cursor=[^|]*)?\|(.*)$", r"\1&cursor=\2");
    urls("next page", f, URL_NEXT)
}

fn feed_parser() -> PageParser {
    let mut content = vec![ContentParser {
        name: "repost (not the author's own post)".into(),
        kind: ContentKind::Veto {
            veto_if_matches: true,
            string_match: StringMatchSpec(any()),
        },
        formula: Formula {
            kind: FormulaKind::Json(JsonFormula {
                rules: rules(&["reason"]),
                content_to_fetch: JSON_CONTENT_JSON,
            }),
            name: String::new(),
            processor: StringProcessor::default(),
        },
    }];
    content.extend(post_content_parsers(&["post"]));
    PageParser {
        key: key("feed api parser"),
        name: "bluesky author feed api parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: vec![Subsidiary {
            formula: Formula {
                kind: FormulaKind::Json(JsonFormula {
                    rules: rules(&["feed", "*"]),
                    content_to_fetch: JSON_CONTENT_JSON,
                }),
                name: "feed items".into(),
                processor: StringProcessor::default(),
            },
            sort_by_source_time: false,
            parser: PageParser {
                key: key("feed item parser"),
                name: "post".into(),
                pre_converter: converter(Vec::new()),
                subsidiaries: Vec::new(),
                content_parsers: content,
                example_urls: Vec::new(),
            },
        }],
        content_parsers: vec![next_page()],
        example_urls: vec![format!(
            "https://{API_HOST}/xrpc/app.bsky.feed.getAuthorFeed?actor=bsky.app&filter=posts_with_media&limit=100"
        )],
    }
}

pub fn feed_url(actor: &str) -> String {
    format!("https://{API_HOST}/xrpc/app.bsky.feed.getAuthorFeed?actor={actor}&filter=posts_with_media&limit=100")
}

pub fn bluesky() -> DownloaderSet {
    let mut set = DownloaderSet::default();

    // Post pages look up the thread api.
    let mut post = url_class(APP_HOST, "post page", URL_TYPE_POST, &format!("https://{APP_HOST}/profile/bsky.app/post/3n2m24be4e223"));
    post.path_components = vec![(fixed("profile"), None), (any(), None), (fixed("post"), None), (any(), None)];
    post.api_lookup_converter = converter(vec![Conversion::RegexSub {
        pattern: r"^https?://[^/]+/profile/([^/]+)/post/([^/?#]+).*$".into(),
        repl: format!("https://{API_HOST}/xrpc/app.bsky.feed.getPostThread?uri=at://\\1/app.bsky.feed.post/\\2&depth=0"),
    }]);
    let mut thread = url_class(API_HOST, "post thread api", URL_TYPE_POST, &thread_parser().example_urls[0]);
    thread.path_components = vec![(fixed("xrpc"), None), (fixed("app.bsky.feed.getPostThread"), None)];
    thread.parameters = vec![param("uri", any(), None), param("depth", numeric(), Some("0"))];
    thread.should_be_associated_with_files = false;

    // Profile pages look up the author feed, which pages by cursor.
    let mut profile = url_class(APP_HOST, "profile page", URL_TYPE_GALLERY, &format!("https://{APP_HOST}/profile/bsky.app"));
    profile.path_components = vec![(fixed("profile"), None), (any(), None)];
    profile.no_more_path_components_than_this = true;
    profile.api_lookup_converter = converter(vec![Conversion::RegexSub {
        pattern: r"^https?://[^/]+/profile/([^/?#]+).*$".into(),
        repl: feed_url("\\1"),
    }]);
    let mut feed = url_class(API_HOST, "author feed api", URL_TYPE_GALLERY, &feed_parser().example_urls[0]);
    feed.path_components = vec![(fixed("xrpc"), None), (fixed("app.bsky.feed.getAuthorFeed"), None)];
    feed.parameters = vec![
        param("actor", any(), None),
        param("filter", any(), Some("posts_with_media")),
        param("limit", numeric(), Some("100")),
    ];
    feed.should_be_associated_with_files = false;

    // Original blobs.
    let mut blob = url_class(
        BLOB_HOST,
        "blob",
        URL_TYPE_FILE,
        &format!("https://{BLOB_HOST}/xrpc/com.atproto.sync.getBlob?did=did:plc:z72i7hdynmk6r22z27h6tvur&cid=bafkreiau3zyexluy3ri4q4az2fiiagzsmn5x4drfv2pttv7z4bzxd7nopu"),
    );
    blob.path_components = vec![(fixed("xrpc"), None), (fixed("com.atproto.sync.getBlob"), None)];
    blob.parameters = vec![param("did", any(), None), param("cid", any(), None)];
    blob.can_produce_multiple_files = false;

    let thread_p = thread_parser();
    let feed_p = feed_parser();
    set.link(&thread.key, &thread_p.key);
    set.link(&feed.key, &feed_p.key);
    for c in [post, thread, profile, feed, blob] {
        set.add_url_class(c);
    }
    set.add_parser(thread_p);
    set.add_parser(feed_p);
    set.add_gug(Gug {
        key: key("gug user media"),
        name: "bluesky user media".into(),
        url_template: feed_url("%handle%"),
        replacement_phrase: "%handle%".into(),
        search_terms_separator: " ".into(),
        initial_search_text: "handle, e.g. bsky.app".into(),
        example_search_text: "bsky.app".into(),
    });
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Plan;

    #[test]
    fn pages_look_up_the_public_api() {
        let s = bluesky();
        let Plan::Parse { fetch_url, parser, .. } = s.plan("https://bsky.app/profile/bsky.app/post/3n2m24be4e223").unwrap() else {
            panic!("post page is parsed")
        };
        assert_eq!(fetch_url, "https://public.api.bsky.app/xrpc/app.bsky.feed.getPostThread?uri=at://bsky.app/app.bsky.feed.post/3n2m24be4e223&depth=0");
        assert_eq!(parser.name, "bluesky post thread api parser");
        let Plan::Parse { fetch_url, parser, .. } = s.plan("https://bsky.app/profile/bsky.app").unwrap() else {
            panic!("profile page is parsed")
        };
        assert!(fetch_url.starts_with("https://public.api.bsky.app/xrpc/app.bsky.feed.getAuthorFeed?actor=bsky.app"), "{fetch_url}");
        assert_eq!(parser.name, "bluesky author feed api parser");
        let next = "https://public.api.bsky.app/xrpc/app.bsky.feed.getAuthorFeed?actor=bsky.app&filter=posts_with_media&limit=100&cursor=2026-11-18T17%3A05%3A26.596Z";
        let Plan::Parse { fetch_url, .. } = s.plan(next).unwrap() else { panic!("feed page with cursor is parsed") };
        assert!(fetch_url.contains("cursor=2026-11-18"), "the cursor is kept for the server: {fetch_url}");
        assert!(matches!(s.plan("https://bsky.social/xrpc/com.atproto.sync.getBlob?did=did:plc:abc&cid=bafk").unwrap(), Plan::File { .. }));
        let gug = s.gug_by_name("bluesky user media").unwrap();
        assert_eq!(gug.generate("bsky.app").unwrap(), feed_url("bsky.app"));
    }

    #[test]
    fn feed_and_thread_parse_to_original_blobs() {
        let s = bluesky();
        let feed = s.parser_by_key(&key("feed api parser")).unwrap();
        let url = feed_url("bsky.app");
        let posts = s.parse(feed, &url, include_str!("../fixtures/bluesky_feed.json")).unwrap();
        let datas: Vec<crate::PostData> = posts.iter().map(crate::PostData::from_post).collect();
        let files: Vec<&String> = datas.iter().flat_map(|d| d.file_urls.iter()).collect();
        assert_eq!(files.len(), 3, "{files:?}");
        assert!(files.iter().all(|u| u.starts_with("https://bsky.social/xrpc/com.atproto.sync.getBlob?did=did:plc:z72i7hdynmk6r22z27h6tvur&cid=bafkrei")), "{files:?}");
        let sources: Vec<&String> = datas.iter().filter_map(|d| d.source_urls.first()).collect();
        assert_eq!(sources[0], "https://bsky.app/profile/bsky.app/post/3n2opitysuc2j");
        assert!(datas.iter().all(|d| d.tags.contains(&"creator:bsky.app".to_string())));
        assert!(datas.iter().all(|d| d.timestamp.is_some()));
        assert!(datas.iter().any(|d| d.notes.iter().any(|(n, _)| n == "bluesky text")));
        // The page-level next url is merged into every post; the runner takes it once.
        let mut next: Vec<String> = posts.iter().flat_map(|p| p.urls(&[URL_NEXT], true)).collect();
        next.dedup();
        assert_eq!(next.len(), 1, "{next:?}");
        assert!(next[0].starts_with(&format!("{url}&cursor=")), "{next:?}");
        // The next page's own next page replaces the cursor rather than appending another.
        let posts = s.parse(feed, &next[0], include_str!("../fixtures/bluesky_feed.json")).unwrap();
        let mut next2: Vec<String> = posts.iter().flat_map(|p| p.urls(&[URL_NEXT], true)).collect();
        next2.dedup();
        assert_eq!(next2[0].matches("cursor=").count(), 1, "{next2:?}");

        let thread = s.parser_by_key(&key("thread api parser")).unwrap();
        let posts = s.parse(thread, &thread.example_urls[0], include_str!("../fixtures/bluesky_thread.json")).unwrap();
        assert_eq!(posts.len(), 1);
        let d = crate::PostData::from_post(&posts[0]);
        assert_eq!(d.file_urls, vec!["https://bsky.social/xrpc/com.atproto.sync.getBlob?did=did:plc:z72i7hdynmk6r22z27h6tvur&cid=bafkreiau3zyexluy3ri4q4az2fiiagzsmn5x4drfv2pttv7z4bzxd7nopu"]);
        assert_eq!(d.source_urls, vec!["https://bsky.app/profile/bsky.app/post/3n2m24be4e223"]);
        assert!(d.notes.iter().any(|(n, t)| n == "bluesky alt text" && t.contains("Germ")), "{:?}", d.notes);
    }

    #[test]
    fn reposts_are_vetoed() {
        let s = bluesky();
        let feed = s.parser_by_key(&key("feed api parser")).unwrap();
        let text = r#"{"feed":[{"post":{"uri":"at://did:plc:a/app.bsky.feed.post/r1","author":{"did":"did:plc:a","handle":"a.test"},"record":{"text":"x","createdAt":"2026-01-01T00:00:00Z","embed":{"images":[{"image":{"ref":{"$link":"bafk1"}}}]}}},"reason":{"$type":"app.bsky.feed.defs#reasonRepost"}}]}"#;
        let posts = s.parse(feed, &feed_url("a.test"), text).unwrap();
        assert!(posts.iter().all(|p| p.urls(&[URL_DESIRED], true).is_empty()), "{posts:?}");
    }
}
