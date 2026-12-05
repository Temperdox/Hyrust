//! Built-in definitions for pixiv, against the web client's ajax API. The
//! API needs a logged-in session cookie (`PHPSESSID`, stored under the
//! library's network cookies) and the image host wants a Referer, which
//! the file url class carries as a header override.
//!
//! Shapes used:
//! - `GET /ajax/illust/{id}`: one artwork; `body.urls.original` is page 0,
//!   `body.pageCount` says how many pages there are, `body.tags.tags[]`
//!   carry the Japanese tag and an optional English translation,
//!   `body.illustType` 2 is an ugoira animation (vetoed for now).
//! - `GET /ajax/illust/{id}/pages`: `body[].urls.original`, every page.
//!   The artwork parser asks for this as a sub-gallery url, which the job
//!   runner fetches and merges into the post, so a manga post yields every
//!   page as a file with the same tags.
//! - `GET /ajax/user/{id}/profile/all`: `body.illusts` and `body.manga`
//!   are objects keyed by artwork id, newest ids largest. One page.
//! - `GET /ajax/search/artworks/{word}?word=...&p=N`:
//!   `body.illustManga.data[].id`, paged by `p`.
//!
//! The definitions are built for a [`Site`], so tests can point the same
//! objects at a local fake server.

use crate::engine::DownloaderSet;
use crate::gug::Gug;
use crate::parser::{
    ContentKind, ContentParser, Formula, FormulaKind, JSON_CONTENT_DICT_KEYS, JSON_CONTENT_JSON,
    JsonFormula, JsonRule, PageParser, StringMatchSpec, Subsidiary, URL_DESIRED, URL_SOURCE,
    URL_SUB_GALLERY,
};
use crate::strings::{
    Conversion, MatchType, SORT_HUMAN, Step, StringConverter, StringMatch, StringProcessor,
    StringSorter,
};
use crate::url_class::{
    DomainMask, GALLERY_INDEX_PARAMETER, Parameter, URL_TYPE_FILE, URL_TYPE_GALLERY,
    URL_TYPE_POST, UrlClass,
};

pub const REFERER: &str = "https://www.pixiv.net/";

/// Where the site and its image host are. The real pixiv, or a test server.
#[derive(Clone, Debug)]
pub struct Site {
    pub scheme: String,
    /// `www.pixiv.net`; links without `www` redirect there and every url
    /// Hyrust generates uses it, so that is the canonical host.
    pub host: String,
    /// `i.pximg.net`, the original-image host.
    pub image_host: String,
}

impl Site {
    pub fn real() -> Self {
        Self {
            scheme: "https".into(),
            host: "www.pixiv.net".into(),
            image_host: "i.pximg.net".into(),
        }
    }

    /// Everything on one local server, as the tests do.
    pub fn local(host_port: &str) -> Self {
        Self {
            scheme: "http".into(),
            host: host_port.into(),
            image_host: host_port.into(),
        }
    }

    fn base(&self) -> String {
        format!("{}://{}", self.scheme, self.host)
    }
}

fn key(what: &str) -> String {
    use sha2::Digest;
    let h = sha2::Sha256::digest(format!("hyrust builtin pixiv {what}").as_bytes());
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

fn url_class(site: &Site, name: &str, url_type: u8, example: &str) -> UrlClass {
    UrlClass {
        key: key(name),
        name: format!("pixiv {name}"),
        url_type,
        preferred_scheme: site.scheme.clone(),
        domain_mask: DomainMask::single(&site.host),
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

/// `.../artworks/{id}` from an id string.
fn artwork_url_from_id(site: &Site) -> StringProcessor {
    prepend(&format!("{}/artworks/", site.base()))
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

/// Content parsers for one `/ajax/illust/{id}` answer.
fn artwork_content_parsers(site: &Site) -> Vec<ContentParser> {
    let mut restriction = StringProcessor::default();
    restriction.steps.push(Step::Converter(converter(vec![
        Conversion::RegexSub {
            pattern: "^0$".into(),
            repl: "all ages".into(),
        },
        Conversion::RegexSub {
            pattern: "^1$".into(),
            repl: "r-18".into(),
        },
        Conversion::RegexSub {
            pattern: "^2$".into(),
            repl: "r-18g".into(),
        },
    ])));
    let mut ai = StringProcessor::default();
    ai.steps.push(Step::Match(fixed("2")));
    ai.steps.push(Step::Converter(converter(vec![Conversion::RegexSub {
        pattern: "^2$".into(),
        repl: "ai generated".into(),
    }])));
    let mut created = StringProcessor::default();
    created
        .steps
        .push(Step::Converter(converter(vec![Conversion::DateparserDecode])));
    let mut pages_url = StringProcessor::default();
    pages_url.steps.push(Step::Converter(converter(vec![
        Conversion::PrependText(format!("{}/ajax/illust/", site.base())),
        Conversion::AppendText("/pages".into()),
    ])));
    let mut all_tags = keys(&["body", "tags", "tags"]);
    all_tags.push(JsonRule::AllItems);
    let mut jp_tags = all_tags.clone();
    jp_tags.push(JsonRule::DictKey(fixed("tag")));
    let mut en_tags = all_tags;
    en_tags.push(JsonRule::DictKey(fixed("translation")));
    en_tags.push(JsonRule::DictKey(fixed("en")));
    vec![
        ContentParser {
            name: "ugoira animations are not supported yet".into(),
            kind: ContentKind::Veto {
                veto_if_matches: true,
                string_match: StringMatchSpec(fixed("2")),
            },
            formula: Formula::json(keys(&["body", "illustType"])),
        },
        ContentParser {
            name: "first page".into(),
            kind: ContentKind::Urls {
                url_type: URL_DESIRED,
                priority: 50,
            },
            formula: Formula::json(keys(&["body", "urls", "original"])),
        },
        ContentParser {
            name: "every page (pages api)".into(),
            kind: ContentKind::Urls {
                url_type: URL_SUB_GALLERY,
                priority: 50,
            },
            formula: Formula::json(keys(&["body", "illustId"])).with_processor(pages_url),
        },
        ContentParser {
            name: "artwork url".into(),
            kind: ContentKind::Urls {
                url_type: URL_SOURCE,
                priority: 50,
            },
            formula: Formula::json(keys(&["body", "illustId"]))
                .with_processor(artwork_url_from_id(site)),
        },
        tag_parser("tags", jp_tags, None),
        tag_parser("translated tags", en_tags, None),
        tag_parser("artist", keys(&["body", "userName"]), Some("creator")),
        tag_parser("artist id", keys(&["body", "userId"]), Some("pixiv artist id")),
        tag_parser("artwork id", keys(&["body", "illustId"]), Some("pixiv id")),
        tag_parser("title", keys(&["body", "illustTitle"]), Some("title")),
        ContentParser {
            name: "age restriction".into(),
            kind: ContentKind::Tags {
                namespace: Some("rating".into()),
            },
            formula: Formula::json(keys(&["body", "xRestrict"])).with_processor(restriction),
        },
        ContentParser {
            name: "ai generated".into(),
            kind: ContentKind::Tags {
                namespace: Some("meta".into()),
            },
            formula: Formula::json(keys(&["body", "aiType"])).with_processor(ai),
        },
        ContentParser {
            name: "created".into(),
            kind: ContentKind::Timestamp(0),
            formula: Formula::json(keys(&["body", "createDate"])).with_processor(created),
        },
        ContentParser {
            name: "description".into(),
            kind: ContentKind::Notes("pixiv description".into()),
            formula: Formula::json(keys(&["body", "description"])),
        },
    ]
}

fn artwork_parser(site: &Site) -> PageParser {
    PageParser {
        key: key("artwork api parser"),
        name: "pixiv artwork api parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: Vec::new(),
        content_parsers: artwork_content_parsers(site),
        example_urls: vec![format!("{}/ajax/illust/123456789", site.base())],
    }
}

fn pages_parser(site: &Site) -> PageParser {
    let mut rules = keys(&["body"]);
    rules.push(JsonRule::AllItems);
    rules.extend(keys(&["urls", "original"]));
    PageParser {
        key: key("pages api parser"),
        name: "pixiv artwork pages api parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: Vec::new(),
        content_parsers: vec![ContentParser {
            name: "pages".into(),
            kind: ContentKind::Urls {
                url_type: URL_DESIRED,
                priority: 50,
            },
            formula: Formula::json(rules),
        }],
        example_urls: vec![format!("{}/ajax/illust/123456789/pages", site.base())],
    }
}

/// A sub parser that turns one artwork id (the whole sub-document) into
/// the artwork page url the runner then fetches.
fn id_to_artwork_sub_parser(site: &Site, name: &str) -> PageParser {
    PageParser {
        key: key(&format!("{name} sub parser")),
        name: name.into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: Vec::new(),
        content_parsers: vec![ContentParser {
            name: "artwork url".into(),
            kind: ContentKind::Urls {
                url_type: URL_DESIRED,
                priority: 50,
            },
            formula: Formula::json(Vec::new()).with_processor(artwork_url_from_id(site)),
        }],
        example_urls: Vec::new(),
    }
}

/// Profile: the ids under `illusts` and `manga`, newest (largest) first.
fn profile_parser(site: &Site) -> PageParser {
    let newest_first = {
        let mut p = StringProcessor::default();
        p.steps.push(Step::Sorter(StringSorter {
            sort_type: SORT_HUMAN,
            asc: false,
            regex: None,
        }));
        p
    };
    let subsidiary = |section: &str| Subsidiary {
        formula: Formula {
            kind: FormulaKind::Json(JsonFormula {
                rules: keys(&["body", section]),
                content_to_fetch: JSON_CONTENT_DICT_KEYS,
            }),
            name: section.into(),
            processor: newest_first.clone(),
        },
        sort_by_source_time: false,
        parser: id_to_artwork_sub_parser(site, &format!("profile {section}")),
    };
    PageParser {
        key: key("profile api parser"),
        name: "pixiv user profile api parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: vec![subsidiary("illusts"), subsidiary("manga")],
        content_parsers: Vec::new(),
        example_urls: vec![format!("{}/ajax/user/11/profile/all", site.base())],
    }
}

/// Tag search: `body.illustManga.data[]`, each with an `id`.
fn search_parser(site: &Site) -> PageParser {
    let mut rules = keys(&["body", "illustManga", "data"]);
    rules.push(JsonRule::AllItems);
    PageParser {
        key: key("search api parser"),
        name: "pixiv tag search api parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: vec![Subsidiary {
            formula: Formula {
                kind: FormulaKind::Json(JsonFormula {
                    rules,
                    content_to_fetch: JSON_CONTENT_JSON,
                }),
                name: "results".into(),
                processor: StringProcessor::default(),
            },
            sort_by_source_time: false,
            parser: PageParser {
                key: key("search result sub parser"),
                name: "search result".into(),
                pre_converter: converter(Vec::new()),
                subsidiaries: Vec::new(),
                content_parsers: vec![ContentParser {
                    name: "artwork url".into(),
                    kind: ContentKind::Urls {
                        url_type: URL_DESIRED,
                        priority: 50,
                    },
                    formula: Formula::json(keys(&["id"]))
                        .with_processor(artwork_url_from_id(site)),
                }],
                example_urls: Vec::new(),
            },
        }],
        content_parsers: Vec::new(),
        example_urls: vec![format!(
            "{}/ajax/search/artworks/landscape?word=landscape&{SEARCH_QUERY}",
            site.base()
        )],
    }
}

const SEARCH_QUERY: &str = "order=date_d&mode=all&p=1&s_mode=s_tag&type=all&lang=en";

/// The pixiv definitions for the real site.
pub fn pixiv() -> DownloaderSet {
    pixiv_at(&Site::real())
}

/// The pixiv definitions pointed at `site`.
pub fn pixiv_at(site: &Site) -> DownloaderSet {
    let mut set = DownloaderSet::default();
    let www = site.base();
    // In lookups the scheme is whatever the user pasted.
    let scheme = "https?";

    // Artwork pages, three spellings, all looked up through the ajax API.
    let api_lookup = converter(vec![Conversion::RegexSub {
        pattern: format!(r"^{scheme}://[^/]+/(?:en/)?artworks/(\d+).*$"),
        repl: format!("{www}/ajax/illust/\\1"),
    }]);
    let mut artwork = url_class(site, "artwork page", URL_TYPE_POST, &format!("{www}/artworks/123456789"));
    artwork.path_components = vec![(fixed("artworks"), None), (numeric(), None)];
    artwork.api_lookup_converter = api_lookup.clone();
    let mut artwork_en = url_class(site, "artwork page (en)", URL_TYPE_POST, &format!("{www}/en/artworks/123456789"));
    artwork_en.path_components = vec![(fixed("en"), None), (fixed("artworks"), None), (numeric(), None)];
    artwork_en.api_lookup_converter = api_lookup;
    let mut artwork_old = url_class(
        site,
        "artwork page (old format)",
        URL_TYPE_POST,
        &format!("{www}/member_illust.php?mode=medium&illust_id=123456789"),
    );
    artwork_old.path_components = vec![(fixed("member_illust.php"), None)];
    artwork_old.parameters = vec![param("mode", fixed("medium"), None), param("illust_id", numeric(), None)];
    artwork_old.api_lookup_converter = converter(vec![Conversion::RegexSub {
        pattern: format!(r"^{scheme}://[^/]+/member_illust\.php\?.*illust_id=(\d+).*$"),
        repl: format!("{www}/ajax/illust/\\1"),
    }]);
    let mut artwork_api = url_class(site, "artwork api", URL_TYPE_POST, &format!("{www}/ajax/illust/123456789"));
    artwork_api.path_components = vec![(fixed("ajax"), None), (fixed("illust"), None), (numeric(), None)];
    artwork_api.should_be_associated_with_files = false;
    let mut pages_api = url_class(site, "artwork pages api", URL_TYPE_POST, &format!("{www}/ajax/illust/123456789/pages"));
    pages_api.path_components = vec![
        (fixed("ajax"), None),
        (fixed("illust"), None),
        (numeric(), None),
        (fixed("pages"), None),
    ];
    pages_api.should_be_associated_with_files = false;
    pages_api.can_produce_multiple_files = true;

    // User pages (artist galleries), looked up through the profile API.
    let profile_lookup = converter(vec![Conversion::RegexSub {
        pattern: format!(r"^{scheme}://[^/]+/(?:en/)?users/(\d+).*$"),
        repl: format!("{www}/ajax/user/\\1/profile/all"),
    }]);
    let mut user = url_class(site, "user page", URL_TYPE_GALLERY, &format!("{www}/users/11"));
    user.path_components = vec![(fixed("users"), None), (numeric(), None)];
    user.api_lookup_converter = profile_lookup.clone();
    user.should_be_associated_with_files = false;
    let mut user_en = url_class(site, "user page (en)", URL_TYPE_GALLERY, &format!("{www}/en/users/11"));
    user_en.path_components = vec![(fixed("en"), None), (fixed("users"), None), (numeric(), None)];
    user_en.api_lookup_converter = profile_lookup;
    user_en.should_be_associated_with_files = false;
    let mut profile_api = url_class(site, "user profile api", URL_TYPE_GALLERY, &format!("{www}/ajax/user/11/profile/all"));
    profile_api.path_components = vec![
        (fixed("ajax"), None),
        (fixed("user"), None),
        (numeric(), None),
        (fixed("profile"), None),
        (fixed("all"), None),
    ];
    profile_api.should_be_associated_with_files = false;

    // Tag search, paged by `p`.
    let mut tag_page = url_class(site, "tag search page", URL_TYPE_GALLERY, &format!("{www}/tags/landscape/artworks"));
    tag_page.path_components = vec![(fixed("tags"), None), (any(), None), (fixed("artworks"), None)];
    tag_page.should_be_associated_with_files = false;
    tag_page.api_lookup_converter = converter(vec![Conversion::RegexSub {
        pattern: format!(r"^{scheme}://[^/]+/(?:en/)?tags/([^/?#]+)/artworks.*$"),
        repl: format!("{www}/ajax/search/artworks/\\1?word=\\1&{SEARCH_QUERY}"),
    }]);
    let mut search_api = url_class(
        site,
        "tag search api",
        URL_TYPE_GALLERY,
        &format!("{www}/ajax/search/artworks/landscape?word=landscape&{SEARCH_QUERY}"),
    );
    search_api.path_components = vec![
        (fixed("ajax"), None),
        (fixed("search"), None),
        (fixed("artworks"), None),
        (any(), None),
    ];
    search_api.parameters = vec![
        param("word", any(), None),
        param("order", any(), Some("date_d")),
        param("mode", any(), Some("all")),
        param("p", numeric(), Some("1")),
        param("s_mode", any(), Some("s_tag")),
        param("type", any(), Some("all")),
        param("lang", any(), Some("en")),
    ];
    search_api.gallery_index_type = Some(GALLERY_INDEX_PARAMETER);
    search_api.gallery_index_identifier = Some(serde_json::Value::String("p".into()));
    search_api.should_be_associated_with_files = false;

    // Original images on the image host; they need a Referer.
    let mut file = url_class(
        site,
        "original image",
        URL_TYPE_FILE,
        &format!(
            "{}://{}/img-original/img/2024/01/02/03/04/05/123456789_p0.png",
            site.scheme, site.image_host
        ),
    );
    file.domain_mask = DomainMask::single(&site.image_host);
    file.path_components = vec![
        (fixed("img-original"), None),
        (fixed("img"), None),
        (numeric(), None),
        (numeric(), None),
        (numeric(), None),
        (numeric(), None),
        (numeric(), None),
        (numeric(), None),
        // `{id}_p0.png`, or since 2025 `{id}-{hash}_p0.png`.
        (regex(r"^\d+(?:-[0-9a-f]+)?_p\d+\.\w+$"), None),
    ];
    file.header_overrides = vec![("Referer".into(), REFERER.into())];

    let artwork_parser = artwork_parser(site);
    let pages_parser = pages_parser(site);
    let profile_parser = profile_parser(site);
    let search_parser = search_parser(site);
    set.link(&artwork_api.key, &artwork_parser.key);
    set.link(&pages_api.key, &pages_parser.key);
    set.link(&profile_api.key, &profile_parser.key);
    set.link(&search_api.key, &search_parser.key);
    for c in [
        artwork,
        artwork_en,
        artwork_old,
        artwork_api,
        pages_api,
        user,
        user_en,
        profile_api,
        tag_page,
        search_api,
        file,
    ] {
        set.add_url_class(c);
    }
    for p in [artwork_parser, pages_parser, profile_parser, search_parser] {
        set.add_parser(p);
    }
    set.add_gug(Gug {
        key: key("artist lookup"),
        name: "pixiv artist lookup".into(),
        url_template: format!("{www}/ajax/user/%id%/profile/all"),
        replacement_phrase: "%id%".into(),
        search_terms_separator: " ".into(),
        initial_search_text: "artist id (the number in pixiv.net/users/...)".into(),
        example_search_text: "11".into(),
    });
    set.add_gug(Gug {
        key: key("tag search"),
        name: "pixiv tag search".into(),
        url_template: format!("{www}/ajax/search/artworks/%tags%?word=%tags%&{SEARCH_QUERY}"),
        replacement_phrase: "%tags%".into(),
        search_terms_separator: " ".into(),
        initial_search_text: "search tags".into(),
        example_search_text: "landscape".into(),
    });
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Plan;

    fn set() -> DownloaderSet {
        pixiv()
    }

    #[test]
    fn artwork_urls_look_up_the_ajax_api() {
        let s = set();
        for url in [
            "https://www.pixiv.net/artworks/123456789",
            "https://www.pixiv.net/en/artworks/123456789?x=1",
            "http://www.pixiv.net/member_illust.php?mode=medium&illust_id=123456789",
        ] {
            match s.plan(url).unwrap() {
                Plan::Parse { fetch_url, parser, .. } => {
                    assert_eq!(fetch_url, "https://www.pixiv.net/ajax/illust/123456789", "{url}");
                    assert_eq!(parser.name, "pixiv artwork api parser");
                }
                other => panic!("{url}: {other:?}"),
            }
        }
        assert_eq!(s.normalise("https://www.pixiv.net/artworks/123456789#x"), "https://www.pixiv.net/artworks/123456789");
    }

    #[test]
    fn user_and_tag_pages_are_galleries() {
        let s = set();
        match s.plan("https://www.pixiv.net/users/11/artworks").unwrap() {
            Plan::Parse { fetch_url, parser, class } => {
                assert_eq!(fetch_url, "https://www.pixiv.net/ajax/user/11/profile/all");
                assert_eq!(parser.name, "pixiv user profile api parser");
                assert!(class.is_gallery());
            }
            other => panic!("{other:?}"),
        }
        match s.plan("https://www.pixiv.net/tags/landscape/artworks?s_mode=s_tag").unwrap() {
            Plan::Parse { fetch_url, parser, .. } => {
                assert!(fetch_url.starts_with("https://www.pixiv.net/ajax/search/artworks/landscape?"), "{fetch_url}");
                assert!(fetch_url.contains("word=landscape"));
                assert_eq!(parser.name, "pixiv tag search api parser");
            }
            other => panic!("{other:?}"),
        }
        let api_url = "https://www.pixiv.net/ajax/search/artworks/landscape?word=landscape&order=date_d&mode=all&p=1&s_mode=s_tag&type=all&lang=en";
        let api = s.url_class_for(api_url).unwrap();
        let next = api.next_gallery_page(api_url).unwrap();
        assert!(next.contains("p=2"), "{next}");
        let gug = s.gug_by_name("pixiv artist lookup").unwrap();
        assert_eq!(gug.generate("11").unwrap(), "https://www.pixiv.net/ajax/user/11/profile/all");
        let gug = s.gug_by_name("pixiv tag search").unwrap();
        let u = gug.generate("blue sky").unwrap();
        assert!(u.contains("artworks/blue%20sky?") && u.contains("word=blue%20sky"), "{u}");
        assert!(matches!(s.plan(&u).unwrap(), Plan::Parse { .. }));
    }

    #[test]
    fn image_host_matches_with_a_referer() {
        let s = set();
        for url in [
            "https://i.pximg.net/img-original/img/2024/01/02/03/04/05/123456789_p1.jpg",
            "https://i.pximg.net/img-original/img/2026/12/02/10/39/19/152741802-188fb7162e8c233ac188b38e_p0.png",
        ] {
            match s.plan(url).unwrap() {
                Plan::File { class } => {
                    assert_eq!(class.header_overrides, vec![("Referer".to_string(), REFERER.to_string())], "{url}");
                }
                other => panic!("{url}: {other:?}"),
            }
        }
    }

    #[test]
    fn artwork_parser_reads_tags_pages_and_vetoes_ugoira() {
        let s = set();
        let parser = s.parser_by_key(&key("artwork api parser")).unwrap();
        let json = r#"{"error":false,"message":"","body":{"illustId":"123456789","illustTitle":"Sky","illustType":1,"createDate":"2024-01-02T03:04:05+09:00","urls":{"original":"https://i.pximg.net/img-original/img/2024/01/02/03/04/05/123456789_p0.png"},"tags":{"tags":[{"tag":"風景","translation":{"en":"landscape"}},{"tag":"オリジナル"}]},"userId":"11","userName":"artist","pageCount":3,"description":"<p>hello</p>","xRestrict":0,"aiType":1}}"#;
        let posts = s.parse(parser, "https://www.pixiv.net/ajax/illust/123456789", json).unwrap();
        assert_eq!(posts.len(), 1);
        let p = &posts[0];
        assert_eq!(p.urls(&[URL_DESIRED], true), vec!["https://i.pximg.net/img-original/img/2024/01/02/03/04/05/123456789_p0.png"]);
        assert_eq!(p.urls(&[URL_SUB_GALLERY], true), vec!["https://www.pixiv.net/ajax/illust/123456789/pages"]);
        assert_eq!(p.urls(&[URL_SOURCE], false), vec!["https://www.pixiv.net/artworks/123456789"]);
        let tags = p.tags();
        for t in ["風景", "landscape", "オリジナル", "creator:artist", "pixiv artist id:11", "pixiv id:123456789", "title:sky", "rating:all ages"] {
            assert!(tags.contains(&t.to_string()), "{t} missing from {tags:?}");
        }
        assert!(!tags.iter().any(|t| t.contains("ai generated")), "{tags:?}");
        assert_eq!(p.notes(), vec![("pixiv description".to_string(), "<p>hello</p>".to_string())]);
        assert_eq!(p.timestamp(0), Some(1_704_132_245));

        let ai = json.replace(r#""aiType":1"#, r#""aiType":2"#);
        let posts = s.parse(parser, "https://www.pixiv.net/ajax/illust/123456789", &ai).unwrap();
        assert!(posts[0].tags().contains(&"meta:ai generated".to_string()));

        let ugoira = json.replace(r#""illustType":1"#, r#""illustType":2"#);
        let err = s.parse(parser, "https://www.pixiv.net/ajax/illust/123456789", &ugoira).unwrap_err();
        assert!(matches!(err, crate::DownloaderError::Veto(_)), "{err}");

        let pages = s.parser_by_key(&key("pages api parser")).unwrap();
        let json = r#"{"error":false,"body":[{"urls":{"original":"https://i.pximg.net/img-original/img/2024/01/02/03/04/05/123456789_p0.png"}},{"urls":{"original":"https://i.pximg.net/img-original/img/2024/01/02/03/04/05/123456789_p1.png"}}]}"#;
        let posts = s.parse(pages, "https://www.pixiv.net/ajax/illust/123456789/pages", json).unwrap();
        assert_eq!(posts[0].urls(&[URL_DESIRED], true).len(), 2);
    }

    #[test]
    fn profile_and_search_parsers_yield_artwork_urls_newest_first() {
        let s = set();
        let profile = s.parser_by_key(&key("profile api parser")).unwrap();
        let json = r#"{"error":false,"body":{"illusts":{"999":null,"1000":null,"5":null},"manga":{"77":null},"novels":[]}}"#;
        let posts = s.parse(profile, "https://www.pixiv.net/ajax/user/11/profile/all", json).unwrap();
        let urls: Vec<String> = posts.iter().flat_map(|p| p.urls(&[URL_DESIRED], true)).collect();
        assert_eq!(
            urls,
            vec![
                "https://www.pixiv.net/artworks/1000",
                "https://www.pixiv.net/artworks/999",
                "https://www.pixiv.net/artworks/5",
                "https://www.pixiv.net/artworks/77",
            ]
        );
        // A user with nothing in a section: pixiv sends an empty list there.
        let json = r#"{"error":false,"body":{"illusts":[],"manga":{"77":null}}}"#;
        let posts = s.parse(profile, "https://www.pixiv.net/ajax/user/11/profile/all", json).unwrap();
        assert_eq!(posts.len(), 1);

        let search = s.parser_by_key(&key("search api parser")).unwrap();
        let json = r#"{"error":false,"body":{"illustManga":{"data":[{"id":"300","title":"a"},{"id":"200","title":"b"}],"total":2}}}"#;
        let posts = s.parse(search, "https://www.pixiv.net/ajax/search/artworks/x?word=x&p=1", json).unwrap();
        let urls: Vec<String> = posts.iter().flat_map(|p| p.urls(&[URL_DESIRED], true)).collect();
        assert_eq!(urls, vec!["https://www.pixiv.net/artworks/300", "https://www.pixiv.net/artworks/200"]);
    }

    #[test]
    fn a_local_site_gets_the_same_objects() {
        let s = pixiv_at(&Site::local("127.0.0.1:9"));
        match s.plan("http://127.0.0.1:9/artworks/5").unwrap() {
            Plan::Parse { fetch_url, .. } => assert_eq!(fetch_url, "http://127.0.0.1:9/ajax/illust/5"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            s.plan("http://127.0.0.1:9/img-original/img/2024/01/02/03/04/05/5_p0.png").unwrap(),
            Plan::File { .. }
        ));
        assert_eq!(
            s.gug_by_name("pixiv artist lookup").unwrap().generate("11").unwrap(),
            "http://127.0.0.1:9/ajax/user/11/profile/all"
        );
    }
}
