//! Built-in definitions for X (x.com, formerly twitter.com).
//!
//! Two routes, checked 2026-12-02:
//!
//! - **Single posts without a key.** The embed service answers
//!   `GET https://cdn.syndication.twimg.com/tweet-result?id={id}&token={t}`
//!   with the tweet as JSON (`text`, `user.screen_name`, `created_at`,
//!   `entities.hashtags[].text`, `mediaDetails[]` with `media_url_https` and
//!   `video_info.variants[]`). The token is derived from the id the way the
//!   official embed code does it. Unavailable tweets answer a tombstone
//!   `__typename` and are vetoed. So are posts marked sensitive, which the
//!   embed service does not give out; one sent from a browser is then
//!   taken as the browser showed it (hyrust-jobs, `seen_files`).
//! - **Timelines through the official API v2** at `api.x.com`, which is
//!   pay-per-use (a few tenths of a cent per post read, no free tier) and
//!   needs the app's bearer token: put an `Authorization: Bearer …` header
//!   for `api.x.com` in the network settings. `/2/users/by/username/{name}`
//!   gives the id, `/2/users/{id}/tweets` the posts with `includes.media`
//!   and `includes.users` pooled per page and `meta.next_token` for the next
//!   page; `/2/tweets/{id}` is the single-post form of the same shape.
//!
//! Both shapes are first put through [`prepare`], a native pre-conversion
//! that inlines the pooled includes into each tweet (`media[]`, `author`)
//! and picks every media item's best file url (`best_url`: the original
//! photo, or the mp4 variant with the highest bit rate), so the content
//! parsers are plain JSON walks.

use std::collections::HashMap;

use serde_json::Value;

use crate::engine::DownloaderSet;
use crate::gug::Gug;
use crate::parser::{
    ContentKind, ContentParser, Formula, FormulaKind, JSON_CONTENT_JSON, JsonFormula, JsonRule,
    PageParser, StringMatchSpec, Subsidiary, URL_DESIRED, URL_NEXT, URL_SOURCE,
};
use crate::strings::{
    Conversion, MatchType, NativeConversion, Step, StringConverter, StringMatch, StringProcessor,
};
use crate::url_class::{
    DomainMask, Parameter, URL_TYPE_FILE, URL_TYPE_GALLERY, URL_TYPE_POST, UrlClass,
};

pub const API_HOST: &str = "api.x.com";
pub const SYNDICATION_HOST: &str = "cdn.syndication.twimg.com";
const TIMELINE_QUERY: &str = "max_results=100&exclude=retweets%2Creplies&expansions=attachments.media_keys%2Cauthor_id&media.fields=media_key%2Ctype%2Curl%2Cvariants%2Cwidth%2Cheight&tweet.fields=id%2Ctext%2Ccreated_at%2Centities%2Cattachments%2Cauthor_id&user.fields=username";
const TWEET_QUERY: &str = "expansions=attachments.media_keys%2Cauthor_id&media.fields=media_key%2Ctype%2Curl%2Cvariants%2Cwidth%2Cheight&tweet.fields=id%2Ctext%2Ccreated_at%2Centities%2Cattachments%2Cauthor_id&user.fields=username";

// ---- Native steps ------------------------------------------------------------

/// The embed token: `((id / 1e15) * π).toString(36)` with zeros and the
/// point removed, as the official embed script computes it.
pub fn syndication_token(id: &str) -> String {
    let n: f64 = id.trim().parse().unwrap_or(0.0);
    let x = n / 1e15 * std::f64::consts::PI;
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut ip = x.trunc() as u64;
    let mut fp = x.fract();
    let mut text = String::new();
    while ip > 0 {
        text.insert(0, digits[(ip % 36) as usize] as char);
        ip /= 36;
    }
    for _ in 0..12 {
        fp *= 36.0;
        let d = fp.trunc() as usize;
        text.push(digits[d.min(35)] as char);
        fp -= d as f64;
    }
    text.replace('0', "")
}

pub fn syndication_url(id: &str) -> String {
    let id = id.trim();
    format!("https://{SYNDICATION_HOST}/tweet-result?id={id}&token={}", syndication_token(id))
}

/// `https://pbs.twimg.com/media/ABC.jpg` -> the original-size form.
fn original_photo(url: &str) -> String {
    if let Some((base, ext)) = url.rsplit_once('.')
        && !ext.contains('/')
        && ext.len() <= 4
    {
        return format!("{base}?format={ext}&name=orig");
    }
    url.to_string()
}

/// The file to take for one media item of either shape.
fn best_url(m: &Value) -> Option<String> {
    let kind = m.get("type").and_then(Value::as_str).unwrap_or("photo");
    if kind == "photo" {
        let url = m
            .get("media_url_https")
            .or_else(|| m.get("url"))
            .and_then(Value::as_str)?;
        return Some(original_photo(url));
    }
    let variants = m
        .get("variants")
        .or_else(|| m.get("video_info").and_then(|v| v.get("variants")))
        .and_then(Value::as_array)?;
    variants
        .iter()
        .filter(|v| v.get("content_type").and_then(Value::as_str) == Some("video/mp4"))
        .max_by_key(|v| {
            v.get("bit_rate")
                .or_else(|| v.get("bitrate"))
                .and_then(Value::as_i64)
                .unwrap_or(0)
        })
        .and_then(|v| v.get("url").and_then(Value::as_str))
        .map(str::to_string)
}

/// Make either response shape walkable: every media item gains `best_url`;
/// API v2 responses get `includes` inlined as each tweet's `media[]` and
/// `author`, and a single tweet's `data` object becomes a one-item list.
pub fn prepare(text: &str) -> Result<String, String> {
    let mut v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if let Some(list) = v.get_mut("mediaDetails").and_then(Value::as_array_mut) {
        for m in list.iter_mut() {
            if let Some(best) = best_url(m)
                && let Some(o) = m.as_object_mut()
            {
                o.insert("best_url".into(), Value::String(best));
            }
        }
        return Ok(v.to_string());
    }
    let mut media: HashMap<String, Value> = HashMap::new();
    let mut users: HashMap<String, Value> = HashMap::new();
    if let Some(inc) = v.get("includes") {
        for m in inc.get("media").and_then(Value::as_array).into_iter().flatten() {
            if let Some(k) = m.get("media_key").and_then(Value::as_str) {
                let mut m = m.clone();
                if let Some(best) = best_url(&m)
                    && let Some(o) = m.as_object_mut()
                {
                    o.insert("best_url".into(), Value::String(best));
                }
                media.insert(k.to_string(), m);
            }
        }
        for u in inc.get("users").and_then(Value::as_array).into_iter().flatten() {
            if let Some(id) = u.get("id").and_then(Value::as_str) {
                users.insert(id.to_string(), u.clone());
            }
        }
    }
    let data = match v.get_mut("data") {
        Some(Value::Array(a)) => a,
        Some(obj @ Value::Object(_)) => {
            let one = obj.take();
            *obj = Value::Array(vec![one]);
            obj.as_array_mut().expect("just made a list")
        }
        _ => return Ok(v.to_string()),
    };
    for tweet in data.iter_mut() {
        let keys: Vec<String> = tweet
            .get("attachments")
            .and_then(|a| a.get("media_keys"))
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let items: Vec<Value> = keys.iter().filter_map(|k| media.get(k).cloned()).collect();
        let author = tweet
            .get("author_id")
            .and_then(Value::as_str)
            .and_then(|id| users.get(id))
            .cloned();
        if let Some(t) = tweet.as_object_mut() {
            t.insert("media".into(), Value::Array(items));
            if let Some(a) = author {
                t.insert("author".into(), a);
            }
        }
    }
    Ok(v.to_string())
}

// ---- Definitions --------------------------------------------------------------

fn key(what: &str) -> String {
    use sha2::Digest;
    let h = sha2::Sha256::digest(format!("hyrust builtin x {what}").as_bytes());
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

fn url_class(mask: DomainMask, name: &str, url_type: u8, example: &str) -> UrlClass {
    UrlClass {
        key: key(name),
        name: format!("x {name}"),
        url_type,
        preferred_scheme: "https".into(),
        domain_mask: mask,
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

fn rules(path: &[&str]) -> Vec<JsonRule> {
    path.iter()
        .map(|k| match *k {
            "*" => JsonRule::AllItems,
            k => JsonRule::DictKey(fixed(k)),
        })
        .collect()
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

fn tags(name: &str, path: &[&str], namespace: Option<&str>) -> ContentParser {
    ContentParser {
        name: name.into(),
        kind: ContentKind::Tags {
            namespace: namespace.map(str::to_string),
        },
        formula: Formula::json(rules(path)),
    }
}

/// The content of one prepared tweet. `v2` names the API v2 fields, the
/// syndication shape otherwise.
fn tweet_content_parsers(v2: bool) -> Vec<ContentParser> {
    let (media, id, user, hashtag) = if v2 {
        (["media", "*", "best_url"], "id", ["author", "username"], ["entities", "hashtags", "*", "tag"])
    } else {
        (["mediaDetails", "*", "best_url"], "id_str", ["user", "screen_name"], ["entities", "hashtags", "*", "text"])
    };
    vec![
        urls("files", Formula::json(rules(&media)), URL_DESIRED),
        urls(
            "post page",
            zipper(vec![Formula::json(rules(&user)), Formula::json(rules(&[id]))], "https://x.com/\\1/status/\\2"),
            URL_SOURCE,
        ),
        tags("creator", &user, Some("creator")),
        tags("hashtags", &hashtag, None),
        tags("post id", &[id], Some("x id")),
        ContentParser {
            name: "created".into(),
            kind: ContentKind::Timestamp(0),
            formula: Formula::json(rules(&["created_at"])).with_processor(processor(vec![Conversion::DateparserDecode])),
        },
        ContentParser {
            name: "text".into(),
            kind: ContentKind::Notes("x text".into()),
            formula: Formula::json(rules(&["text"])),
        },
    ]
}

fn syndication_parser() -> PageParser {
    let mut content = vec![ContentParser {
        name: "tweet is unavailable".into(),
        kind: ContentKind::Veto {
            veto_if_matches: false,
            string_match: StringMatchSpec(fixed("Tweet")),
        },
        formula: Formula::json(rules(&["__typename"])),
    }];
    content.extend(tweet_content_parsers(false));
    PageParser {
        key: key("syndication parser"),
        name: "x tweet embed api parser".into(),
        pre_converter: converter(vec![Conversion::Native(NativeConversion::XPrepare)]),
        subsidiaries: Vec::new(),
        content_parsers: content,
        example_urls: vec![syndication_url("20")],
    }
}

fn next_page() -> ContentParser {
    let mut f = zipper(
        vec![
            Formula {
                kind: FormulaKind::ContextVariable("url".into()),
                name: String::new(),
                processor: StringProcessor::default(),
            },
            Formula::json(rules(&["meta", "next_token"])),
        ],
        "\\1|\\2",
    );
    f.processor = processor(vec![Conversion::RegexSub {
        pattern: r"^(.*?)(?:&pagination_token=[^|]*)?\|(.*)$".into(),
        repl: r"\1&pagination_token=\2".into(),
    }]);
    urls("next page", f, URL_NEXT)
}

/// Timelines and single tweets of the API v2, after [`prepare`].
fn v2_parser() -> PageParser {
    PageParser {
        key: key("api v2 parser"),
        name: "x api v2 tweets parser".into(),
        pre_converter: converter(vec![Conversion::Native(NativeConversion::XPrepare)]),
        subsidiaries: vec![Subsidiary {
            formula: Formula {
                kind: FormulaKind::Json(JsonFormula {
                    rules: rules(&["data", "*"]),
                    content_to_fetch: JSON_CONTENT_JSON,
                }),
                name: "tweets".into(),
                processor: StringProcessor::default(),
            },
            sort_by_source_time: false,
            parser: PageParser {
                key: key("api v2 tweet parser"),
                name: "tweet".into(),
                pre_converter: converter(Vec::new()),
                subsidiaries: Vec::new(),
                content_parsers: tweet_content_parsers(true),
                example_urls: Vec::new(),
            },
        }],
        content_parsers: vec![next_page()],
        example_urls: vec![
            format!("https://{API_HOST}/2/users/11348282/tweets?{TIMELINE_QUERY}"),
            format!("https://{API_HOST}/2/tweets/20?{TWEET_QUERY}"),
        ],
    }
}

/// `/2/users/by/username/{name}`: the user's timeline url.
fn user_lookup_parser() -> PageParser {
    PageParser {
        key: key("api v2 user lookup parser"),
        name: "x api v2 user lookup parser".into(),
        pre_converter: converter(Vec::new()),
        subsidiaries: Vec::new(),
        content_parsers: vec![urls(
            "timeline",
            Formula::json(rules(&["data", "id"])).with_processor(processor(vec![
                Conversion::PrependText(format!("https://{API_HOST}/2/users/")),
                Conversion::AppendText(format!("/tweets?{TIMELINE_QUERY}")),
            ])),
            URL_DESIRED,
        )],
        example_urls: vec![format!("https://{API_HOST}/2/users/by/username/NASA")],
    }
}

fn query_params(spec: &str) -> Vec<Parameter> {
    spec.split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| {
            let value = crate::urls::unquote(v);
            if k == "max_results" { param(k, numeric(), Some(&value)) } else { param(k, any(), Some(&value)) }
        })
        .collect()
}

pub fn x() -> DownloaderSet {
    let mut set = DownloaderSet::default();
    let app_mask = DomainMask {
        raw_domains: vec!["x.com".into(), "twitter.com".into()],
        domain_regexes: Vec::new(),
        match_subdomains: true,
        keep_matched_subdomains: false,
    };

    // Post pages look up the keyless embed api.
    let mut post = url_class(app_mask, "post page", URL_TYPE_POST, "https://x.com/jack/status/20");
    post.path_components = vec![(any(), None), (fixed("status"), None), (numeric(), None)];
    post.api_lookup_converter = converter(vec![
        Conversion::RegexSub {
            pattern: r"^.*/status/(\d+).*$".into(),
            repl: r"\1".into(),
        },
        Conversion::Native(NativeConversion::XSyndicationLookup),
    ]);
    let mut embed = url_class(DomainMask::single(SYNDICATION_HOST), "tweet embed api", URL_TYPE_POST, &syndication_url("20"));
    embed.path_components = vec![(fixed("tweet-result"), None)];
    embed.parameters = vec![param("id", numeric(), None), param("token", any(), None)];
    embed.should_be_associated_with_files = false;

    // The official API v2.
    let mut tweet = url_class(DomainMask::single(API_HOST), "api v2 tweet", URL_TYPE_POST, &v2_parser().example_urls[1]);
    tweet.path_components = vec![(fixed("2"), None), (fixed("tweets"), None), (numeric(), None)];
    tweet.parameters = query_params(TWEET_QUERY);
    tweet.should_be_associated_with_files = false;
    let mut lookup = url_class(DomainMask::single(API_HOST), "api v2 user lookup", URL_TYPE_GALLERY, &user_lookup_parser().example_urls[0]);
    lookup.path_components = vec![(fixed("2"), None), (fixed("users"), None), (fixed("by"), None), (fixed("username"), None), (any(), None)];
    lookup.should_be_associated_with_files = false;
    let mut timeline = url_class(DomainMask::single(API_HOST), "api v2 user tweets", URL_TYPE_GALLERY, &v2_parser().example_urls[0]);
    timeline.path_components = vec![(fixed("2"), None), (fixed("users"), None), (numeric(), None), (fixed("tweets"), None)];
    timeline.parameters = query_params(TIMELINE_QUERY);
    timeline.should_be_associated_with_files = false;

    // Files.
    let mut photo = url_class(DomainMask::single("pbs.twimg.com"), "photo", URL_TYPE_FILE, "https://pbs.twimg.com/media/F0abc123def?format=jpg&name=orig");
    photo.path_components = vec![(fixed("media"), None), (any(), None)];
    photo.parameters = vec![param("format", any(), None), param("name", any(), Some("orig"))];
    photo.can_produce_multiple_files = false;
    let mut video = url_class(
        DomainMask {
            match_subdomains: true,
            ..DomainMask::single("video.twimg.com")
        },
        "video",
        URL_TYPE_FILE,
        "https://video.twimg.com/ext_tw_video/1/pu/vid/avc1/1280x720/abc.mp4?tag=12",
    );
    video.can_produce_multiple_files = false;

    let embed_p = syndication_parser();
    let v2_p = v2_parser();
    let lookup_p = user_lookup_parser();
    set.link(&embed.key, &embed_p.key);
    set.link(&tweet.key, &v2_p.key);
    set.link(&timeline.key, &v2_p.key);
    set.link(&lookup.key, &lookup_p.key);
    for c in [post, embed, tweet, lookup, timeline, photo, video] {
        set.add_url_class(c);
    }
    for p in [embed_p, v2_p, lookup_p] {
        set.add_parser(p);
    }
    set.add_gug(Gug {
        key: key("gug user media api"),
        name: "x user media (api v2, needs a bearer token)".into(),
        url_template: format!("https://{API_HOST}/2/users/by/username/%name%"),
        replacement_phrase: "%name%".into(),
        search_terms_separator: " ".into(),
        initial_search_text: "username, without the @".into(),
        example_search_text: "NASA".into(),
    });
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Plan;

    #[test]
    fn embed_token_matches_the_official_embed_code() {
        // Computed with the JavaScript formula for the first tweet ever.
        assert_eq!(syndication_token("20"), "6dq1");
        assert_eq!(syndication_token("1654178547112284160"), "4cr6p9us1p6dbw");
        assert_eq!(syndication_url("20"), "https://cdn.syndication.twimg.com/tweet-result?id=20&token=6dq1");
    }

    #[test]
    fn post_pages_on_either_domain_look_up_the_embed_api() {
        let s = x();
        for url in ["https://x.com/jack/status/20", "https://twitter.com/jack/status/20/photo/1", "https://mobile.twitter.com/jack/status/20?s=20"] {
            let Plan::Parse { fetch_url, parser, .. } = s.plan(url).unwrap() else { panic!("{url} is parsed") };
            assert_eq!(fetch_url, syndication_url("20"), "{url}");
            assert_eq!(parser.name, "x tweet embed api parser");
        }
        assert_eq!(s.normalise("https://x.com/jack/status/20/photo/1"), "https://x.com/jack/status/20");
        let Plan::Parse { parser, .. } = s.plan("https://api.x.com/2/users/by/username/NASA").unwrap() else { panic!("user lookup is parsed") };
        assert_eq!(parser.name, "x api v2 user lookup parser");
        let Plan::Parse { parser, fetch_url, .. } = s.plan(&format!("https://api.x.com/2/users/11348282/tweets?{TIMELINE_QUERY}&pagination_token=abc")).unwrap() else {
            panic!("timeline is parsed")
        };
        assert_eq!(parser.name, "x api v2 tweets parser");
        assert!(fetch_url.contains("pagination_token=abc"), "{fetch_url}");
        assert!(matches!(s.plan("https://pbs.twimg.com/media/F0abc?format=jpg&name=orig").unwrap(), Plan::File { .. }));
        assert!(matches!(s.plan("https://video.twimg.com/ext_tw_video/1/pu/vid/avc1/1280x720/abc.mp4?tag=12").unwrap(), Plan::File { .. }));
        let gug = s.gug_by_name("x user media (api v2, needs a bearer token)").unwrap();
        assert_eq!(gug.generate("NASA").unwrap(), "https://api.x.com/2/users/by/username/NASA");
    }

    #[test]
    fn a_text_only_embed_has_no_files_and_a_tombstone_is_vetoed() {
        let s = x();
        let p = s.parser_by_key(&key("syndication parser")).unwrap();
        let posts = s.parse(p, &syndication_url("20"), include_str!("../fixtures/x_embed_text.json")).unwrap();
        assert_eq!(posts.len(), 1);
        let d = crate::PostData::from_post(&posts[0]);
        assert!(d.file_urls.is_empty());
        assert_eq!(d.source_urls, vec!["https://x.com/jack/status/20"]);
        assert!(d.tags.contains(&"creator:jack".to_string()) && d.tags.contains(&"x id:20".to_string()), "{:?}", d.tags);
        assert_eq!(d.notes, vec![("x text".to_string(), "just setting up my twttr".to_string())]);
        assert!(d.timestamp.is_some());
        let err = s.parse(p, &syndication_url("1"), r#"{"__typename":"TweetTombstone","tombstone":{}}"#).unwrap_err();
        assert!(matches!(err, crate::DownloaderError::Veto(_)), "{err}");
    }

    #[test]
    fn embed_media_takes_originals_and_the_best_video() {
        let s = x();
        let p = s.parser_by_key(&key("syndication parser")).unwrap();
        let text = serde_json::json!({
            "__typename": "Tweet", "id_str": "5", "created_at": "2026-01-02T03:04:05.000Z", "text": "two things #art",
            "user": {"screen_name": "someone"},
            "entities": {"hashtags": [{"text": "art"}]},
            "mediaDetails": [
                {"type": "photo", "media_url_https": "https://pbs.twimg.com/media/Abc123.jpg"},
                {"type": "video", "media_url_https": "https://pbs.twimg.com/ext_tw_video_thumb/1/pu/img/x.jpg", "video_info": {"variants": [
                    {"bitrate": 256000, "content_type": "video/mp4", "url": "https://video.twimg.com/low.mp4"},
                    {"content_type": "application/x-mpegURL", "url": "https://video.twimg.com/pl.m3u8"},
                    {"bitrate": 2176000, "content_type": "video/mp4", "url": "https://video.twimg.com/high.mp4"}
                ]}}
            ]
        })
        .to_string();
        let d = crate::PostData::from_post(&s.parse(p, &syndication_url("5"), &text).unwrap()[0]);
        assert_eq!(d.file_urls, vec!["https://pbs.twimg.com/media/Abc123?format=jpg&name=orig", "https://video.twimg.com/high.mp4"]);
        assert_eq!(d.source_urls, vec!["https://x.com/someone/status/5"]);
        assert!(d.tags.contains(&"art".to_string()));
    }

    fn v2_page(next: bool) -> String {
        let mut v = serde_json::json!({
            "data": [
                {"id": "100", "text": "first #a", "created_at": "2026-01-01T00:00:00.000Z", "author_id": "7", "attachments": {"media_keys": ["3_1", "7_2"]}, "entities": {"hashtags": [{"tag": "a"}]}},
                {"id": "101", "text": "no media", "created_at": "2026-01-01T01:00:00.000Z", "author_id": "7"},
                {"id": "102", "text": "second", "created_at": "2026-01-01T02:00:00.000Z", "author_id": "7", "attachments": {"media_keys": ["3_3"]}}
            ],
            "includes": {
                "media": [
                    {"media_key": "3_1", "type": "photo", "url": "https://pbs.twimg.com/media/One.png"},
                    {"media_key": "7_2", "type": "video", "variants": [{"bit_rate": 832000, "content_type": "video/mp4", "url": "https://video.twimg.com/mid.mp4"}, {"bit_rate": 2176000, "content_type": "video/mp4", "url": "https://video.twimg.com/best.mp4"}]},
                    {"media_key": "3_3", "type": "photo", "url": "https://pbs.twimg.com/media/Three.jpg"}
                ],
                "users": [{"id": "7", "username": "someone", "name": "Some One"}]
            },
            "meta": {"result_count": 3, "next_token": "7140dibdnow9c7btw480gtxrr8rdlxwc9w9m7eyqxom2i"}
        });
        if !next {
            v["meta"].as_object_mut().unwrap().remove("next_token");
        }
        v.to_string()
    }

    #[test]
    fn api_v2_timelines_join_includes_and_page_by_token() {
        let s = x();
        let p = s.parser_by_key(&key("api v2 parser")).unwrap();
        let url = format!("https://api.x.com/2/users/7/tweets?{TIMELINE_QUERY}");
        let posts = s.parse(p, &url, &v2_page(true)).unwrap();
        let datas: Vec<crate::PostData> = posts.iter().map(crate::PostData::from_post).collect();
        let with_files: Vec<&crate::PostData> = datas.iter().filter(|d| !d.file_urls.is_empty()).collect();
        assert_eq!(with_files.len(), 2, "{datas:?}");
        assert_eq!(with_files[0].file_urls, vec!["https://pbs.twimg.com/media/One?format=png&name=orig", "https://video.twimg.com/best.mp4"]);
        assert_eq!(with_files[0].source_urls, vec!["https://x.com/someone/status/100"]);
        assert!(with_files[0].tags.contains(&"creator:someone".to_string()) && with_files[0].tags.contains(&"a".to_string()), "{:?}", with_files[0].tags);
        let mut next: Vec<String> = posts.iter().flat_map(|p| p.urls(&[URL_NEXT], true)).collect();
        next.dedup();
        assert_eq!(next, vec![format!("{url}&pagination_token=7140dibdnow9c7btw480gtxrr8rdlxwc9w9m7eyqxom2i")]);
        let posts = s.parse(p, &next[0], &v2_page(true)).unwrap();
        let mut next2: Vec<String> = posts.iter().flat_map(|p| p.urls(&[URL_NEXT], true)).collect();
        next2.dedup();
        assert_eq!(next2, next, "the token is replaced, not appended");
        let posts = s.parse(p, &url, &v2_page(false)).unwrap();
        assert!(posts.iter().all(|p| p.urls(&[URL_NEXT], true).is_empty()), "the last page has no next");

        // A single tweet is the same shape with `data` as an object.
        let one = r#"{"data":{"id":"100","text":"x","created_at":"2026-01-01T00:00:00.000Z","author_id":"7","attachments":{"media_keys":["3_1"]}},"includes":{"media":[{"media_key":"3_1","type":"photo","url":"https://pbs.twimg.com/media/One.png"}],"users":[{"id":"7","username":"someone"}]}}"#;
        let posts = s.parse(p, &format!("https://api.x.com/2/tweets/100?{TWEET_QUERY}"), one).unwrap();
        assert_eq!(crate::PostData::from_post(&posts[0]).file_urls, vec!["https://pbs.twimg.com/media/One?format=png&name=orig"]);

        // The user lookup hands on the timeline url.
        let lookup = s.parser_by_key(&key("api v2 user lookup parser")).unwrap();
        let posts = s.parse(lookup, "https://api.x.com/2/users/by/username/someone", r#"{"data":{"id":"7","name":"Some One","username":"someone"}}"#).unwrap();
        assert_eq!(crate::PostData::from_post(&posts[0]).file_urls, vec![url]);
    }
}
