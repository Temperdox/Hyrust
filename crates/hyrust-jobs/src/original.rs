//! Finding the original of an image a browser sent, through reverse
//! image searches.
//!
//! A picture reposted on a social site has lost its tags. A lookup
//! service asked about the image's address answers the posts that hold
//! the same picture; a post on a site Hyrust has a downloader for is then
//! downloaded in place of the repost, with its tags.
//!
//! Three services are known, asked in this order; the first needs no
//! key, the others are used when theirs is in the network settings:
//!
//! * **e621** (e621.net/iqdb_queries.json): its own image search, over
//!   its own posts. It fetches the image itself, and only from sites on
//!   its list of upload sources (pbs.twimg.com is one). Searches by
//!   address are throttled hard, and a 429 would hold up every e621
//!   download for a while, so Hyrust leaves ten seconds between them.
//! * **FuzzySearch** (api.fuzzysearch.net): e621, FurAffinity, Weasyl and
//!   Twitter, matched by perceptual hash. Its key is a header: domain
//!   `api.fuzzysearch.net`, name `x-api-key`.
//! * **SauceNAO** (saucenao.com): the boorus, pixiv and many more. Its
//!   key is a query parameter: domain `saucenao.com`, name `api_key`. It
//!   sits behind a challenge page, so it needs FlareSolverr too.

use serde_json::Value;

/// In the note of an item whose file is an original a lookup found:
/// followed by the service's name, a colon and the post's address.
pub const FOUND_BY: &str = "the original, found by";

/// Starts the part of an item's note that says why no original was had.
pub const NO_ORIGINAL: &str = "no original:";

/// A lookup service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lookup {
    E621,
    FuzzySearch,
    SauceNao,
}

impl Lookup {
    pub fn name(self) -> &'static str {
        match self {
            Lookup::E621 => "e621",
            Lookup::FuzzySearch => "FuzzySearch",
            Lookup::SauceNao => "SauceNAO",
        }
    }
}

/// e621's question: which of its posts hold the image at `image`.
pub fn e621_question(base: &str, image: &str) -> Option<String> {
    hyrust_net::with_query(base, &[("url", image)])
}

/// The posts e621's answer names for pictures alike enough, best match
/// first. Deleted posts are left out: their file cannot be had.
pub fn e621_candidates(body: &[u8]) -> Result<Vec<String>, String> {
    let v: Value = serde_json::from_slice(body).map_err(|_| "e621's answer could not be read".to_string())?;
    let Some(results) = v.as_array() else {
        let message = plain(v["message"].as_str().unwrap_or_default());
        return Err(if message.is_empty() { "e621 could not search for it".into() } else { format!("e621: {message}") });
    };
    let mut scored: Vec<(f64, u64)> = Vec::new();
    for r in results {
        let (Some(score), Some(id)) = (number(&r["score"]), number(&r["post_id"]).map(|n| n as u64)) else { continue };
        let post = if r["post"]["posts"].is_object() { &r["post"]["posts"] } else { &r["post"] };
        if score < MIN_SIMILARITY || id == 0 || post["flags"]["deleted"].as_bool() == Some(true) {
            continue;
        }
        scored.push((score, id));
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<String> = Vec::new();
    for (_, id) in scored {
        let u = format!("https://e621.net/posts/{id}");
        if !out.contains(&u) {
            out.push(u);
        }
    }
    Ok(out)
}

/// Waits until ten seconds have passed since the last search of the real
/// e621 by address, one caller at a time.
pub async fn e621_turn(url: &str) {
    static LAST: tokio::sync::Mutex<Option<std::time::Instant>> = tokio::sync::Mutex::const_new(None);
    let real = hyrust_net::host_of(url).is_some_and(|h| hyrust_net::domain_matches("e621.net", &h) || hyrust_net::domain_matches("e926.net", &h));
    if !real {
        return;
    }
    let mut last = LAST.lock().await;
    if let Some(at) = *last {
        let gap = std::time::Duration::from_secs(10);
        // Read the clock once: a second reading can pass the gap, and
        // subtracting a longer time from a shorter one panics.
        let wait = gap.saturating_sub(at.elapsed());
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
    *last = Some(std::time::Instant::now());
}

/// FuzzySearch compares 64-bit picture hashes: this many bits apart at
/// most is the same picture, recompressed or resized.
const MAX_DISTANCE: i64 = 5;

/// FuzzySearch's question: which posts hold the image at `image`.
pub fn fuzzysearch_question(base: &str, image: &str) -> Option<String> {
    hyrust_net::with_query(base, &[("url", image)])
}

/// The post pages FuzzySearch's answer names, nearest first (and e621,
/// which has the tags, before the others at the same distance).
pub fn fuzzysearch_candidates(body: &[u8]) -> Result<Vec<String>, String> {
    let v: Value = serde_json::from_slice(body).map_err(|_| "FuzzySearch's answer could not be read".to_string())?;
    let Some(results) = v.as_array() else {
        return Err("FuzzySearch's answer could not be read".into());
    };
    let mut scored: Vec<(i64, u8, String)> = Vec::new();
    for r in results {
        let Some(distance) = number(&r["distance"]).map(|d| d as i64) else { continue };
        if distance > MAX_DISTANCE {
            continue;
        }
        let Some(id) = r["site_id_str"].as_str().map(str::to_string).or_else(|| number(&r["site_id"]).map(|n| (n as i64).to_string())) else {
            continue;
        };
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let (rank, url) = match r["site"].as_str().unwrap_or_default() {
            "e621" => (0, format!("https://e621.net/posts/{id}")),
            "FurAffinity" => (1, format!("https://www.furaffinity.net/view/{id}/")),
            "Weasyl" => (2, format!("https://www.weasyl.com/submission/{id}")),
            "Twitter" => (3, format!("https://x.com/i/status/{id}")),
            _ => continue,
        };
        scored.push((distance, rank, url));
    }
    scored.sort();
    let mut out: Vec<String> = Vec::new();
    for (_, _, u) in scored {
        if !out.contains(&u) {
            out.push(u);
        }
    }
    Ok(out)
}

/// Results less alike than this are other pictures more often than not.
const MIN_SIMILARITY: f64 = 80.0;

/// SauceNAO's question: which posts hold the image at `image`.
pub fn saucenao_question(base: &str, image: &str) -> Option<String> {
    hyrust_net::with_query(base, &[("output_type", "2"), ("db", "999"), ("numres", "8"), ("url", image)])
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// Text SauceNAO sends may hold markup: only its words are shown.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in text.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(160).collect()
}

/// The post pages SauceNAO's answer names for pictures alike enough, best
/// match first. `Err` says why there is no answer to read.
pub fn saucenao_candidates(body: &[u8]) -> Result<Vec<String>, String> {
    let v: Value = serde_json::from_slice(body).map_err(|_| "SauceNAO's answer could not be read".to_string())?;
    let header = &v["header"];
    let Some(results) = v["results"].as_array() else {
        let message = plain(header["message"].as_str().unwrap_or_default());
        if message.to_ascii_lowercase().contains("anonymous") || message.to_ascii_lowercase().contains("api key") {
            return Err(
                "SauceNAO needs an API key: make a free account there, then add it in settings as a url parameter (saucenao.com, api_key)".into(),
            );
        }
        return match number(&header["status"]).unwrap_or(0.0) as i64 {
            0 => Ok(Vec::new()),
            _ if message.is_empty() => Err("SauceNAO could not search for it".into()),
            _ => Err(format!("SauceNAO: {message}")),
        };
    };
    let least = number(&header["minimum_similarity"]).unwrap_or(0.0).max(MIN_SIMILARITY);
    let mut scored: Vec<(f64, Vec<String>)> = Vec::new();
    for r in results {
        let Some(similarity) = number(&r["header"]["similarity"]) else { continue };
        if similarity < least {
            continue;
        }
        let data = &r["data"];
        let mut urls = Vec::new();
        // The post by its number, in the address the site uses today (the
        // addresses SauceNAO lists are often a site's old ones).
        let id = |key: &str| number(&data[key]).map(|n| n as u64).filter(|n| *n > 0);
        if let Some(n) = id("e621_id") {
            urls.push(format!("https://e621.net/posts/{n}"));
        }
        if let Some(n) = id("danbooru_id") {
            urls.push(format!("https://danbooru.donmai.us/posts/{n}"));
        }
        if let Some(n) = id("gelbooru_id") {
            urls.push(format!("https://gelbooru.com/index.php?page=post&s=view&id={n}"));
        }
        if let Some(n) = id("pixiv_id") {
            urls.push(format!("https://www.pixiv.net/artworks/{n}"));
        }
        for u in data["ext_urls"].as_array().into_iter().flatten().chain(std::iter::once(&data["source"])) {
            if let Some(u) = u.as_str().map(str::trim).filter(|u| u.starts_with("https://") || u.starts_with("http://")) {
                urls.push(u.to_string());
            }
        }
        scored.push((similarity, urls));
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<String> = Vec::new();
    for u in scored.into_iter().flat_map(|(_, urls)| urls) {
        if !out.contains(&u) {
            out.push(u);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posts_alike_enough_are_named_best_first_by_their_current_addresses() {
        let body = serde_json::json!({
            "header": { "status": 0, "minimum_similarity": 55.0, "results_returned": 3 },
            "results": [
                { "header": { "similarity": "61.2", "index_id": 9 }, "data": { "ext_urls": ["https://danbooru.donmai.us/post/show/5"], "danbooru_id": 5 } },
                { "header": { "similarity": "93.10", "index_id": 5 }, "data": { "ext_urls": ["https://www.pixiv.net/member_illust.php?mode=medium&illust_id=77"], "pixiv_id": 77 } },
                { "header": { "similarity": "96.4", "index_id": 29 }, "data": { "ext_urls": ["https://e621.net/post/show/1234"], "e621_id": 1234, "source": "https://example.com/art/9" } },
            ]
        });
        let urls = saucenao_candidates(body.to_string().as_bytes()).unwrap();
        assert_eq!(
            urls,
            vec![
                "https://e621.net/posts/1234",
                "https://e621.net/post/show/1234",
                "https://example.com/art/9",
                "https://www.pixiv.net/artworks/77",
                "https://www.pixiv.net/member_illust.php?mode=medium&illust_id=77",
            ],
            "the 61% match is another picture"
        );
    }

    #[test]
    fn no_match_is_an_empty_list_and_a_refusal_says_why() {
        assert!(saucenao_candidates(br#"{"header":{"status":0},"results":[]}"#).unwrap().is_empty());
        assert!(saucenao_candidates(br#"{"header":{"status":0}}"#).unwrap().is_empty());
        let anonymous = br#"{"header":{"status":-1,"message":"The anonymous account type does not permit API usage."}}"#;
        assert!(saucenao_candidates(anonymous).unwrap_err().contains("needs an API key"));
        let limit = br#"{"header":{"status":-2,"message":"<strong>Daily Search Limit Exceeded.</strong><br />Try later."}}"#;
        assert_eq!(saucenao_candidates(limit).unwrap_err(), "SauceNAO: Daily Search Limit Exceeded.Try later.");
        assert!(saucenao_candidates(b"<html>Just a moment...</html>").is_err());
    }

    #[test]
    fn e621_names_its_posts_alike_enough_and_not_deleted() {
        let body = serde_json::json!([
            { "hash": "ab", "post_id": 5, "score": 71.5, "post": { "id": 5, "flags": { "deleted": false } } },
            { "hash": "ab", "post_id": 9, "score": 88.0, "post": { "id": 9, "flags": { "deleted": false } } },
            { "hash": "ab", "post_id": 7, "score": 100.0, "post": { "id": 7, "flags": { "deleted": true } } },
            { "hash": "ab", "post_id": 8, "score": 97.2, "post": { "posts": { "id": 8, "flags": { "deleted": false } } } },
        ]);
        assert_eq!(e621_candidates(body.to_string().as_bytes()).unwrap(), vec!["https://e621.net/posts/8", "https://e621.net/posts/9"]);
        assert!(e621_candidates(b"[]").unwrap().is_empty());
        let refused = br#"{"success":false,"message":"Not allowed to request content from this URL","code":null}"#;
        assert_eq!(e621_candidates(refused).unwrap_err(), "e621: Not allowed to request content from this URL");
    }

    #[test]
    fn fuzzysearch_names_the_nearest_posts_and_e621_first() {
        let body = serde_json::json!([
            { "site": "Twitter", "site_id": 99, "site_id_str": "99", "distance": 0, "url": "https://pbs.twimg.com/media/a.jpg", "filename": "a.jpg", "tags": [] },
            { "site": "FurAffinity", "site_info": { "file_id": 4 }, "site_id": 555, "site_id_str": "555", "distance": 2, "url": "u", "filename": "f", "tags": [] },
            { "site": "e621", "site_info": { "sources": [] }, "site_id": 1234, "site_id_str": "1234", "distance": 2, "url": "u", "filename": "f", "tags": [] },
            { "site": "e621", "site_info": { "sources": [] }, "site_id": 7, "site_id_str": "7", "distance": 9, "url": "u", "filename": "f", "tags": [] },
            { "site": "Unknown", "site_id": 1, "site_id_str": "1", "distance": 0, "url": "u", "filename": "f", "tags": [] },
        ]);
        assert_eq!(
            fuzzysearch_candidates(body.to_string().as_bytes()).unwrap(),
            vec!["https://x.com/i/status/99", "https://e621.net/posts/1234", "https://www.furaffinity.net/view/555/"],
            "nine bits apart is another picture"
        );
        assert!(fuzzysearch_candidates(b"[]").unwrap().is_empty());
        assert!(fuzzysearch_candidates(b"\"unavailable\"").is_err());
        let q = fuzzysearch_question("https://api.fuzzysearch.net/v1/url", "https://a.example/b.png?c=d&e").unwrap();
        assert_eq!(q, "https://api.fuzzysearch.net/v1/url?url=https%3A%2F%2Fa.example%2Fb.png%3Fc%3Dd%26e");
    }

    #[test]
    fn the_question_carries_the_image_address_whole() {
        let q = saucenao_question("https://saucenao.com/search.php", "https://pbs.twimg.com/media/abc?format=jpg&name=orig").unwrap();
        assert!(q.ends_with("&url=https%3A%2F%2Fpbs.twimg.com%2Fmedia%2Fabc%3Fformat%3Djpg%26name%3Dorig"), "{q}");
    }
}
