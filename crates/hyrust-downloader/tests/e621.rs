//! Hydrus's stock e621 downloader objects through the Hydrus importer, and
//! the built-in definitions against saved e926 API responses.

use hyrust_downloader::parser::{URL_DESIRED, URL_SOURCE};
use hyrust_downloader::{DownloaderSet, Plan, builtin};

/// Hydrus's stock e621 objects (see `fixtures/hydrus_defaults.py`), each
/// parser linked to the url classes its example urls belong to, as Hydrus
/// links them on import.
fn hydrus_fixture() -> DownloaderSet {
    let text = include_str!("../fixtures/e621_hydrus_defaults.json");
    let v: serde_json::Value = serde_json::from_str(text).unwrap();
    let mut set = DownloaderSet::default();
    for key in ["gugs", "url_classes", "parsers"] {
        for obj in v[key].as_array().unwrap() {
            set.import_hydrus_json(obj)
                .unwrap_or_else(|e| panic!("{key}: {e}"));
        }
    }
    let mut links = Vec::new();
    for p in &set.parsers {
        for u in &p.example_urls {
            if let Some(c) = set.url_class_for(u) {
                links.push((c.key.clone(), p.key.clone()));
            }
        }
    }
    for (class, parser) in links {
        set.link(&class, &parser);
    }
    set
}

#[test]
fn hydrus_objects_decode() {
    let set = hydrus_fixture();
    assert_eq!(set.gugs.len(), 1);
    assert_eq!(set.url_classes.len(), 6, "version 14 url classes, upgraded as Hydrus does");
    assert_eq!(set.parsers.len(), 3);
    assert_eq!(set.links.len(), 3);
    let ns = set
        .parsers
        .iter()
        .find(|p| p.name == "e621 file page api parser")
        .unwrap()
        .namespaces();
    assert!(
        ns.contains(&"creator".to_string()) && ns.contains(&"species".to_string()),
        "{ns:?}"
    );
}

#[test]
fn hydrus_url_classes_match_and_normalise() {
    let set = hydrus_fixture();
    let post = set
        .url_class_for("https://e621.net/posts/4117611?q=cheese_grater")
        .expect("post class");
    assert!(post.is_post(), "{}", post.name);
    assert_eq!(
        post.normalise("https://e621.net/posts/4117611?q=cheese_grater", false)
            .unwrap(),
        "https://e621.net/posts/4117611"
    );
    assert!(post.uses_api_url());
    assert_eq!(
        post.api_url("https://e621.net/posts/4117611").unwrap(),
        "https://e621.net/posts/4117611.json"
    );

    let gallery = set
        .url_class_for("https://e621.net/posts?tags=cheese_grater")
        .expect("gallery class");
    assert!(gallery.is_gallery(), "{}", gallery.name);
    let api = set
        .url_class_for("https://e621.net/posts.json?tags=cheese_grater&page=1")
        .expect("gallery api class");
    assert!(api.can_generate_next_gallery_page(), "{}", api.name);
    assert_eq!(
        api.next_gallery_page("https://e621.net/posts.json?tags=cheese_grater")
            .unwrap(),
        "https://e621.net/posts.json?limit=75&page=2&tags=cheese_grater"
    );

    // the stock classes cover e621.net only, not its sister sites
    assert!(set.url_class_for("https://e926.net/posts/1").is_none());
    assert!(set.url_class_for("https://example.com/posts/1").is_none());
    assert_eq!(
        set.gug_by_name("e621 tag search")
            .unwrap()
            .generate("blue_eyes blonde_hair")
            .unwrap(),
        "https://e621.net/posts/?page=1&tags=blue_eyes%20blonde_hair"
    );
}

#[test]
fn hydrus_plan_resolves_api_url_and_parser() {
    let set = hydrus_fixture();
    match set.plan("https://e621.net/posts/4117611").unwrap() {
        Plan::Parse {
            class,
            fetch_url,
            parser,
        } => {
            assert!(class.is_post());
            assert_eq!(fetch_url, "https://e621.net/posts/4117611.json");
            assert_eq!(parser.name, "e621 file page api parser");
        }
        other => panic!("{other:?}"),
    }
    match set
        .plan("https://e621.net/posts.json?tags=cheese_grater&page=1")
        .unwrap()
    {
        Plan::Parse { class, parser, .. } => {
            assert!(class.is_gallery());
            assert_eq!(parser.name, "e621 gallery page api parser");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn hydrus_api_parser_reads_a_post() {
    let set = hydrus_fixture();
    let parser = set
        .parsers
        .iter()
        .find(|p| p.name == "e621 file page api parser")
        .unwrap();
    // e621's API answer as the stock parser expects it (wrapped in "post")
    let doc = r#"{"post":{"id":1,"created_at":"2024-01-02T03:04:05.000-04:00",
      "file":{"url":"https://static1.e621.net/data/ab/cd/abcdef0123456789abcdef0123456789.png","md5":"abcdef0123456789abcdef0123456789","ext":"png"},
      "tags":{"general":["hat","blue"],"species":["cat"],"character":[],"copyright":[],"artist":["someone"],"invalid":[],"lore":[],"meta":["hi_res"]},
      "sources":["https://example.org/art/1"],"rating":"s","description":""}}"#;
    let posts = set
        .parse(parser, "https://e621.net/posts/1.json", doc)
        .unwrap();
    assert_eq!(posts.len(), 1, "{posts:?}");
    let p = &posts[0];
    let tags = p.tags();
    for t in ["creator:someone", "hat", "blue", "species:cat", "meta:hi res", "rating:safe"] {
        assert!(tags.contains(&t.to_string()), "{t}: {tags:?}");
    }
    assert_eq!(
        p.urls(&[URL_DESIRED], false),
        vec!["https://static1.e621.net/data/ab/cd/abcdef0123456789abcdef0123456789.png"]
    );
    assert!(
        p.urls(&[URL_SOURCE], false).contains(&"https://example.org/art/1".to_string()),
        "{:?}",
        p.urls(&[URL_SOURCE], false)
    );
    assert_eq!(p.hashes()[0].0, "md5");
    assert_eq!(p.timestamp(0), Some(1704179045), "2024-01-02 07:04:05 UTC");
}

#[test]
fn builtin_post_plan_and_parse() {
    let set = builtin();
    let url = "https://e926.net/posts/6896158";
    let (fetch_url, parser) = match set.plan(url).unwrap() {
        Plan::Parse {
            class,
            fetch_url,
            parser,
        } => {
            assert!(class.is_post());
            (fetch_url, parser)
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(
        fetch_url,
        "https://e926.net/posts/6896158.json?mode=extended"
    );
    assert_eq!(
        set.normalise("https://E926.net/posts/6896158?q=fav%3Ax#top"),
        "https://e926.net/posts/6896158"
    );

    let json = include_str!("../fixtures/e926_post_ext.json");
    let posts = set.parse(parser, &fetch_url, json).unwrap();
    assert_eq!(posts.len(), 1);
    let p = &posts[0];
    assert_eq!(
        p.urls(&[URL_DESIRED], true),
        vec!["https://static1.e926.net/data/12/c5/12c500384544008d2da1a13849d50de6.png"]
    );
    let sources = p.urls(&[URL_SOURCE], false);
    assert!(
        sources.contains(&"https://e926.net/posts/6896158".to_string()),
        "{sources:?}"
    );
    assert!(sources.iter().any(|s| s.contains("weasyl")), "{sources:?}");
    let tags = p.tags();
    assert!(tags.contains(&"rating:safe".to_string()), "{tags:?}");
    assert!(tags.iter().any(|t| t.starts_with("creator:")), "{tags:?}");
    assert!(tags.iter().any(|t| t.starts_with("species:")), "{tags:?}");
    assert!(
        tags.iter().any(|t| !t.contains(':')),
        "general tags present: {tags:?}"
    );
    assert_eq!(
        p.hashes(),
        vec![("md5".to_string(), hex("12c500384544008d2da1a13849d50de6"))]
    );
    assert!(p.timestamp(0).is_some());
    assert_eq!(p.notes().len(), 1);
    assert_eq!(p.notes()[0].0, "e926.net description");

    // Old-format URLs and other family members resolve too.
    assert!(
        matches!(set.plan("https://e621.net/post/show/1915926").unwrap(), Plan::Parse { fetch_url, .. } if fetch_url == "https://e621.net/posts/1915926.json?mode=extended")
    );
    assert!(matches!(
        set.plan("https://static1.e926.net/data/12/c5/12c500384544008d2da1a13849d50de6.png")
            .unwrap(),
        Plan::File { .. }
    ));
    assert!(matches!(
        set.plan("https://example.com/x.png").unwrap(),
        Plan::Unknown
    ));
}

#[test]
fn builtin_gallery_walks_pages() {
    let set = builtin();
    let gug = set.gug_by_name("e926.net tag search").unwrap();
    let first = gug.generate("rating:safe type:png").unwrap();
    assert_eq!(
        first,
        "https://e926.net/posts.json?tags=rating%3Asafe%20type%3Apng&limit=320&mode=extended&page=1"
    );
    let (class, fetch_url, parser) = match set.plan(&first).unwrap() {
        Plan::Parse {
            class,
            fetch_url,
            parser,
        } => (class, fetch_url, parser),
        other => panic!("{other:?}"),
    };
    assert!(class.is_gallery());
    let json = include_str!("../fixtures/e926_gallery_ext.json");
    let posts = set.parse(parser, &fetch_url, json).unwrap();
    assert_eq!(posts.len(), 3);
    for p in &posts {
        assert_eq!(p.urls(&[URL_DESIRED], true).len(), 1, "{p:?}");
        assert!(!p.tags().is_empty());
        assert!(p.hashes().len() == 1);
    }
    let next = set.next_gallery_url(class, &fetch_url, &posts).unwrap();
    assert_eq!(
        next,
        "https://e926.net/posts.json?limit=320&mode=extended&page=2&tags=rating%3Asafe%20type%3Apng"
    );
    // The plain site search URL resolves to the same API page.
    assert!(
        matches!(set.plan("https://e926.net/posts?tags=rating%3Asafe").unwrap(), Plan::Parse { fetch_url, .. } if fetch_url.contains("posts.json") && fetch_url.contains("mode=extended"))
    );
    let summary = set.summary();
    assert!(summary.gugs.iter().all(|g| g.functional), "{summary:?}");
}

#[test]
fn hydrus_objects_merge_over_builtin() {
    let mut set = builtin();
    let before = set.url_classes.len();
    set.merge(hydrus_fixture());
    assert_eq!(set.url_classes.len(), before + 6);
    // Our classes still win for e926 posts because they are at least as specific and come first.
    assert!(
        matches!(set.plan("https://e926.net/posts/6896158").unwrap(), Plan::Parse { fetch_url, .. } if fetch_url.ends_with(".json?mode=extended") || fetch_url.ends_with(".json"))
    );
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
        .collect()
}

/// What the companion extension is told about addresses before it follows
/// a page's thumbnails itself: the ones Hyrust reads are left to it.
#[test]
fn kinds_for_the_companion() {
    let set = builtin();
    assert_eq!(set.kind_of("https://e621.net/posts/4117611"), Some("post"));
    assert_eq!(set.kind_of("https://e621.net/posts?tags=fox"), Some("gallery"));
    assert_eq!(set.kind_of("https://example.org/gallery/12"), None);
}
