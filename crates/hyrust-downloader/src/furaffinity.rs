//! Built-in definitions for Fur Affinity (furaffinity.net), which has no
//! API: pages are HTML. The site sits behind Cloudflare, so FlareSolverr
//! is usually needed, and adult submissions need the account's `a` and `b`
//! cookies, delivered like any other site's.
//!
//! Markup used (current site, 2026):
//! - gallery `/gallery/{user}/{page}/`: `<figure id="sid-N"> … <a href="/view/N/">`,
//!   an empty page ending the walk.
//! - view `/view/{id}/`: the `Download` link to `d.furaffinity.net`, or the
//!   full-view image's `data-fullview-src`; `div.submission-title h2`;
//!   `a.tag-block[data-tag-name]`; `span.popup_date[data-time]` (unix
//!   seconds); `div.submission-description`; the artist from the user link
//!   under `div.submission-id-sub-container` or
//!   `div.submission-description-artist`.

use crate::engine::DownloaderSet;
use crate::gug::Gug;
use crate::html::{CONTENT_ATTRIBUTE, CONTENT_HTML, CONTENT_STRING, HtmlFormula, HtmlRule, RULE_DESCENDING};
use crate::parser::{
    ContentKind, ContentParser, Formula, FormulaKind, PageParser, Subsidiary, URL_DESIRED,
};
use crate::strings::{Conversion, MatchType, Step, StringConverter, StringMatch, StringProcessor};
use crate::url_class::{
    DomainMask, GALLERY_INDEX_PATH_COMPONENT, URL_TYPE_FILE, URL_TYPE_GALLERY,
    URL_TYPE_POST, UrlClass,
};

#[derive(Clone, Debug)]
pub struct Site {
    pub scheme: String,
    /// `www.furaffinity.net`
    pub host: String,
    /// `d.furaffinity.net`
    pub file_host: String,
}

impl Site {
    pub fn real() -> Self {
        Self {
            scheme: "https".into(),
            host: "www.furaffinity.net".into(),
            file_host: "d.furaffinity.net".into(),
        }
    }

    pub fn local(host_port: &str) -> Self {
        Self {
            scheme: "http".into(),
            host: host_port.into(),
            file_host: host_port.into(),
        }
    }

    fn base(&self) -> String {
        format!("{}://{}", self.scheme, self.host)
    }
}

fn key(what: &str) -> String {
    use sha2::Digest;
    let h = sha2::Sha256::digest(format!("hyrust builtin furaffinity {what}").as_bytes());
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

fn url_class(site: &Site, host: &str, name: &str, url_type: u8, example: &str) -> UrlClass {
    UrlClass {
        key: key(name),
        name: format!("furaffinity {name}"),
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

/// Descend to every `tag` with the given attributes (class matches one of
/// the element's classes).
fn descend(tag: &str, attributes: &[(&str, &str)]) -> HtmlRule {
    HtmlRule {
        rule_type: RULE_DESCENDING,
        tag_name: Some(tag.into()),
        attributes: attributes.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        index: None,
        depth: None,
        test_string: false,
        string_match: any(),
    }
}

fn first(mut rule: HtmlRule) -> HtmlRule {
    rule.index = Some(0);
    rule
}

fn with_text(mut rule: HtmlRule, text: &str) -> HtmlRule {
    rule.test_string = true;
    rule.string_match = fixed(text);
    rule
}

fn html_string(rules: Vec<HtmlRule>) -> Formula {
    Formula {
        kind: FormulaKind::Html(HtmlFormula {
            rules,
            content_to_fetch: CONTENT_STRING,
            attribute_to_fetch: String::new(),
        }),
        name: String::new(),
        processor: StringProcessor::default(),
    }
}

fn html_attr(rules: Vec<HtmlRule>, attribute: &str) -> Formula {
    Formula {
        kind: FormulaKind::Html(HtmlFormula {
            rules,
            content_to_fetch: CONTENT_ATTRIBUTE,
            attribute_to_fetch: attribute.into(),
        }),
        name: String::new(),
        processor: StringProcessor::default(),
    }
}

fn prepend(text: &str) -> StringProcessor {
    let mut p = StringProcessor::default();
    p.steps
        .push(Step::Converter(converter(vec![Conversion::PrependText(text.into())])));
    p
}

/// `//d.furaffinity.net/...` -> `https://d.furaffinity.net/...`; absolute
/// urls pass through.
fn absolute(site: &Site) -> StringProcessor {
    let mut p = StringProcessor::default();
    p.steps.push(Step::Converter(converter(vec![
        Conversion::RegexSub {
            pattern: "^//".into(),
            repl: format!("{}://", site.scheme),
        },
        Conversion::RegexSub {
            pattern: "^/".into(),
            repl: format!("{}/", site.base()),
        },
    ])));
    p
}

fn view_parser(site: &Site) -> PageParser {
    let mut artist_from_link = StringProcessor::default();
    artist_from_link.steps.push(Step::Converter(converter(vec![Conversion::RegexSub {
        pattern: "^/user/([^/]+)/?$".into(),
        repl: "\\1".into(),
    }])));
    let mut posted = StringProcessor::default();
    posted
        .steps
        .push(Step::Converter(converter(vec![Conversion::DateparserDecode])));
    PageParser {
        key: key("view parser"),
        name: "furaffinity submission parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: Vec::new(),
        content_parsers: vec![
            ContentParser {
                name: "download link".into(),
                kind: ContentKind::Urls {
                    url_type: URL_DESIRED,
                    priority: 60,
                },
                formula: html_attr(vec![with_text(descend("a", &[]), "Download")], "href")
                    .with_processor(absolute(site)),
            },
            ContentParser {
                name: "full view image".into(),
                kind: ContentKind::Urls {
                    url_type: URL_DESIRED,
                    priority: 50,
                },
                formula: html_attr(vec![descend("img", &[("id", "submissionImg")])], "data-fullview-src")
                    .with_processor(absolute(site)),
            },
            ContentParser {
                name: "title".into(),
                kind: ContentKind::Tags {
                    namespace: Some("title".into()),
                },
                formula: html_string(vec![descend("div", &[("class", "submission-title")]), first(descend("h2", &[]))]),
            },
            ContentParser {
                name: "artist".into(),
                kind: ContentKind::Tags {
                    namespace: Some("creator".into()),
                },
                formula: html_attr(
                    vec![descend("div", &[("class", "submission-id-sub-container")]), first(descend("a", &[]))],
                    "href",
                )
                .with_processor(artist_from_link.clone()),
            },
            ContentParser {
                name: "artist (description block)".into(),
                kind: ContentKind::Tags {
                    namespace: Some("creator".into()),
                },
                formula: html_attr(
                    vec![descend("div", &[("class", "submission-description-artist")]), first(descend("a", &[]))],
                    "href",
                )
                .with_processor(artist_from_link),
            },
            ContentParser {
                name: "tags".into(),
                kind: ContentKind::Tags { namespace: None },
                formula: html_attr(vec![descend("a", &[("class", "tag-block")])], "data-tag-name"),
            },
            ContentParser {
                name: "posted".into(),
                kind: ContentKind::Timestamp(0),
                formula: html_attr(vec![first(descend("span", &[("class", "popup_date")]))], "data-time")
                    .with_processor(posted),
            },
            ContentParser {
                name: "description".into(),
                kind: ContentKind::Notes("furaffinity description".into()),
                formula: html_string(vec![first(descend("div", &[("class", "submission-description")]))]),
            },
        ],
        example_urls: vec![format!("{}/view/12345678/", site.base())],
    }
}

/// One post per `<figure>`: a subsidiary hands each figure's HTML to a
/// parser that reads its view link, so the gallery yields separate posts
/// (and the runner's file limit and dedupe apply per submission).
fn gallery_parser(site: &Site) -> PageParser {
    PageParser {
        key: key("gallery parser"),
        name: "furaffinity gallery parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: vec![Subsidiary {
            formula: Formula {
                kind: FormulaKind::Html(HtmlFormula {
                    rules: vec![descend("figure", &[])],
                    content_to_fetch: CONTENT_HTML,
                    attribute_to_fetch: String::new(),
                }),
                name: "figures".into(),
                processor: StringProcessor::default(),
            },
            sort_by_source_time: false,
            parser: PageParser {
                key: key("figure sub parser"),
                name: "figure".into(),
                pre_converter: converter(Vec::new()),
                subsidiaries: Vec::new(),
                content_parsers: vec![ContentParser {
                    name: "submission".into(),
                    kind: ContentKind::Urls {
                        url_type: URL_DESIRED,
                        priority: 50,
                    },
                    formula: html_attr(vec![first(descend("a", &[]))], "href").with_processor(prepend(&site.base())),
                }],
                example_urls: Vec::new(),
            },
        }],
        content_parsers: Vec::new(),
        example_urls: vec![format!("{}/gallery/someone/1/", site.base())],
    }
}

pub fn furaffinity() -> DownloaderSet {
    furaffinity_at(&Site::real())
}

pub fn furaffinity_at(site: &Site) -> DownloaderSet {
    let mut set = DownloaderSet::default();
    let www = site.base();

    let mut view = url_class(site, &site.host, "submission page", URL_TYPE_POST, &format!("{www}/view/12345678/"));
    view.path_components = vec![(fixed("view"), None), (numeric(), None)];
    let mut full = url_class(site, &site.host, "submission page (full)", URL_TYPE_POST, &format!("{www}/full/12345678/"));
    full.path_components = vec![(fixed("full"), None), (numeric(), None)];
    full.api_lookup_converter = converter(vec![Conversion::RegexSub {
        pattern: r"^(https?://[^/]+)/full/(\d+).*$".into(),
        repl: "\\1/view/\\2/".into(),
    }]);

    // Galleries and scraps page by the third path component.
    let mut gallery = url_class(site, &site.host, "gallery page", URL_TYPE_GALLERY, &format!("{www}/gallery/someone/1/"));
    gallery.path_components = vec![(fixed("gallery"), None), (any(), None), (numeric(), Some("1".into()))];
    gallery.gallery_index_type = Some(GALLERY_INDEX_PATH_COMPONENT);
    gallery.gallery_index_identifier = Some(serde_json::Value::from(2u64));
    gallery.should_be_associated_with_files = false;
    let mut scraps = url_class(site, &site.host, "scraps page", URL_TYPE_GALLERY, &format!("{www}/scraps/someone/1/"));
    scraps.path_components = vec![(fixed("scraps"), None), (any(), None), (numeric(), Some("1".into()))];
    scraps.gallery_index_type = Some(GALLERY_INDEX_PATH_COMPONENT);
    scraps.gallery_index_identifier = Some(serde_json::Value::from(2u64));
    scraps.should_be_associated_with_files = false;

    let mut file = url_class(site, &site.file_host, "file", URL_TYPE_FILE, &format!("{}://{}/art/someone/1700000000/1700000000.someone_picture.png", site.scheme, site.file_host));
    file.path_components = vec![(fixed("art"), None), (any(), None), (any(), None), (any(), None)];

    let view_parser = view_parser(site);
    let gallery_parser = gallery_parser(site);
    set.link(&view.key, &view_parser.key);
    set.link(&gallery.key, &gallery_parser.key);
    set.link(&scraps.key, &gallery_parser.key);
    for c in [view, full, gallery, scraps, file] {
        set.add_url_class(c);
    }
    set.add_parser(view_parser);
    set.add_parser(gallery_parser);
    set.add_gug(Gug {
        key: key("artist lookup"),
        name: "furaffinity artist lookup".into(),
        url_template: format!("{www}/gallery/%user%/1/"),
        replacement_phrase: "%user%".into(),
        search_terms_separator: " ".into(),
        initial_search_text: "artist name (as in furaffinity.net/user/...)".into(),
        example_search_text: "someone".into(),
    });
    set.add_gug(Gug {
        key: key("scraps lookup"),
        name: "furaffinity scraps lookup".into(),
        url_template: format!("{www}/scraps/%user%/1/"),
        replacement_phrase: "%user%".into(),
        search_terms_separator: " ".into(),
        initial_search_text: "artist name".into(),
        example_search_text: "someone".into(),
    });
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Plan;
    use crate::parser::URL_DESIRED;

    const VIEW: &str = r#"<html><body>
<div class="submission-title"><h2> Davey wolf howls </h2></div>
<img id="submissionImg" data-fullview-src="//d.furaffinity.net/art/someone/1796185264/1796185264.someone_image.png" src="//d.furaffinity.net/art/someone/1796185264/1796185264.someone_image.png">
<div class="submission-description-artist"><div><a href="/user/someone/"><strong>Someone</strong></a></div></div>
<div class="submission-id-sub-container"><a href="/user/someone/"><strong>Someone</strong></a></div>
<span class="popup_date" data-time="1796185047" title="December 2, 2026 12:17:27 AM">a minute ago</span>
<div class="submission-description">A <b>wolf</b> howls.</div>
<span class="tags"><span><a href="javascript:void(0);" data-tag-name="male" class="tag-block"></a><a href="/search/@keywords male">male</a></span>
<span><a href="javascript:void(0);" data-tag-name="wolf" class="tag-block"></a><a href="/search/@keywords wolf">wolf</a></span></span>
<div class="download"><a href="//d.furaffinity.net/art/someone/1796185264/1796185264.someone_image.png">Download</a></div>
</body></html>"#;

    #[test]
    fn urls_plan_and_galleries_page_by_path() {
        let s = furaffinity();
        for url in ["https://www.furaffinity.net/view/67221010/", "https://www.furaffinity.net/full/67221010/"] {
            match s.plan(url).unwrap() {
                Plan::Parse { fetch_url, parser, .. } => {
                    assert_eq!(fetch_url, "https://www.furaffinity.net/view/67221010/", "{url}");
                    assert_eq!(parser.name, "furaffinity submission parser");
                }
                other => panic!("{url}: {other:?}"),
            }
        }
        let g = "https://www.furaffinity.net/gallery/someone/1/";
        let class = s.url_class_for(g).unwrap();
        assert!(class.is_gallery());
        assert_eq!(class.next_gallery_page(g).unwrap(), "https://www.furaffinity.net/gallery/someone/2/");
        assert_eq!(s.gug_by_name("furaffinity artist lookup").unwrap().generate("someone").unwrap(), g);
        assert!(matches!(s.plan("https://d.furaffinity.net/art/someone/1796185264/1796185264.someone_image.png").unwrap(), Plan::File { .. }));
    }

    #[test]
    fn submission_page_parses() {
        let s = furaffinity();
        let parser = s.parser_by_key(&key("view parser")).unwrap();
        let p = &s.parse(parser, "https://www.furaffinity.net/view/1/", VIEW).unwrap()[0];
        assert_eq!(p.urls(&[URL_DESIRED], true), vec!["https://d.furaffinity.net/art/someone/1796185264/1796185264.someone_image.png"]);
        let tags = p.tags();
        for t in ["male", "wolf", "creator:someone", "title:davey wolf howls"] {
            assert!(tags.contains(&t.to_string()), "{t} missing from {tags:?}");
        }
        assert_eq!(tags.iter().filter(|t| t.starts_with("creator:")).count(), 1);
        assert_eq!(p.timestamp(0), Some(1_796_185_047));
        assert_eq!(p.notes()[0].0, "furaffinity description");
        assert!(p.notes()[0].1.contains("wolf howls"));
        // Without the download link the full-view image serves.
        let no_link = VIEW.replace(r#"<div class="download"><a href="//d.furaffinity.net/art/someone/1796185264/1796185264.someone_image.png">Download</a></div>"#, "");
        let p = &s.parse(parser, "https://www.furaffinity.net/view/1/", &no_link).unwrap()[0];
        assert_eq!(p.urls(&[URL_DESIRED], true).len(), 1);
    }

    #[test]
    fn gallery_page_lists_submissions() {
        let s = furaffinity();
        let parser = s.parser_by_key(&key("gallery parser")).unwrap();
        let html = r#"<section><figure id="sid-11" class="r-general t-image"><b><u><a href="/view/11/"><img src="//t.furaffinity.net/11@200-1.jpg"></a></u></b><figcaption><a href="/view/11/">t</a></figcaption></figure><figure id="sid-10" class="r-adult t-image"><b><u><a href="/view/10/"></a></u></b></figure></section>"#;
        let posts = s.parse(parser, "https://www.furaffinity.net/gallery/someone/1/", html).unwrap();
        assert_eq!(posts.len(), 2, "one post per figure");
        let urls: Vec<String> = posts.iter().flat_map(|p| p.urls(&[URL_DESIRED], true)).collect();
        assert_eq!(urls, vec!["https://www.furaffinity.net/view/11/", "https://www.furaffinity.net/view/10/"]);
    }
}
