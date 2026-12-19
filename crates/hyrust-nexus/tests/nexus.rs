//! Nexus's readers on whole pages (written here in each site's layout,
//! every name invented), and the queue end to end against a local server:
//! a check that finds a new release and keeps its cover, a download that
//! lands on the "NAS" as an archive, and pausing one.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use hyrust_api_types::{GameBody, GameSource, NexusTaskState};
use hyrust_library::Library;
use hyrust_nexus::{Nexus, read};

const F95: &str = r#"<!DOCTYPE html><html><head>
<meta property="og:title" content="Lanterns of the Deep Wood [v0.9.2] [Mossbark Studio]">
<meta property="og:description" content="A walk through a wood of lanterns.">
</head><body>
<h1 class="p-title-value"><a href="/forums/games.2/?prefix_id=7"><span class="label label--gray" dir="auto">Ren'Py</span></a><span class="label-append">&nbsp;</span><a><span class="label label--blue">Completed</span></a> Lanterns of the Deep Wood [v0.9.2] [Mossbark Studio]</h1>
<div class="js-tagList"><a href="/tags/fantasy/" class="tagItem" dir="auto">fantasy</a><a href="/tags/male-protagonist/" class="tagItem" dir="auto">male protagonist</a></div>
<article class="message-body js-selectToQuote"><div class="bbWrapper">
<a href="https://attachments.f95zone.to/2024/05/111_banner.png" class="js-lbImage"><img src="https://attachments.f95zone.to/2024/05/thumb/111_banner.png" class="bbImage"></a><br>
<b>Overview:</b><br>A walk through a wood of lanterns, and what is under it.<br><br>
<b>Thread Updated</b>: 2024-05-01<br><b>Release Date</b>: 2024-04-30<br>
<b>Developer</b>: Mossbark Studio - <a href="https://www.patreon.com/x">Patreon</a><br>
<b>Censored</b>: No<br><b>Version</b>: 0.9.2<br><b>OS</b>: Windows, Linux<br><br>
<div class="bbCodeBlock bbCodeSpoiler"><button class="bbCodeSpoiler-button"><span class="bbCodeSpoiler-button-title">Changelog</span></button><div class="bbCodeBlock-content"><div class="bbCodeSpoiler-content">v0.9.2: a new path by the river.</div></div></div><br>
<b><span style="font-size: 18px">DOWNLOAD</span></b><br>
<b>Win/Linux</b>: <a href="https://mega.nz/file/abc#def" target="_blank" class="link link--external">MEGA</a> - <a href="https://pixeldrain.com/u/Px1" target="_blank" class="link link--external">PIXELDRAIN</a> - <a href="https://www.mediafire.com/file/k3y/lanterns.zip/file" class="link link--external">MEDIAFIRE</a><br>
<b>Mac</b>: <a href="https://f95zone.to/masked/abc" class="link link--external">GOFILE</a><br>
<b>Android</b>: <a href="https://pixeldrain.com/u/Px2" class="link link--external">PIXELDRAIN</a><br>
<a href="https://attachments.f95zone.to/2024/05/112_shot1.png" class="js-lbImage"><img src="https://attachments.f95zone.to/2024/05/thumb/112_shot1.png"></a>
<a href="https://attachments.f95zone.to/2024/05/113_shot2.png" class="js-lbImage"><img src="https://attachments.f95zone.to/2024/05/thumb/113_shot2.png"></a>
</div></article></body></html>"#;

#[test]
fn an_f95_thread_is_read() {
    let r = read::f95_thread(F95);
    assert_eq!(r.title.as_deref(), Some("Lanterns of the Deep Wood"));
    assert_eq!(r.version.as_deref(), Some("v0.9.2"));
    assert_eq!(r.developers, ["Mossbark Studio"]);
    assert_eq!(r.engine.as_deref(), Some("renpy"));
    assert!(r.tags.contains(&"status:completed".to_string()), "{:?}", r.tags);
    assert!(r.tags.contains(&"male protagonist".to_string()));
    assert_eq!(r.description.as_deref(), Some("A walk through a wood of lanterns, and what is under it."));
    assert_eq!(r.date_ms.map(read::day_string).as_deref(), Some("2024-05-01"));
    assert_eq!(r.notes.as_deref(), Some("v0.9.2: a new path by the river."));
    assert_eq!(r.cover.as_deref(), Some("https://attachments.f95zone.to/2024/05/111_banner.png"));
    assert_eq!(r.screenshots, ["https://attachments.f95zone.to/2024/05/112_shot1.png", "https://attachments.f95zone.to/2024/05/113_shot2.png"]);
    let l: Vec<(&str, &str, &str)> = r.links.iter().map(|l| (l.platform.as_str(), l.host.as_str(), l.how.as_str())).collect();
    assert_eq!(
        l,
        [
            ("windows", "mega", "browser"),
            ("windows", "pixeldrain", "nas"),
            ("windows", "mediafire", "nas"),
            ("mac", "f95zone", "browser"),
            ("android", "pixeldrain", "nas"),
        ]
    );
    assert_eq!(r.links[1].label, "Win/Linux: PIXELDRAIN");
}

#[test]
fn a_dlsite_page_is_read() {
    let html = r#"<html><head><meta property="og:image" content="https://img.dlsite.jp/modpub/images2/work/doujin/RJ01000000/RJ01234567_img_main.jpg">
<meta property="og:description" content="A short story about a lighthouse."></head><body>
<header id="header"><div class="search-suggestions"><div class="popular-keywords-list"><div class="popular-keyword-item"><a href="https://www.dlsite.com/maniax/fsr/=/genre/111/"><span>1</span> <span>Sailing</span></a></div></div></div></header>
<div class="popular-keywords-list"><a href="https://www.dlsite.com/maniax/fsr/=/genre/112/">Knitting</a></div>
<h1 id="work_name">The Lighthouse Keeper</h1>
<span class="maker_name"><a href="https://www.dlsite.com/maniax/circle/profile/=/maker_id/RG00000.html">Harbor Circle</a></span>
<table id="work_outline">
<tr><th>Release date</th><td><a>04/02/2023</a></td></tr>
<tr><th>Update information</th><td>05/30/2024</td></tr>
<tr><th>Genre</th><td><div class="main_genre"><a href="https://www.dlsite.com/maniax/fsr/=/genre/497/">Story Rich</a><a href="https://www.dlsite.com/maniax/fsr/=/genre/056/">Fantasy</a></div></td></tr>
</table>
<div class="work_article version_up"><h3>Update information</h3><p>05/30/2024 Fixed a crash on the second floor.</p></div>
</body></html>"#;
    let r = read::dlsite(html, "RJ01234567");
    assert_eq!(r.title.as_deref(), Some("The Lighthouse Keeper"));
    assert_eq!(r.developers, ["Harbor Circle"]);
    assert_eq!(r.tags, ["story rich", "fantasy"]);
    assert_eq!(r.version.as_deref(), Some("2024-05-30"), "the newest date stands for the version");
    assert!(r.notes.as_deref().unwrap().contains("Fixed a crash"));
    assert!(r.cover.as_deref().unwrap().ends_with("_img_main.jpg"));
    assert_eq!(r.links[0].url, "https://www.dlsite.com/maniax/download/=/product_id/RJ01234567.html");
    assert_eq!(r.links[0].how, "browser");
}

#[test]
fn an_itch_page_is_read() {
    let html = r#"<html><head><meta property="og:title" content="Paper Moons"><meta property="og:image" content="https://img.itch.zone/aW1nLzEyMzQ=/315x250%23c/abc.png"></head><body>
<div class="formatted_description user_formatted"><p>Fold the moons back into the sky.</p></div>
<div class="game_info_panel_widget"><table>
<tr><td>Updated</td><td><abbr title="14 June 2024 @ 09:12 UTC">Jun 14, 2024</abbr></td></tr>
<tr><td>Published</td><td><abbr title="02 March 2024 @ 11:00 UTC">Mar 02, 2024</abbr></td></tr>
<tr><td>Author</td><td><a href="https://inkwell.itch.io">Inkwell Co</a></td></tr>
<tr><td>Made with</td><td><a href="/games/made-with-renpy">Ren'Py</a></td></tr>
<tr><td>Tags</td><td><a href="/games/tag-cozy">Cozy</a>, <a href="/games/tag-puzzle">Puzzle</a></td></tr>
</table></div>
<div class="screenshot_list"><a href="https://img.itch.zone/s1.png"><img></a></div>
</body></html>"#;
    let r = read::itch_page(html);
    assert_eq!(r.title.as_deref(), Some("Paper Moons"));
    assert_eq!(r.version.as_deref(), Some("2024-06-14"));
    assert_eq!(r.developers, ["Inkwell Co"]);
    assert_eq!(r.engine.as_deref(), Some("renpy"));
    assert_eq!(r.tags, ["cozy", "puzzle"]);
    assert_eq!(r.description.as_deref(), Some("Fold the moons back into the sky."));
    assert_eq!(r.screenshots, ["https://img.itch.zone/s1.png"]);
}

/// Built like the site's real page (2026-12): the information rows, the
/// author line, the download cards, the screenshots and the tabs, around
/// a site menu whose links must not be taken for any of them.
#[test]
fn a_tfgames_page_is_read() {
    let html = r##"<html><head><meta property="og:title" content="Saltwind"><meta property="og:description" content="Short card text.">
<meta property="og:image" content="https://tfgames.site/gameimages/12/header_9.jpg"><meta name="author" content="Harbor Lights"></head><body>
<nav><a href="https://tfgames.site/?module=browse&amp;by=engine">Engine</a><a href="https://tfgames.site/?module=browse&amp;by=author">Author</a></nav>
<div class="viewgamesidecontainer"><div class="viewgameinfocontainer"><div class="viewgameheader">Game Information</div>
<div class="viewgameinfo"><div class="viewgameitemleft">Engine</div><div class="viewgameitemright">Ren'Py</div></div>
<div class="viewgameinfo"><div class="viewgameitemleft">Release Date</div><div class="viewgameitemright">Wed Oct 27, 2021 4:32 pm</div></div>
<div class="viewgameinfo"><div class="viewgameitemleft">Last Update</div><div class="viewgameitemright">Sat May 11, 2024 9:15 am</div></div>
<div class="viewgameinfo"><div class="viewgameitemleft">Version</div><div class="viewgameitemright">0.3.1</div></div>
<div class="viewgameinfo"><div class="viewgameitemleft">Likes</div><div class="viewgameitemright">12</div></div>
<div class="viewgameinfo"><div class="viewgameitemleft">TF Themes</div><div class="viewgameitemright"><a href="https://tfgames.site/?module=search&amp;transformation=5">Sailing</a>, <a href="https://tfgames.site/?module=search&amp;transformation=8">Islands</a></div></div>
<div class="viewgameinfo"><div class="viewgameitemleft">Multimedia</div><div class="viewgameitemright"><a href="https://tfgames.site/?module=search&amp;multimedia=2">Music</a></div></div>
<div class="viewgameinfo"><div class="viewgameitemleft">&nbsp;</div><div class="viewgameitemright"><a id="suggest-tags-btn" href="#">Suggest tags</a></div></div>
</div>
<div id="downloads"><div id="downloads-list">
<div class="download-card"><div class="download-card-header"><strong>Version 0.3</strong></div><div class="download-card-body"><div class="download-item"><div class="download-item-header">
<div class="download-link"><i class="fa-solid fa-download download-arrow"></i><a class="download-link-track" href="https://pixeldrain.com/u/abc">pixeldrain.com</a><i class="platform-icon fa-brands fa-windows"></i></div>
<div class="download-actions"><a class="ajax download-report" href="https://tfgames.site/modules/viewgame/reportdead.php?id=1">Report</a></div></div>
<div class="download-note">Mirror: <a class="download-link-track" href="https://mega.nz/file/x">mega.nz</a></div></div>
<div class="download-item"><div class="download-item-header"><div class="download-link"><a class="download-link-track" href="https://example.org/all.zip">example.org</a>
<i class="platform-icon fa-brands fa-windows"></i><i class="platform-icon fa-brands fa-linux"></i></div></div></div></div></div>
<div class="download-card older-version"><div class="download-card-header"><strong>Version 0.2</strong></div><div class="download-card-body">
<div class="download-link"><a class="download-link-track" href="https://pixeldrain.com/u/old">pixeldrain.com</a></div></div></div>
</div></div></div>
<div class="viewgamecontentcontainer"><div class="viewgame-header-card"><h1 class="visually-hidden">Saltwind</h1>
<div class="viewgamecontentauthor">by <a href="https://www.tfgames.site/phpbb3/memberlist.php?mode=viewprofile&amp;u=7">Harbor Lights</a> ( <a href="https://tfgames.site/index.php?module=search&amp;author=7">2 more by this author</a> )</div></div>
<div id="screenshots"><div class="screenshots-grid">
<div class="screenshot-item" data-full="/gameimages/12/ss_a.png"><img src="/gameimages/12/ss_a_thumb.jpg"></div>
<div class="screenshot-item nsfw" data-full="/gameimages/12/ss_b.png"><img src="/gameimages/12/ss_b_thumb.jpg"></div></div></div>
<div id="tabs"><ul class="tabs-nav"><li><a href="#tabs-1">Synopsis</a></li><li><a href="#tabs-4">Walkthrough</a></li><li><a href="#tabs-5">Changelog</a></li></ul>
<div id="tabs-1"><p>Sail between islands.</p><p>Find the lighthouse.</p></div>
<div id="tabs-4"><p>Go north.</p></div>
<div id="tabs-5"><p>0.3.1: new harbour.</p></div></div>
</div></body></html>"##;
    let r = read::tfgames(html);
    assert_eq!(r.title.as_deref(), Some("Saltwind"));
    assert_eq!(r.version.as_deref(), Some("0.3.1"));
    assert_eq!(r.engine.as_deref(), Some("renpy"));
    // the last update, not the release
    assert_eq!(r.date_ms.map(read::day_string).as_deref(), Some("2024-05-11"));
    assert_eq!(r.developers, ["Harbor Lights"]);
    assert_eq!(r.tags, ["sailing", "islands", "music"]);
    assert_eq!(r.description.as_deref(), Some("Sail between islands.\n\nFind the lighthouse."));
    assert_eq!(r.notes.as_deref(), Some("0.3.1: new harbour."));
    assert_eq!(r.cover.as_deref(), Some("https://tfgames.site/gameimages/12/header_9.jpg"));
    assert_eq!(r.screenshots, ["https://tfgames.site/gameimages/12/ss_a.png", "https://tfgames.site/gameimages/12/ss_b.png"]);
    // the current card's links only: none of the older version's, no report links
    let links: Vec<(&str, &str)> = r.links.iter().map(|l| (l.platform.as_str(), l.url.as_str())).collect();
    assert_eq!(links, [("windows", "https://pixeldrain.com/u/abc"), ("any", "https://mega.nz/file/x"), ("any", "https://example.org/all.zip")]);
}

/// A page saved from the site, `HYRUST_TFGAMES_PAGE`: what is read from it,
/// by shape and count only, never its text or addresses past the host.
#[test]
#[ignore]
fn tfgames_saved_page() {
    let Some(path) = std::env::var_os("HYRUST_TFGAMES_PAGE") else { return };
    let r = read::tfgames(&std::fs::read_to_string(path).unwrap());
    let host = |u: &str| u.split('/').nth(2).unwrap_or("").to_string();
    println!("title found: {}, developer found: {}, engine: {:?}, version: {:?}", r.title.is_some(), !r.developers.is_empty(), r.engine, r.version);
    println!("date: {:?}", r.date_ms.map(read::day_string));
    println!("tags: {}, description chars: {}, notes chars: {}", r.tags.len(), r.description.as_deref().map_or(0, str::len), r.notes.as_deref().map_or(0, str::len));
    println!("cover: {:?}, screenshots: {} on {:?}", r.cover.as_deref().map(host), r.screenshots.len(), r.screenshots.iter().map(|s| host(s)).collect::<std::collections::BTreeSet<_>>());
    println!("links: {:?}", r.links.iter().map(|l| (l.platform.clone(), host(&l.url), l.how.clone())).collect::<Vec<_>>());
}

// ---------------------------------------------------------------- the queue

/// A tiny PNG.
fn png() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0A, 0x49, 0x44,
        0x41, 0x54, 0x78, 0x9C, 0x63, 0, 1, 0, 0, 5, 0, 1, 0x0D, 0x0A, 0x2D, 0xB4, 0, 0, 0, 0, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

async fn until(lib: &Arc<Library>, id: u64, done: impl Fn(NexusTaskState) -> bool) -> hyrust_api_types::NexusTask {
    for _ in 0..200 {
        let t = lib.nexus_task(id).unwrap();
        if done(t.state) {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("task {id} never finished: {:?}", lib.nexus_task(id).unwrap());
}

#[tokio::test]
async fn a_check_finds_a_release_and_a_download_lands_on_the_nas() {
    let archive: Vec<u8> = (0..300_000u32).map(|i| (i % 7) as u8).collect();
    let served = archive.clone();
    let base = serve(
        Router::new()
            .route("/game", get(|| async { axum::response::Html(r#"<html><head><meta property="og:title" content="Meadowkeep"><meta property="og:description" content="Keep the meadow."><meta property="og:image" content="/cover.png"></head></html>"#) }))
            .route("/cover.png", get(|| async { ([("content-type", "image/png")], png()) }))
            .route("/files/meadowkeep-1.0.zip", get(move || {
                let served = served.clone();
                async move { ([("content-disposition", "attachment; filename=\"Meadowkeep 1.0.zip\"")], served) }
            })),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let lib = Arc::new(Library::init(dir.path().join("lib")).unwrap());
    let fetcher = Arc::new(hyrust_net::Fetcher::new(hyrust_net::NetConfig { per_domain_min_delay_ms: 0, ..Default::default() }).unwrap());
    let nexus = Nexus::new(Arc::clone(&lib), fetcher);
    nexus.start();

    let game = lib
        .add_game(&GameBody { title: Some("meadowkeep".into()), sources: Some(vec![GameSource { url: format!("{base}/game"), ..Default::default() }]), ..Default::default() }, None)
        .unwrap();
    // the og:image is relative here: the card reader leaves it, so give an absolute one
    let check = nexus.queue_check(vec![game.id]).await.unwrap();
    let done = until(&lib, check.id, |s| s == NexusTaskState::Done).await;
    assert_eq!(done.done, 1);
    let g = lib.game(game.id, &[]).unwrap();
    assert_eq!(g.title, "Meadowkeep");
    assert_eq!(g.description, "Keep the meadow.");
    assert!(g.sources[0].checked_ms.is_some());

    // a release with a link Nexus can fetch itself
    let read = hyrust_library::nexus_work::SiteRead {
        version: Some("1.0".into()),
        cover: Some(format!("{base}/cover.png")),
        links: vec![hyrust_api_types::GameLink {
            platform: "windows".into(),
            host: "localhost".into(),
            url: format!("{base}/files/meadowkeep-1.0.zip"),
            label: String::new(),
            how: "nas".into(),
        }],
        ..Default::default()
    };
    let (_, applied) = lib.apply_site_read(game.id, "", read).unwrap();
    assert_eq!(applied.pictures.len(), 1);
    let task = nexus.queue_download(&lib.game(game.id, &[]).unwrap(), "1.0", &format!("{base}/files/meadowkeep-1.0.zip")).await.unwrap();
    let done = until(&lib, task.id, |s| matches!(s, NexusTaskState::Done | NexusTaskState::Failed)).await;
    assert_eq!(done.state, NexusTaskState::Done, "{}", done.message);
    let g = lib.game(game.id, &[]).unwrap();
    assert_eq!(g.archives.len(), 1);
    assert_eq!(g.archives[0].name, "Meadowkeep 1.0.zip");
    assert_eq!(g.archives[0].size_bytes, 300_000);
    assert_eq!(g.archives[0].version, "1.0");
    let path = lib.game_archive(&g, "Meadowkeep 1.0.zip").unwrap();
    assert_eq!(std::fs::read(path).unwrap(), archive);
    assert_eq!(g.archives[0].sha256.len(), 64);

    // a link only a person can follow waits for one
    let task = nexus.queue_download(&g, "1.0", "https://mega.nz/file/abc#def").await.unwrap();
    let waiting = until(&lib, task.id, |s| s == NexusTaskState::Waiting).await;
    assert!(waiting.message.contains("browser"), "{}", waiting.message);
    nexus.shutdown();
}

#[tokio::test]
async fn queued_tasks_pause_resume_and_go_first() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Arc::new(Library::init(dir.path().join("lib")).unwrap());
    let fetcher = Arc::new(hyrust_net::Fetcher::new(hyrust_net::NetConfig::default()).unwrap());
    // not started: the tasks stay queued for the controls to move
    let nexus = Nexus::new(Arc::clone(&lib), fetcher);
    let a = lib.add_game(&GameBody { title: Some("a".into()), sources: Some(vec![GameSource { url: "http://127.0.0.1:9/a".into(), ..Default::default() }]), ..Default::default() }, None).unwrap();
    let b = lib.add_game(&GameBody { title: Some("b".into()), sources: Some(vec![GameSource { url: "http://127.0.0.1:9/b".into(), ..Default::default() }]), ..Default::default() }, None).unwrap();
    let ta = nexus.queue_check(vec![a.id, b.id]).await.unwrap();
    let tb = nexus.queue_check(vec![b.id]).await.unwrap();
    // one game asked for goes first
    let order: Vec<u64> = lib.nexus_tasks().unwrap().iter().map(|t| t.id).collect();
    assert_eq!(order, [tb.id, ta.id]);
    nexus.control(ta.id, "first").await.unwrap();
    let order: Vec<u64> = lib.nexus_tasks().unwrap().iter().map(|t| t.id).collect();
    assert_eq!(order, [ta.id, tb.id]);
    let paused = nexus.control(ta.id, "pause").await.unwrap().unwrap();
    assert_eq!(paused.state, NexusTaskState::Paused);
    let resumed = nexus.control(ta.id, "resume").await.unwrap().unwrap();
    assert_eq!(resumed.state, NexusTaskState::Queued);
    nexus.control(tb.id, "cancel").await.unwrap();
    assert!(nexus.control(tb.id, "remove").await.unwrap().is_none());
    assert_eq!(lib.nexus_tasks().unwrap().len(), 1);
    assert!(nexus.control(ta.id, "explode").await.is_err());
}
