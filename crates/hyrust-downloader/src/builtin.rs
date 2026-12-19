//! Built-in definitions for the e621 family (e621.net, e926.net, e6ai.net),
//! written against the current JSON API: posts have no `post` wrapper, the
//! file lives under `files.original`, and categorised tags need
//! `mode=extended`. Everything is expressed with the same objects a Hydrus
//! import produces, so one code path handles both.

use crate::engine::DownloaderSet;
use crate::gug::Gug;
use crate::parser::{
    CONTENT_HASH, CONTENT_MAPPINGS, CONTENT_NOTES, CONTENT_TIMESTAMP, CONTENT_URLS, CONTENT_VETO,
    ContentKind, ContentParser, Formula, FormulaKind, JSON_CONTENT_JSON, JsonFormula, JsonRule,
    PageParser, StringMatchSpec, Subsidiary, URL_DESIRED, URL_SOURCE,
};
use crate::strings::{Conversion, MatchType, Step, StringConverter, StringMatch, StringProcessor};
use crate::url_class::{
    DomainMask, GALLERY_INDEX_PARAMETER, Parameter, URL_TYPE_GALLERY, URL_TYPE_POST, UrlClass,
};

fn key(domain: &str, what: &str) -> String {
    // Stable pseudo-keys: 32 hex chars derived from the name.
    use sha2::Digest;
    let h = sha2::Sha256::digest(format!("hyrust builtin {domain} {what}").as_bytes());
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

fn url_class(domain: &str, name: &str, url_type: u8, example: &str) -> UrlClass {
    UrlClass {
        key: key(domain, name),
        name: format!("{domain} {name}"),
        url_type,
        preferred_scheme: "https".into(),
        domain_mask: DomainMask {
            match_subdomains: true,
            ..DomainMask::single(domain)
        },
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

fn tags(name: &str, category: &str, namespace: Option<&str>) -> ContentParser {
    let mut rules = keys(&["tags", category]);
    rules.push(JsonRule::AllItems);
    ContentParser {
        name: name.into(),
        kind: ContentKind::Tags {
            namespace: namespace.map(str::to_string),
        },
        formula: Formula::json(rules),
    }
}

/// The content parsers for one post object of the current API.
fn post_content_parsers(domain: &str) -> Vec<ContentParser> {
    let mut rating = StringProcessor::default();
    rating.steps.push(Step::Converter(converter(vec![
        Conversion::RegexSub {
            pattern: "^s$".into(),
            repl: "safe".into(),
        },
        Conversion::RegexSub {
            pattern: "^q$".into(),
            repl: "questionable".into(),
        },
        Conversion::RegexSub {
            pattern: "^e$".into(),
            repl: "explicit".into(),
        },
    ])));
    let mut post_url = StringProcessor::default();
    post_url
        .steps
        .push(Step::Converter(converter(vec![Conversion::PrependText(
            format!("https://{domain}/posts/"),
        )])));
    let mut created = StringProcessor::default();
    created.steps.push(Step::Converter(converter(vec![
        Conversion::DateparserDecode,
    ])));
    vec![
        ContentParser {
            name: "file url".into(),
            kind: ContentKind::Urls {
                url_type: URL_DESIRED,
                priority: 50,
            },
            formula: Formula::json(keys(&["files", "original", "url"])),
        },
        ContentParser {
            name: "md5".into(),
            kind: ContentKind::Hash {
                hash_type: "md5".into(),
                encoding: "hex".into(),
            },
            formula: Formula::json(keys(&["files", "meta", "md5"])),
        },
        ContentParser {
            name: "post url".into(),
            kind: ContentKind::Urls {
                url_type: URL_SOURCE,
                priority: 50,
            },
            formula: Formula::json(keys(&["id"])).with_processor(post_url),
        },
        ContentParser {
            name: "sources".into(),
            kind: ContentKind::Urls {
                url_type: URL_SOURCE,
                priority: 40,
            },
            formula: Formula::json({
                let mut r = keys(&["sources"]);
                r.push(JsonRule::AllItems);
                r
            }),
        },
        tags("artist tags", "artist", Some("creator")),
        tags("contributor tags", "contributor", Some("creator")),
        tags("character tags", "character", Some("character")),
        tags("copyright tags", "copyright", Some("series")),
        tags("species tags", "species", Some("species")),
        tags("general tags", "general", None),
        tags("meta tags", "meta", Some("meta")),
        tags("lore tags", "lore", Some("lore")),
        ContentParser {
            name: "rating".into(),
            kind: ContentKind::Tags {
                namespace: Some("rating".into()),
            },
            formula: Formula::json(keys(&["rating"])).with_processor(rating),
        },
        ContentParser {
            name: "created".into(),
            kind: ContentKind::Timestamp(0),
            formula: Formula::json(keys(&["created_at"])).with_processor(created),
        },
        ContentParser {
            name: "description".into(),
            kind: ContentKind::Notes(format!("{domain} description")),
            formula: Formula::json(keys(&["description"])),
        },
        ContentParser {
            name: "deleted".into(),
            kind: ContentKind::Veto {
                veto_if_matches: true,
                string_match: StringMatchSpec(fixed("True")),
            },
            formula: Formula::json(keys(&["flags", "deleted"])),
        },
    ]
}

fn post_parser(domain: &str) -> PageParser {
    PageParser {
        key: key(domain, "post api parser"),
        name: format!("{domain} post api parser"),
        pre_converter: converter(Vec::new()),
        subsidiaries: Vec::new(),
        content_parsers: post_content_parsers(domain),
        example_urls: vec![format!("https://{domain}/posts/6896158.json?mode=extended")],
    }
}

fn gallery_parser(domain: &str) -> PageParser {
    PageParser {
        key: key(domain, "gallery api parser"),
        name: format!("{domain} gallery api parser"),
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
                key: key(domain, "gallery post sub parser"),
                name: "post".into(),
                pre_converter: converter(Vec::new()),
                subsidiaries: Vec::new(),
                content_parsers: post_content_parsers(domain),
                example_urls: Vec::new(),
            },
        }],
        content_parsers: Vec::new(),
        example_urls: vec![format!(
            "https://{domain}/posts.json?tags=rating%3Asafe&limit=320&mode=extended&page=1"
        )],
    }
}

/// Everything for one domain of the family.
pub fn e6_family(domain: &str) -> DownloaderSet {
    let mut set = DownloaderSet::default();
    let ex_post = format!("https://{domain}/posts/6896158");
    let ex_api = format!("https://{domain}/posts/6896158.json?mode=extended");
    let ex_gallery = format!("https://{domain}/posts?tags=rating%3Asafe&page=1");
    let ex_gallery_api =
        format!("https://{domain}/posts.json?tags=rating%3Asafe&limit=320&mode=extended&page=1");

    // Post page -> API form.
    let mut post = url_class(domain, "post page", URL_TYPE_POST, &ex_post);
    post.path_components = vec![(fixed("posts"), None), (numeric(), None)];
    post.api_lookup_converter = converter(vec![Conversion::RegexSub {
        pattern: r"^(https://[^/]+/posts/\d+).*$".into(),
        repl: r"\1.json?mode=extended".into(),
    }]);
    let mut post_api = url_class(domain, "post api", URL_TYPE_POST, &ex_api);
    post_api.path_components = vec![(fixed("posts"), None), (regex(r"^\d+\.json$"), None)];
    post_api.parameters = vec![param("mode", any(), Some("extended"))];
    post_api.should_be_associated_with_files = false;

    // Old post format.
    let mut old_post = url_class(
        domain,
        "post page (old format)",
        URL_TYPE_POST,
        &format!("https://{domain}/post/show/1915926"),
    );
    old_post.path_components = vec![
        (fixed("post"), None),
        (fixed("show"), None),
        (numeric(), None),
    ];
    old_post.api_lookup_converter = converter(vec![Conversion::RegexSub {
        pattern: r"^https://([^/]+)/post/show/(\d+).*$".into(),
        repl: r"https://\1/posts/\2.json?mode=extended".into(),
    }]);

    // Gallery page -> API form, which pages by `page`.
    let mut gallery = url_class(domain, "gallery page", URL_TYPE_GALLERY, &ex_gallery);
    gallery.path_components = vec![(fixed("posts"), None)];
    gallery.parameters = vec![
        param("tags", any(), None),
        param("page", numeric(), Some("1")),
    ];
    gallery.api_lookup_converter = converter(vec![Conversion::RegexSub {
        pattern: r"^(https://[^/]+/posts)\?(.*)$".into(),
        repl: r"\1.json?\2&limit=320&mode=extended".into(),
    }]);
    let mut gallery_api = url_class(domain, "gallery api", URL_TYPE_GALLERY, &ex_gallery_api);
    gallery_api.path_components = vec![(fixed("posts.json"), None)];
    gallery_api.parameters = vec![
        param("tags", any(), None),
        param("page", numeric(), Some("1")),
        param("limit", numeric(), Some("320")),
        param("mode", any(), Some("extended")),
    ];
    gallery_api.gallery_index_type = Some(GALLERY_INDEX_PARAMETER);
    gallery_api.gallery_index_identifier = Some(serde_json::Value::String("page".into()));
    gallery_api.should_be_associated_with_files = false;

    // Direct files on the static hosts.
    let mut file = url_class(
        domain,
        "file",
        crate::url_class::URL_TYPE_FILE,
        &format!("https://static1.{domain}/data/12/c5/12c500384544008d2da1a13849d50de6.png"),
    );
    file.domain_mask = DomainMask {
        raw_domains: Vec::new(),
        domain_regexes: vec![format!(r"static\d*\.{}", regex::escape(domain))],
        match_subdomains: false,
        keep_matched_subdomains: true,
    };
    file.path_components = vec![
        (fixed("data"), None),
        (regex("^[0-9a-f]{2}$"), None),
        (regex("^[0-9a-f]{2}$"), None),
        (regex(r"^[0-9a-f]{32}\.\w+$"), None),
    ];

    let post_parser = post_parser(domain);
    let gallery_parser = gallery_parser(domain);
    set.link(&post_api.key, &post_parser.key);
    set.link(&gallery_api.key, &gallery_parser.key);
    for c in [post, post_api, old_post, gallery, gallery_api, file] {
        set.add_url_class(c);
    }
    set.add_parser(post_parser);
    set.add_parser(gallery_parser);
    set.add_gug(Gug {
        key: key(domain, "tag search"),
        name: format!("{domain} tag search"),
        url_template: format!(
            "https://{domain}/posts.json?tags=%tags%&limit=320&mode=extended&page=1"
        ),
        replacement_phrase: "%tags%".into(),
        search_terms_separator: " ".into(),
        initial_search_text: "search tags".into(),
        example_search_text: "rating:safe order:score".into(),
    });
    set
}

/// The definitions Hyrust ships with.
pub fn builtin() -> DownloaderSet {
    let mut set = DownloaderSet::default();
    for d in ["e621.net", "e926.net", "e6ai.net"] {
        set.merge(e6_family(d));
    }
    set.merge(crate::pixiv::pixiv());
    set.merge(crate::fanbox::fanbox());
    set.merge(crate::rule34::rule34());
    set.merge(crate::furaffinity::furaffinity());
    set.merge(crate::inkbunny::inkbunny());
    set.merge(crate::bluesky::bluesky());
    set.merge(crate::x::x());
    set
}

#[allow(dead_code)]
fn _content_type_markers() -> [u8; 6] {
    [
        CONTENT_MAPPINGS,
        CONTENT_URLS,
        CONTENT_VETO,
        CONTENT_HASH,
        CONTENT_TIMESTAMP,
        CONTENT_NOTES,
    ]
}
