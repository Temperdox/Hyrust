//! Migrate a small Hydrus-shaped database, then bring the library up to date
//! with a later version of it. The fixtures come from `fixtures/make.py`.

use std::path::PathBuf;

use hyrust_core::{FileId, FileMeta, Mime, ServiceKind, Sha256};
use hyrust_migrate::{Options, migrate};
use hyrust_store::Store;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn opts(dir: &str, update: bool) -> Options {
    Options {
        db_dir: fixture(dir),
        client_files: None,
        batch: 2,
        mapping_batch: 2,
        update,
        downloaders: true,
        subscriptions: true,
        subscriptions_active: false,
    }
}

fn hash(n: u8) -> Sha256 {
    Sha256([n; 32])
}

#[test]
fn update_follows_hydrus_and_keeps_hyrust_state() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::create(dir.path().join("hyrust.redb")).unwrap();
    let mut log = |_s: String| {};
    let report = migrate(&store, &opts("v1", false), &mut log).unwrap();
    assert!(report.all_match(), "{report:?}");

    let (my, trash, tags) = {
        let r = store.read().unwrap();
        let s = r.services().unwrap();
        let find = |k: ServiceKind| s.iter().find(|x| x.kind == k).unwrap().id;
        (find(ServiceKind::LocalFiles), find(ServiceKind::Trash), find(ServiceKind::LocalTags))
    };
    let id = |n: u8| -> FileId { store.read().unwrap().file_id_by_sha256(&hash(n)).unwrap().unwrap() };
    let (a, b, c) = (id(1), id(2), id(3));
    {
        let r = store.read().unwrap();
        assert_eq!(r.domain_bitmap(my).unwrap().len(), 3);
        assert_eq!(r.inbox_bitmap().unwrap().len(), 1);
        assert_eq!(r.file_tags(tags, a).unwrap().len(), 1);
        // species:dog -> species:cat, species:cat -> animal, applied to itself only.
        let siblings = r.tag_siblings(tags).unwrap();
        let parents = r.tag_parents(tags).unwrap();
        assert_eq!(siblings.len(), 1, "{siblings:?}");
        assert_eq!(parents.len(), 1, "{parents:?}");
        assert_eq!(r.tag(siblings[0].0).unwrap().unwrap().to_string(), "species:dog");
        assert_eq!(r.tag(siblings[0].1).unwrap().unwrap().to_string(), "species:cat");
        assert_eq!(r.tag(parents[0].1).unwrap().unwrap().to_string(), "animal");
        assert_eq!(r.tag_rule_sources(tags).unwrap(), None);
    }

    // Hyrust-side state that an update must keep: a file Hydrus never saw,
    // and an arranged import time on A.
    let d = {
        let mut w = store.write().unwrap();
        let outcome = w
            .add_file(FileMeta {
                sha256: hash(200),
                md5: None,
                sha1: None,
                blake3: None,
                size: 5,
                mime: Mime::ImagePng,
                width: Some(1),
                height: Some(1),
                duration_ms: None,
                num_frames: None,
                has_audio: None,
                import_time_ms: 1,
                modified_time_ms: None,
            })
            .unwrap();
        let d = outcome.id();
        w.set_domain_membership(my, &[(d, 1)], true).unwrap();
        w.set_inbox(&[d], true).unwrap();
        w.set_import_time(a, 4242).unwrap();
        w.commit().unwrap();
        d
    };

    // A fresh migration into a used library is refused; an update is not.
    assert!(migrate(&store, &opts("v2", false), &mut log).is_err());
    let report = migrate(&store, &opts("v2", true), &mut log).unwrap();
    assert!(report.all_match(), "{report:?}");
    let line = |what: &str| report.lines.iter().find(|l| l.what.contains(what)).map(|l| l.hyrust);
    assert_eq!(line("files new since"), Some(1));
    assert_eq!(line("joined hydrus service 1"), Some(1), "{report:?}");
    assert_eq!(line("left hydrus service 1"), Some(2), "{report:?}");
    assert_eq!(line("joined hydrus service 2"), Some(1));
    assert_eq!(line("mappings added in service 3"), Some(2), "{report:?}");
    assert_eq!(line("mappings removed in service 3"), Some(1), "{report:?}");

    let n = id(4);
    let r = store.read().unwrap();
    // Domains: A and N and the Hyrust-only D in my files, B in the trash, C nowhere.
    let my_now = r.domain_bitmap(my).unwrap();
    assert!(my_now.contains(a.raw()) && my_now.contains(n.raw()) && my_now.contains(d.raw()), "{my_now:?}");
    assert!(!my_now.contains(b.raw()) && !my_now.contains(c.raw()));
    assert_eq!(r.domain_bitmap(trash).unwrap().iter().collect::<Vec<_>>(), vec![b.raw()]);
    assert!(r.deletion_record(my, c).unwrap().is_some());
    assert!(r.deletion_record(my, b).unwrap().is_some());
    assert_eq!(r.file_count().unwrap(), 5, "C's metadata stays, as in Hydrus");
    // Inbox: N in, A out, D untouched.
    let inbox = r.inbox_bitmap().unwrap();
    assert!(inbox.contains(n.raw()) && inbox.contains(d.raw()) && !inbox.contains(a.raw()), "{inbox:?}");
    // Tags: A has fox only and remembers losing cat; N has bird.
    let a_tags = r.file_tags(tags, a).unwrap();
    assert_eq!(a_tags.len(), 1);
    let fox = r.tag_id(&"fox".parse().unwrap()).unwrap().unwrap();
    let cat = r.tag_id(&"species:cat".parse().unwrap()).unwrap().unwrap();
    assert_eq!(a_tags[0], fox);
    assert!(r.deleted_tag_bitmap(tags, cat).unwrap().contains(a.raw()));
    assert_eq!(r.file_tags(tags, n).unwrap().len(), 1);
    assert_eq!(r.file_tags(tags, b).unwrap().len(), 1, "B keeps cat");
    // A's arranged import time survived; N got Hydrus's.
    assert_eq!(r.file(a).unwrap().unwrap().meta.import_time_ms, 4242);
    assert_eq!(r.file(n).unwrap().unwrap().meta.import_time_ms, 1_700_000_000_000 + 90_000_000);

    // Running the same update again changes nothing.
    drop(r);
    let report = migrate(&store, &opts("v2", true), &mut log).unwrap();
    let line = |what: &str| report.lines.iter().find(|l| l.what.contains(what)).map(|l| l.hyrust);
    assert_eq!(line("files new since"), Some(0));
    assert_eq!(line("left hydrus service 1"), Some(0));
    assert_eq!(line("mappings added in service 3"), Some(0));
    assert_eq!(line("mappings removed in service 3"), Some(0));
}

/// Hydrus's downloader definitions and subscriptions come across once: the
/// newest version of each subscription, every query with its seen urls,
/// paused, and the gallery url generators; url classes for sites with
/// built-in definitions are left out. A later update changes none of it.
#[test]
fn downloaders_and_subscriptions_migrate_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::create(dir.path().join("hyrust.redb")).unwrap();
    let mut log = |_s: String| {};
    let report = migrate(&store, &opts("v1", false), &mut log).unwrap();
    assert!(report.all_match(), "{report:?}");
    let line = |what: &str| report.lines.iter().find(|l| l.what.starts_with(what)).map(|l| l.hyrust);
    assert_eq!(line("downloader gallery url generators"), Some(0), "both are for built-in sites");
    assert!(report.notes.iter().any(|n| n.contains("2 gallery url generators for sites with built-in definitions were replaced")), "{report:?}");
    assert_eq!(line("downloader url classes"), Some(1), "the made-up site; the e621 family is built in");
    assert_eq!(line("downloader parsers"), Some(1));
    assert_eq!(line("subscriptions"), Some(1));
    assert_eq!(line("subscription queries"), Some(2));
    assert_eq!(line("subscription seen urls"), Some(3100), "{report:?}");
    assert!(report.notes.iter().any(|n| n.contains("built-in definitions were left out")), "{report:?}");

    let r = store.read().unwrap();
    let imports = r.downloader_imports().unwrap();
    assert_eq!(imports.len(), 1);
    let mut set = hyrust_downloader::builtin();
    let builtin_classes = set.url_classes.len();
    let v: serde_json::Value = serde_json::from_str(&imports[0].1).unwrap();
    set.import_hydrus_json(&v).unwrap();
    assert!(set.gug_by_name("e926 tag search").is_none(), "a generator for a built-in site is not imported");
    assert!(set.gug_by_name("e926.net tag search").is_some());
    assert_eq!(set.url_classes.len(), builtin_classes + 1, "only the foreign url class is added");
    let foreign = set.url_class_for("https://example-booru.test/posts/123.json").expect("foreign class matches");
    assert!(set.parser_for(foreign).is_some(), "its parser and link came along");

    let subs = r.subscriptions().unwrap();
    assert_eq!(subs.len(), 1);
    let s: hyrust_api_types::SubscriptionInfo = serde_json::from_str(&subs[0].1).unwrap();
    assert_eq!(s.name, "test sub");
    assert_eq!(s.gug, "e926.net tag search", "the subscription points at the built-in generator");
    assert!(s.paused, "imported paused by default");
    assert_eq!((s.initial_file_limit, s.periodic_file_limit, s.check_period_secs), (100, 50, 0));
    assert_eq!(s.params.tags, vec!["from hydrus"]);
    assert_eq!(s.params.tag_service.as_deref(), Some("my tags"));
    assert_eq!(s.params.parsed_tag_service.as_deref(), Some("my tags"));
    assert!(s.params.archived && s.params.allow_deleted);
    assert_eq!(s.queries.len(), 2, "the newest version of the subscription wins");
    let fox = &s.queries[0];
    assert_eq!(fox.text, "fox solo");
    assert_eq!(fox.tags, vec!["hyrust test"]);
    assert_eq!(fox.last_status, "migrated");
    assert_eq!((fox.velocity_files, fox.velocity_window_secs), (3, 86400));
    assert!(!fox.dead && !fox.paused && fox.last_check_ms.is_some() && fox.next_check_ms.is_some());
    assert_eq!(fox.seen, 3100, "3000 posts and 100 direct file urls; never-tried and failed seeds do not count");
    assert_eq!(fox.last_new_file_ms, Some(1_700_010_000_000), "from hydrus's file seed cache status");
    let wolf = &s.queries[1];
    assert_eq!((wolf.name.as_str(), wolf.paused, wolf.dead, wolf.seen), ("wolves", true, true, 2));
    assert!(wolf.next_check_ms.is_none(), "a dead query is not scheduled");
    let seen = r.subscription_seen_urls(subs[0].0).unwrap();
    assert_eq!(seen.len(), 3100, "posts 1 and 2 were seen by both queries and count once");
    assert!(seen.iter().any(|u| u == "https://e926.net/posts/2999"));
    assert!(seen.iter().any(|u| u == "https://static1.e926.net/data/7.png"));
    assert!(!seen.iter().any(|u| u == "https://e926.net/posts/9000"), "a never-tried seed is not seen");
    assert!(!seen.iter().any(|u| u == "https://e926.net/posts/777777"), "the old version's log is not used");
    drop(r);

    // Blank the field as an older import would have left it; the update fills it in.
    {
        let mut w = store.write().unwrap();
        let mut s: hyrust_api_types::SubscriptionInfo = serde_json::from_str(&w.subscription(subs[0].0).unwrap().unwrap()).unwrap();
        s.queries[0].last_new_file_ms = None;
        s.gug = "e926 tag search".into();
        w.put_subscription(subs[0].0, &serde_json::to_string(&s).unwrap()).unwrap();
        // An earlier migration's import, with the stale generators still in it.
        let old_manager = serde_json::json!([[26, 3, []], [26, 3, []], [26, 3, []], [26, 3, []], [33, 1, []], [26, 3, []], [26, 3, []], [26, 3, []], []]);
        w.add_downloader_import(&serde_json::to_string(&old_manager).unwrap()).unwrap();
        w.commit().unwrap();
    }
    let report = migrate(&store, &opts("v2", true), &mut log).unwrap();
    assert!(report.all_match(), "{report:?}");
    let r = store.read().unwrap();
    assert_eq!(r.subscriptions().unwrap().len(), 1, "no duplicate subscription");
    let s: hyrust_api_types::SubscriptionInfo = serde_json::from_str(&r.subscriptions().unwrap()[0].1).unwrap();
    assert_eq!(s.queries[0].last_new_file_ms, Some(1_700_010_000_000), "filled in on update");
    assert_eq!(s.gug, "e926.net tag search", "an old generator name is swapped for the built-in on update");
    assert!(report.notes.iter().any(|n| n.contains("filled in")), "{report:?}");
    assert_eq!(r.downloader_imports().unwrap().len(), 1, "no duplicate downloader import");
    assert!(report.notes.iter().any(|n| n.contains("already present")), "{report:?}");
}

#[test]
fn inspect_counts_hydrus_files_and_finds_client_files() {
    let info = hyrust_migrate::inspect(&fixture("v1")).unwrap();
    assert_eq!(info.files, 3);
    assert!(!info.running);
    assert!(info.problem.is_none(), "{:?}", info.problem);
    let l = info.locations.unwrap();
    assert_eq!(l.files, fixture("v1").join("client_files"));
    assert_eq!(l.thumbnails, l.files);
    assert!(hyrust_migrate::is_hydrus_dir(&fixture("v1")));
}

#[test]
fn inspect_follows_moved_media() {
    let l = hyrust_migrate::file_locations(&fixture("v2")).unwrap();
    assert_eq!(l.files, fixture("v2").join("media"));
    assert_eq!(l.thumbnails, fixture("v2").join("thumbs"));
}
