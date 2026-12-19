//! Built-in definitions for Inkbunny (inkbunny.net), against its API
//! (<https://wiki.inkbunny.net/wiki/API>, read 2026-12-18). Written from
//! that page; not yet run against the site.
//!
//! Every call needs a session id, `sid`. It goes in the network settings
//! as a query parameter for `inkbunny.net`, and the fetcher appends it to
//! every request there (as rule34.xxx's key is). It comes from
//! `https://inkbunny.net/api_login.php?username=…&password=…` once the
//! account's "Enable API Access" setting is on, and "typically remain[s]
//! valid for several days after [its] last use", so a subscription that
//! checks more often than that keeps it. What it may see is what the
//! account may see.
//!
//! Shapes used:
//! - `api_search.php?username=…&submissions_per_page=100&page=N` (or
//!   `text=…`): `submissions[]`, each with a `submission_id`. A new search
//!   is run for each page asked for, which the page allows.
//! - `api_submissions.php?submission_ids=N&show_description=yes`:
//!   `submissions[]` of one, with `files[].file_url_full` (every file of
//!   the submission), `keywords[].keyword_name`, `username`, `title`,
//!   `rating_name`, `create_datetime` and `description`.
//! - An error is `{"error_code": N, "error_message": "…"}` in place of
//!   those (2: the sid is not valid or has run out); it vetoes the page so
//!   the job says so, where an empty list would read as "nothing new".

use crate::engine::DownloaderSet;
use crate::gug::Gug;
use crate::parser::{
    ContentKind, ContentParser, Formula, FormulaKind, JSON_CONTENT_JSON, JsonFormula, JsonRule,
    PageParser, StringMatchSpec, Subsidiary, URL_DESIRED, URL_SOURCE,
};
use crate::strings::{Conversion, MatchType, Step, StringConverter, StringMatch, StringProcessor};
use crate::url_class::{
    DomainMask, GALLERY_INDEX_PARAMETER, Parameter, URL_TYPE_FILE, URL_TYPE_GALLERY,
    URL_TYPE_POST, UrlClass,
};

pub const HOST: &str = "inkbunny.net";
/// The files' hosts are under this (`tx.ib.metapix.net` and the like).
pub const FILE_DOMAIN: &str = "metapix.net";
const BASE: &str = "https://inkbunny.net";

fn key(what: &str) -> String {
    use sha2::Digest;
    let h = sha2::Sha256::digest(format!("hyrust builtin inkbunny {what}").as_bytes());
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

fn processor(conversions: Vec<Conversion>) -> StringProcessor {
    let mut p = StringProcessor::default();
    p.steps.push(Step::Converter(converter(conversions)));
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
        name: format!("inkbunny {name}"),
        url_type,
        preferred_scheme: "https".into(),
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

/// `list[].field` under the object at hand.
fn each(list: &str, field: &str) -> Vec<JsonRule> {
    vec![JsonRule::DictKey(fixed(list)), JsonRule::AllItems, JsonRule::DictKey(fixed(field))]
}

/// The API's answer was an error (`error_message` is there): the page is
/// vetoed under this name, which is what the job then says.
fn refused() -> ContentParser {
    ContentParser {
        name: "inkbunny answered with an error: the sid in the network settings (query parameter \"sid\" for inkbunny.net) is missing or has run out".into(),
        kind: ContentKind::Veto {
            veto_if_matches: true,
            string_match: StringMatchSpec(any()),
        },
        formula: Formula::json(keys(&["error_message"])),
    }
}

/// The submissions of an answer, each handed to `parser`.
fn submissions(parser: PageParser) -> Subsidiary {
    Subsidiary {
        formula: Formula {
            kind: FormulaKind::Json(JsonFormula {
                rules: vec![JsonRule::DictKey(fixed("submissions")), JsonRule::AllItems],
                content_to_fetch: JSON_CONTENT_JSON,
            }),
            name: "submissions".into(),
            processor: StringProcessor::default(),
        },
        sort_by_source_time: false,
        parser,
    }
}

fn page_of_id() -> StringProcessor {
    processor(vec![Conversion::PrependText(format!("{BASE}/s/"))])
}

/// `2010-03-03 13:28:34.862588+00` (the server's time with its offset).
fn posted() -> StringProcessor {
    processor(vec![
        Conversion::RegexSub { pattern: r"\.\d+".into(), repl: String::new() },
        Conversion::RegexSub { pattern: r"([+-]\d\d)$".into(), repl: "\\1:00".into() },
        Conversion::DateparserDecode,
    ])
}

/// One submission of `api_submissions.php`: every file it has is one post.
fn submission_parser() -> PageParser {
    PageParser {
        key: key("submission sub parser"),
        name: "submission".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: Vec::new(),
        content_parsers: vec![
            ContentParser {
                name: "files".into(),
                kind: ContentKind::Urls { url_type: URL_DESIRED, priority: 50 },
                formula: Formula::json(each("files", "file_url_full")),
            },
            ContentParser {
                name: "submission page".into(),
                kind: ContentKind::Urls { url_type: URL_SOURCE, priority: 50 },
                formula: Formula::json(keys(&["submission_id"])).with_processor(page_of_id()),
            },
            ContentParser {
                name: "keywords".into(),
                kind: ContentKind::Tags { namespace: None },
                formula: Formula::json(each("keywords", "keyword_name")),
            },
            ContentParser {
                name: "artist".into(),
                kind: ContentKind::Tags { namespace: Some("creator".into()) },
                formula: Formula::json(keys(&["username"])),
            },
            ContentParser {
                name: "title".into(),
                kind: ContentKind::Tags { namespace: Some("title".into()) },
                formula: Formula::json(keys(&["title"])),
            },
            ContentParser {
                name: "rating".into(),
                kind: ContentKind::Tags { namespace: Some("rating".into()) },
                formula: Formula::json(keys(&["rating_name"])),
            },
            ContentParser {
                name: "submission id".into(),
                kind: ContentKind::Tags { namespace: Some("inkbunny id".into()) },
                formula: Formula::json(keys(&["submission_id"])),
            },
            ContentParser {
                name: "posted".into(),
                kind: ContentKind::Timestamp(0),
                formula: Formula::json(keys(&["create_datetime"])).with_processor(posted()),
            },
            ContentParser {
                name: "description".into(),
                kind: ContentKind::Notes("inkbunny description".into()),
                formula: Formula::json(keys(&["description"])),
            },
        ],
        example_urls: Vec::new(),
    }
}

fn submissions_parser() -> PageParser {
    PageParser {
        key: key("submissions api parser"),
        name: "inkbunny submission api parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: vec![submissions(submission_parser())],
        content_parsers: vec![refused()],
        example_urls: vec![format!("{BASE}/api_submissions.php?show_description=yes&submission_ids=1234567")],
    }
}

/// A page of `api_search.php`: each submission found is a post that leads
/// to its page (and so to `api_submissions.php`).
fn search_parser() -> PageParser {
    PageParser {
        key: key("search api parser"),
        name: "inkbunny search api parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: vec![submissions(PageParser {
            key: key("found sub parser"),
            name: "found".into(),
            pre_converter: converter(Vec::new()),
            subsidiaries: Vec::new(),
            content_parsers: vec![ContentParser {
                name: "submission".into(),
                kind: ContentKind::Urls { url_type: URL_DESIRED, priority: 50 },
                formula: Formula::json(keys(&["submission_id"])).with_processor(page_of_id()),
            }],
            example_urls: Vec::new(),
        })],
        content_parsers: vec![refused()],
        example_urls: vec![format!("{BASE}/api_search.php?page=1&submissions_per_page=100&username=someone")],
    }
}

/// A search class of `api_search.php`, told from the others by the one
/// parameter it must have (`username`, `text`).
fn search_class(name: &str, by: &str, example: &str) -> UrlClass {
    let mut c = url_class(HOST, name, URL_TYPE_GALLERY, &format!("{BASE}/api_search.php?page=1&submissions_per_page=100&{by}={example}"));
    c.path_components = vec![(fixed("api_search.php"), None)];
    c.parameters = vec![param(by, any(), None), param("submissions_per_page", numeric(), Some("100")), param("page", numeric(), Some("1"))];
    c.gallery_index_type = Some(GALLERY_INDEX_PARAMETER);
    c.gallery_index_identifier = Some(serde_json::Value::String("page".into()));
    c.should_be_associated_with_files = false;
    c
}

pub fn inkbunny() -> DownloaderSet {
    let mut set = DownloaderSet::default();

    // A submission's page (`/s/123`, `/s/123-p2-` for its second file) -> the API by id.
    let mut page = url_class(HOST, "submission page", URL_TYPE_POST, &format!("{BASE}/s/1234567"));
    page.path_components = vec![(fixed("s"), None), (regex(r"^\d+(-.*)?$"), None)];
    page.can_produce_multiple_files = true;
    page.api_lookup_converter = converter(vec![Conversion::RegexSub {
        pattern: r"^https?://[^/]+/s/(\d+).*$".into(),
        repl: format!("{BASE}/api_submissions.php?submission_ids=\\1&show_description=yes"),
    }]);
    let mut page_api = url_class(HOST, "submission api", URL_TYPE_POST, &format!("{BASE}/api_submissions.php?show_description=yes&submission_ids=1234567"));
    page_api.path_components = vec![(fixed("api_submissions.php"), None)];
    page_api.parameters = vec![param("submission_ids", numeric(), None), param("show_description", fixed("yes"), Some("yes"))];
    page_api.can_produce_multiple_files = true;
    page_api.should_be_associated_with_files = false;

    // An artist's gallery page -> the search API by name.
    let mut gallery = url_class(HOST, "gallery page", URL_TYPE_GALLERY, &format!("{BASE}/gallery/someone"));
    gallery.path_components = vec![(fixed("gallery"), None), (any(), None)];
    gallery.should_be_associated_with_files = false;
    gallery.api_lookup_converter = converter(vec![Conversion::RegexSub {
        pattern: r"^https?://[^/]+/gallery/([^/?#]+).*$".into(),
        repl: format!("{BASE}/api_search.php?username=\\1&submissions_per_page=100&page=1"),
    }]);
    let by_artist = search_class("artist search api", "username", "someone");
    let by_text = search_class("keyword search api", "text", "blue+sky");

    // Files: the file hosts, and Inkbunny's own for what is not public.
    // The API page asks for Inkbunny as the referrer on both.
    let referer = vec![("Referer".to_string(), format!("{BASE}/"))];
    let mut file = url_class(FILE_DOMAIN, "file", URL_TYPE_FILE, "https://tx.ib.metapix.net/files/full/1234/1234567_someone_picture.png");
    file.domain_mask = DomainMask {
        raw_domains: vec![FILE_DOMAIN.into()],
        domain_regexes: Vec::new(),
        match_subdomains: true,
        keep_matched_subdomains: true,
    };
    file.path_components = vec![(fixed("files"), None), (any(), None), (any(), None), (any(), None)];
    file.header_overrides = referer.clone();
    let mut private = url_class(HOST, "private file", URL_TYPE_FILE, &format!("{BASE}/private_files/full/1234/1234567_someone_picture.png"));
    private.path_components = vec![(fixed("private_files"), None), (any(), None), (any(), None), (any(), None)];
    private.header_overrides = referer;

    let submissions_parser = submissions_parser();
    let search_parser = search_parser();
    set.link(&page_api.key, &submissions_parser.key);
    set.link(&by_artist.key, &search_parser.key);
    set.link(&by_text.key, &search_parser.key);
    for c in [page, page_api, gallery, by_artist, by_text, file, private] {
        set.add_url_class(c);
    }
    set.add_parser(submissions_parser);
    set.add_parser(search_parser);
    set.add_gug(Gug {
        key: key("artist lookup"),
        name: "inkbunny artist lookup".into(),
        url_template: format!("{BASE}/api_search.php?username=%username%&submissions_per_page=100&page=1"),
        replacement_phrase: "%username%".into(),
        search_terms_separator: " ".into(),
        initial_search_text: "artist name (as in inkbunny.net/...)".into(),
        example_search_text: "someone".into(),
    });
    set.add_gug(Gug {
        key: key("keyword search"),
        name: "inkbunny keyword search".into(),
        url_template: format!("{BASE}/api_search.php?text=%text%&submissions_per_page=100&page=1"),
        replacement_phrase: "%text%".into(),
        search_terms_separator: "+".into(),
        initial_search_text: "keywords".into(),
        example_search_text: "blue sky".into(),
    });
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Plan;

    #[test]
    fn pages_look_up_the_api_and_searches_page_by_page() {
        let s = inkbunny();
        for url in ["https://inkbunny.net/s/1234567", "https://inkbunny.net/s/1234567-p2-#pictop"] {
            match s.plan(url).unwrap() {
                Plan::Parse { fetch_url, parser, .. } => {
                    assert!(fetch_url.starts_with("https://inkbunny.net/api_submissions.php?") && fetch_url.contains("submission_ids=1234567") && fetch_url.contains("show_description=yes"), "{url}: {fetch_url}");
                    assert_eq!(parser.name, "inkbunny submission api parser");
                }
                other => panic!("{url}: {other:?}"),
            }
        }
        match s.plan("https://inkbunny.net/gallery/Someone/2/abcdef").unwrap() {
            Plan::Parse { fetch_url, class, parser } => {
                assert!(fetch_url.contains("username=Someone") && fetch_url.contains("page=1"), "{fetch_url}");
                assert!(class.is_gallery());
                assert_eq!(parser.name, "inkbunny search api parser");
            }
            other => panic!("{other:?}"),
        }
        for (gug, query, has) in [("inkbunny artist lookup", "someone", "username=someone"), ("inkbunny keyword search", "blue sky", "text=blue")] {
            let u = s.gug_by_name(gug).unwrap().generate(query).unwrap();
            assert!(u.contains(has), "{u}");
            let class = s.url_class_for(&u).unwrap();
            assert!(class.is_gallery(), "{u}");
            let next = class.next_gallery_page(&u).unwrap();
            assert!(next.contains("page=2") && next.contains(has), "{next}");
            assert!(matches!(s.plan(&u).unwrap(), Plan::Parse { .. }));
        }
        for file in ["https://tx.ib.metapix.net/files/full/1234/1234567_someone_picture.png", "https://inkbunny.net/private_files/full/0/51_fred_somepic.jpg"] {
            match s.plan(file).unwrap() {
                Plan::File { class } => assert_eq!(class.header_overrides[0].0, "Referer", "{file}"),
                other => panic!("{file}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_search_page_lists_submissions_and_an_error_is_not_an_empty_page() {
        let s = inkbunny();
        let parser = s.parser_by_key(&key("search api parser")).unwrap();
        let url = "https://inkbunny.net/api_search.php?username=someone&submissions_per_page=100&page=1";
        let json = r#"{"sid":"x","results_count_all":"2","results_count_thispage":2,"pages_count":1,"page":1,"submissions":[{"submission_id":"12","title":"a","username":"someone"},{"submission_id":"11","title":"b","username":"someone"}]}"#;
        let posts = s.parse(parser, url, json).unwrap();
        let urls: Vec<String> = posts.iter().flat_map(|p| p.urls(&[URL_DESIRED], true)).collect();
        assert_eq!(urls, vec!["https://inkbunny.net/s/12", "https://inkbunny.net/s/11"]);
        // the end of the walk
        let none = s.parse(parser, url, r#"{"sid":"x","results_count_all":"2","pages_count":1,"page":2,"submissions":[]}"#).unwrap();
        assert!(none.is_empty());
        // a sid that has run out
        let err = s.parse(parser, url, r#"{"error_code":2,"error_message":"Invalid Session ID sent as variable 'sid'."}"#).unwrap_err();
        assert!(matches!(err, crate::DownloaderError::Veto(_)), "{err}");
        assert!(err.to_string().contains("sid"), "{err}");
    }

    #[test]
    fn a_submission_gives_every_file_with_its_tags() {
        let s = inkbunny();
        let parser = s.parser_by_key(&key("submissions api parser")).unwrap();
        let url = "https://inkbunny.net/api_submissions.php?submission_ids=12&show_description=yes";
        let json = r#"{"sid":"x","results_count":1,"submissions":[{"submission_id":"12","title":"Harbour at Dawn","username":"Someone","user_id":"7","create_datetime":"2010-03-03 13:28:34.862588+00","rating_id":"0","rating_name":"General","pagecount":"2","description":"Two [b]boats[/b].","keywords":[{"keyword_id":"1","keyword_name":"boat","contributed":"f","submissions_count":"5"},{"keyword_id":"2","keyword_name":"blue sky","contributed":"f","submissions_count":"9"}],"files":[{"file_id":"31","file_name":"31_someone_a.png","file_url_full":"https://tx.ib.metapix.net/files/full/0/31_someone_a.png","file_url_screen":"https://tx.ib.metapix.net/files/screen/0/31_someone_a.png","submission_file_order":"0","full_file_md5":"0123456789abcdef0123456789abcdef"},{"file_id":"32","file_name":"32_someone_b.png","file_url_full":"https://tx.ib.metapix.net/files/full/0/32_someone_b.png","submission_file_order":"1"}]}]}"#;
        let posts = s.parse(parser, url, json).unwrap();
        assert_eq!(posts.len(), 1);
        let p = &posts[0];
        assert_eq!(p.urls(&[URL_DESIRED], true), vec!["https://tx.ib.metapix.net/files/full/0/31_someone_a.png", "https://tx.ib.metapix.net/files/full/0/32_someone_b.png"]);
        assert_eq!(p.urls(&[URL_SOURCE], false), vec!["https://inkbunny.net/s/12"]);
        let tags = p.tags();
        for t in ["boat", "blue sky", "creator:someone", "title:harbour at dawn", "rating:general", "inkbunny id:12"] {
            assert!(tags.contains(&t.to_string()), "{t} missing from {tags:?}");
        }
        assert_eq!(p.timestamp(0), Some(1_267_622_914));
        assert_eq!(p.notes()[0].0, "inkbunny description");
        let err = s.parse(parser, url, r#"{"error_code":2,"error_message":"Invalid Session ID sent as variable 'sid'."}"#).unwrap_err();
        assert!(matches!(err, crate::DownloaderError::Veto(_)), "{err}");
    }
}
