//! Reading a game's page: what each site says about it (title, developer,
//! version, tags, pictures, description, what changed) and where its files
//! are. Pure functions of the page's text, so they are tested on pages
//! written for the tests and never touch a site.
//!
//! - **F95zone** (`f95zone.to/threads/<slug>.<id>/`): the thread title packs
//!   title, version and developer (`Title [v0.9.1] [Developer]`), the
//!   prefixes say the engine, the first post has the tags, the "Thread
//!   Updated" and "Release Date" lines, a changelog spoiler and a DOWNLOAD
//!   section of `Platform: HOST - HOST` lines. Screenshots are the lightbox
//!   anchors (`js-lbImage`), never the `/thumb/` copies (GameVault learnt
//!   that the hard way). Its latest-updates listing
//!   (`/sam/latest_alpha/latest_data.php`) is JSON and says each thread's
//!   version, so scheduled checks open only threads that changed.
//! - **DLsite** (read with `locale=en_US` for the site's own English genre
//!   names): `#work_name`, `.maker_name`, the genre links, the outline
//!   table's release and update dates. Works are not versioned, so the
//!   newest of those dates stands for the version.
//! - **itch.io**: the page's card and its "More information" table (the
//!   Updated date stands for the version without an API key); with one,
//!   the uploads API says each file's platform and build version.
//! - **TFGamesSite**: the "Game Information" rows (engine, version, last
//!   update, the theme lists as tags), the author, the current version's
//!   download card, the full screenshots and the synopsis and changelog tabs.
//! - Anything else: the OpenGraph card.

use std::sync::LazyLock;

use hyrust_api_types::GameLink;
use hyrust_library::nexus_work::SiteRead;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("a selector written here")
}

fn text_of(e: ElementRef<'_>) -> String {
    squeeze(&e.text().collect::<Vec<_>>().join(" "))
}

/// Runs of white space as one space, trimmed.
pub fn squeeze(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn unescape(s: &str) -> String {
    html_escape::decode_html_entities(s).into_owned()
}

/// The page's OpenGraph card: `og:title`, `og:description`, `og:image`.
pub fn card(doc: &Html) -> (Option<String>, Option<String>, Option<String>) {
    let meta = |name: &str| {
        let s = sel(&format!("meta[property='{name}'], meta[name='{name}']"));
        doc.select(&s).find_map(|m| m.value().attr("content").map(|c| squeeze(&unescape(c)))).filter(|c| !c.is_empty())
    };
    (meta("og:title"), meta("og:description").or_else(|| meta("description")), meta("og:image"))
}

/// A tag off a site as the tag system keeps it: lower case, no edge spaces.
fn tag(raw: &str) -> Option<String> {
    let t = squeeze(raw).to_lowercase();
    (!t.is_empty() && t.len() <= 60).then_some(t)
}

/// An engine's name in Nexus's words, from what a site calls it.
pub fn engine_of(label: &str) -> Option<&'static str> {
    let l = label.to_lowercase().replace(['\'', ' ', '-', '.'], "");
    Some(match l.as_str() {
        "renpy" => "renpy",
        "unity" => "unity",
        "rpgm" | "rpgmaker" | "rpgmakermv" | "rpgmakermz" | "rpgmakervxace" => "rpgm",
        "html" | "html5" | "twine" | "sugarcube" => "html",
        "unreal" | "unrealengine" | "ue4" | "ue5" => "unreal",
        "flash" => "flash",
        "java" => "java",
        "qsp" => "qsp",
        "rags" => "rags",
        "webgl" => "webgl",
        "wolfrpg" | "wolf" => "wolf",
        "godot" => "godot",
        "tyrano" | "tyranobuilder" => "tyrano",
        "adrift" => "adrift",
        "tads" => "tads",
        "others" | "other" => "other",
        _ => return None,
    })
}

// ---------------------------------------------------------------- dates

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/// Days since 1970 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn ms_of(y: i64, m: u32, d: u32) -> Option<u64> {
    if !(1990..=2200).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    u64::try_from(days_from_civil(y, m, d) * 86_400_000).ok()
}

/// A day in any of the forms these sites write: `2024-05-01`,
/// `2024/05/01`, `05/01/2024` (month first, DLsite's English pages),
/// `1 May 2024`, `May 1, 2024`. Midnight UTC, ms since 1970.
pub fn date_ms(text: &str) -> Option<u64> {
    static YMD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{4})[-/.](\d{1,2})[-/.](\d{1,2})").unwrap());
    static MDY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{1,2})/(\d{1,2})/(\d{4})").unwrap());
    static DMY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(\d{1,2})(?:st|nd|rd|th)?\s+([a-z]{3})[a-z]*\.?,?\s+(\d{4})").unwrap());
    static MDY_WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)([a-z]{3})[a-z]*\.?\s+(\d{1,2})(?:st|nd|rd|th)?,?\s+(\d{4})").unwrap());
    let month = |w: &str| MONTHS.iter().position(|m| w.to_lowercase().starts_with(m)).map(|i| i as u32 + 1);
    if let Some(c) = YMD.captures(text) {
        return ms_of(c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?);
    }
    if let Some(c) = MDY.captures(text) {
        return ms_of(c[3].parse().ok()?, c[1].parse().ok()?, c[2].parse().ok()?);
    }
    if let Some(c) = DMY.captures(text)
        && let Some(m) = month(&c[2])
    {
        return ms_of(c[3].parse().ok()?, m, c[1].parse().ok()?);
    }
    if let Some(c) = MDY_WORDS.captures(text)
        && let Some(m) = month(&c[1])
    {
        return ms_of(c[3].parse().ok()?, m, c[2].parse().ok()?);
    }
    None
}

/// `2024-05-01` for a day, as DLsite's and itch.io's stand-in version.
pub fn day_string(ms: u64) -> String {
    let days = (ms / 86_400_000) as i64;
    // civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

// ---------------------------------------------------------------- links

/// Who holds a file, from its address.
pub fn host_of(url: &str) -> String {
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_lowercase)).unwrap_or_default();
    let host = host.trim_start_matches("www.");
    for (needle, name) in [
        ("pixeldrain.", "pixeldrain"),
        ("gofile.", "gofile"),
        ("mediafire.", "mediafire"),
        ("mega.nz", "mega"),
        ("mega.co.nz", "mega"),
        ("workupload.", "workupload"),
        ("itch.io", "itch"),
        ("itch.zone", "itch"),
        ("dlsite.", "dlsite"),
        ("drive.google.", "google drive"),
        ("dropbox.", "dropbox"),
        ("anonfiles.", "anonfiles"),
        ("uploadhaven.", "uploadhaven"),
        ("nopy.", "nopy"),
        ("f95zone.to", "f95zone"),
        ("tfgames.site", "tfgames"),
        ("patreon.", "patreon"),
        ("subscribestar.", "subscribestar"),
    ] {
        if host.contains(needle) {
            return name.to_string();
        }
    }
    // an address by number is said as it is; a name by its own part
    if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
        return host.to_string();
    }
    host.split('.').rev().nth(1).unwrap_or(host).to_string()
}

/// Archive and installer file endings Nexus fetches directly.
const FILE_ENDINGS: [&str; 9] = [".zip", ".7z", ".rar", ".tar.gz", ".tgz", ".tar.xz", ".exe", ".apk", ".dmg"];

/// Whether Nexus can fetch a link to the NAS itself (`nas`), or a person
/// must (`browser`: captchas, masked links, mega's encryption, sign-ins).
pub fn how_for(url: &str) -> &'static str {
    let lower = url.to_lowercase();
    let path = lower.split(['?', '#']).next().unwrap_or("");
    if lower.contains("f95zone.to/masked/") {
        return "browser";
    }
    match host_of(url).as_str() {
        // a single file (`/u/<id>`); a list (`/l/`) is for a person to pick from
        "pixeldrain" if path.contains("/u/") || path.contains("/api/file/") => "nas",
        "mediafire" if path.contains("/file/") => "nas",
        "itch" if lower.contains("api.itch.io/uploads/") => "nas",
        _ if FILE_ENDINGS.iter().any(|e| path.ends_with(e)) => "nas",
        _ => "browser",
    }
}

/// The platform a download line names: `windows`, `linux`, `mac`,
/// `android`, or `any`. A line for two (Win/Linux) is the first.
pub fn platform_of(label: &str) -> String {
    let l = label.to_lowercase();
    let words: Vec<&str> = l.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has = |w: &[&str]| words.iter().any(|x| w.contains(x));
    if has(&["win", "windows", "pc", "win64", "win32"]) {
        "windows"
    } else if has(&["linux"]) {
        "linux"
    } else if has(&["mac", "macos", "osx"]) {
        "mac"
    } else if has(&["android", "apk"]) {
        "android"
    } else {
        "any"
    }
    .to_string()
}

fn link(platform: &str, url: &str, label: &str) -> GameLink {
    GameLink { platform: platform.to_string(), host: host_of(url), url: url.to_string(), label: squeeze(label), how: how_for(url).to_string() }
}

// ---------------------------------------------------------------- F95zone

/// F95's thread title: `Title [v0.9.1] [Developer]`, after any prefixes.
/// Gives (title, version, developer).
pub fn f95_title(raw: &str) -> (String, Option<String>, Option<String>) {
    static PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[A-Za-z0-9'./ ]{1,18}\s+-\s+)+").unwrap());
    static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]{1,80})\]").unwrap());
    let raw = squeeze(&unescape(raw));
    let raw = raw.trim_end_matches(" | F95zone").to_string();
    let body = PREFIX.replace(&raw, "").to_string();
    let brackets: Vec<String> = BRACKETS.captures_iter(&body).map(|c| squeeze(&c[1])).collect();
    let title = squeeze(&BRACKETS.replace_all(&body, ""));
    let version = brackets.iter().find(|b| {
        let b = b.trim_start_matches(['v', 'V']);
        b.starts_with(|c: char| c.is_ascii_digit()) || ["final", "completed", "ch.", "chapter", "episode", "ep."].iter().any(|w| b.to_lowercase().starts_with(w))
    });
    // the developer is the last bracket that is not the version
    let developer = brackets.iter().rev().find(|b| Some(*b) != version).cloned();
    (if title.is_empty() { raw.clone() } else { title }, version.cloned(), developer)
}

/// Read an F95zone thread page.
pub fn f95_thread(html: &str) -> SiteRead {
    let doc = Html::parse_document(html);
    // the card's picture is never used: on F95zone it is the site's logo
    let (og_title, og_desc, _logo) = card(&doc);
    let h1 = doc.select(&sel("h1.p-title-value")).next();
    // the heading's own words, without its prefix labels
    let raw_title = h1
        .map(|h| {
            let mut t = text_of(h);
            for label in h.select(&sel(".label, .label-append")) {
                let l = text_of(label);
                if !l.is_empty()
                    && let Some(rest) = t.trim_start().strip_prefix(l.as_str())
                {
                    t = rest.to_string();
                }
            }
            squeeze(&t)
        })
        .filter(|t| !t.is_empty())
        .or(og_title)
        .unwrap_or_default();
    let (title, version, developer) = f95_title(&raw_title);
    let mut read = SiteRead { title: Some(title), version, ..Default::default() };
    if let Some(d) = developer {
        read.developers = vec![d];
    }
    // prefixes: the engine, and the state (Completed, Onhold, Abandoned)
    if let Some(h1) = h1 {
        for label in h1.select(&sel(".label, [class*='label']")) {
            let l = text_of(label);
            if let Some(e) = engine_of(&l) {
                read.engine.get_or_insert_with(|| e.to_string());
            } else if let Some(t) = tag(&l) {
                read.tags.push(format!("status:{t}"));
            }
        }
    }
    for a in doc.select(&sel("a.tagItem, .js-tagList a[href*='/tags/']")) {
        if let Some(t) = tag(&text_of(a)) {
            read.tags.push(t);
        }
    }
    read.tags.dedup();
    // the first post
    let post = doc.select(&sel("article.message-body .bbWrapper, .message-body .bbWrapper")).next();
    if let Some(post) = post {
        let text = text_of(post);
        read.description = overview(&text).or(og_desc);
        if let Some(d) = line_after(&text, &["Thread Updated", "Updated"]).and_then(|v| date_ms(&v)) {
            read.date_ms = Some(d);
        } else if let Some(d) = line_after(&text, &["Release Date"]).and_then(|v| date_ms(&v)) {
            read.date_ms = Some(d);
        }
        if read.version.is_none() {
            read.version = line_after(&text, &["Version"]).map(|v| v.split_whitespace().next().unwrap_or("").to_string()).filter(|v| !v.is_empty());
        }
        if read.developers.is_empty()
            && let Some(d) = line_after(&text, &["Developer"])
        {
            read.developers = vec![d.split(" - ").next().unwrap_or(&d).trim().to_string()];
        }
        // the changelog spoiler
        for spoiler in post.select(&sel(".bbCodeSpoiler")) {
            let head = spoiler.select(&sel(".bbCodeSpoiler-button")).next().map(text_of).unwrap_or_default();
            if head.to_lowercase().contains("changelog") {
                let body = spoiler.select(&sel(".bbCodeBlock-content, .bbCodeSpoiler-content")).next().map(text_of).unwrap_or_default();
                read.notes = Some(body.chars().take(4000).collect());
                break;
            }
        }
        read.links = f95_downloads(&post.html());
        // screenshots: the lightbox pictures, full size: links (`href`) and
        // the wrappers of a post's own pictures (`div.bbImageWrapper`,
        // `data-src`), as F95zone posts them
        let mut shots: Vec<String> = Vec::new();
        for a in post.select(&sel(".js-lbImage, [class*='js-lbImage']")) {
            let v = a.value();
            if let Some(h) = v.attr("href").or_else(|| v.attr("data-src")).filter(|h| h.starts_with("https://attachments.f95zone.to/") && !h.contains("/thumb/"))
                && !shots.iter().any(|s| s == h)
            {
                shots.push(h.to_string());
            }
        }
        // as GameVault read them: the cover is the post's first full-size
        // attachment however it is posted (a banner is often a plain
        // picture, not a lightbox one); the screenshots are the lightbox
        // ones, or every attachment when it has none (lazy images, a
        // browser's copy of the page)
        let every = f95_attachments(&post.html());
        read.cover = every.first().or(shots.first()).cloned();
        let gallery = if shots.is_empty() { every } else { shots };
        read.screenshots = gallery.into_iter().filter(|s| Some(s) != read.cover.as_ref()).take(12).collect();
    } else {
        read.description = og_desc;
    }
    // not found in the post: anywhere on the page
    if read.cover.is_none() {
        let mut shots = f95_attachments(html);
        if !shots.is_empty() {
            read.cover = Some(shots.remove(0));
            read.screenshots = shots.into_iter().take(12).collect();
        }
    }
    read
}

/// Full-size F95zone attachment pictures in `html`, in order, once each:
/// `https://` or `//` addresses ending in a picture type. A small
/// `/thumb/` copy stands for its full-size one (the same address without
/// `thumb/`), and is skipped when that one is there too.
pub fn f95_attachments(html: &str) -> Vec<String> {
    static ATTACHMENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)(?:https:)?//attachments\.f95zone\.to/[^"'\s<>()]+?\.(?:jpe?g|png|webp|gif|avif)"#).unwrap());
    let mut out: Vec<String> = Vec::new();
    for m in ATTACHMENT.find_iter(html) {
        let mut url = m.as_str().to_string();
        if url.starts_with("//") {
            url.insert_str(0, "https:");
        }
        let url = url.replace("/thumb/", "/");
        if !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

/// The text after a label in a post's lines (`Version: 0.9`), up to the
/// next label.
fn line_after(text: &str, labels: &[&str]) -> Option<String> {
    static NEXT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\s(Thread Updated|Release Date|Developer|Censored|Version|OS|Language|Store|Genre|Prequel|Sequel|Overview|Installation|Changelog|Developer Notes|DOWNLOAD|Updated|Platform|Translator|Voiced|Publisher|Other games)\s*:").unwrap()
    });
    for label in labels {
        let re = Regex::new(&format!(r"(?i)(?:^|\s){}\s*:\s*", regex::escape(label))).ok()?;
        if let Some(m) = re.find(text) {
            let rest = &text[m.end()..];
            let end = NEXT.find(rest).map_or(rest.len().min(200), |n| n.start());
            let v = squeeze(&rest[..end]);
            if !v.is_empty() {
                return Some(v.chars().take(200).collect());
            }
        }
    }
    None
}

/// The post's overview: the text after "Overview:" up to the next label.
fn overview(text: &str) -> Option<String> {
    let i = text.to_lowercase().find("overview:")?;
    let rest = &text[i + "overview:".len()..];
    static STOP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\s(Thread Updated|Release Date|Developer|Censored|Version|OS|Language|Genre|Installation|Changelog|DOWNLOAD)\s*:").unwrap());
    let end = STOP.find(rest).map_or(rest.len(), |m| m.start());
    let v = squeeze(&rest[..end]);
    (!v.is_empty()).then(|| v.chars().take(6000).collect())
}

/// The DOWNLOAD section of a first post: lines of `Platform: <a>HOST</a> -
/// <a>HOST</a>`, read line by line after the word DOWNLOAD.
pub fn f95_downloads(post_html: &str) -> Vec<GameLink> {
    static A: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)<a\s[^>]*href="([^"]+)"[^>]*>(.*?)</a>"#).unwrap());
    static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]+>").unwrap());
    let lower = post_html.to_lowercase();
    let Some(at) = lower.rfind(">download<").or_else(|| lower.rfind("download</")).or_else(|| lower.rfind("download:")) else {
        return Vec::new();
    };
    let section = &post_html[at..];
    let mut out: Vec<GameLink> = Vec::new();
    for line in section.split("<br") {
        let line = line.trim_start_matches(['/', '>', ' ']);
        let first_link = A.find(line).map_or(line.len(), |m| m.start());
        let label = squeeze(&unescape(&TAGS.replace_all(&line[..first_link], " "))).trim_matches([':', '-', ' ', '>']).to_string();
        let platform = platform_of(&label);
        for c in A.captures_iter(line) {
            let href = unescape(&c[1]);
            let picture = [".png", ".jpg", ".jpeg", ".gif", ".webp"].iter().any(|e| href.to_lowercase().split('?').next().unwrap_or("").ends_with(e));
            if !href.starts_with("http") || picture || href.contains("attachments.f95zone.to") || href.contains("f95zone.to/threads/") || href.contains("f95zone.to/members/") {
                continue;
            }
            let name = squeeze(&unescape(&TAGS.replace_all(&c[2], " ")));
            if out.iter().any(|l| l.url == href) {
                continue;
            }
            let shown = if label.is_empty() { name } else { format!("{label}: {name}") };
            out.push(link(&platform, &href, &shown));
        }
        if out.len() >= 60 {
            break;
        }
    }
    out
}

/// One thread in F95's latest-updates listing.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct F95Latest {
    pub thread_id: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub creator: String,
    #[serde(default)]
    pub version: String,
    /// When it was last updated, seconds since 1970.
    #[serde(default)]
    pub ts: u64,
}

/// F95's latest-updates listing (`latest_data.php?cmd=list&cat=games`).
pub fn f95_latest(json: &str) -> Option<Vec<F95Latest>> {
    #[derive(Deserialize)]
    struct Msg {
        data: Vec<F95Latest>,
    }
    #[derive(Deserialize)]
    struct Answer {
        status: String,
        msg: Msg,
    }
    let a: Answer = serde_json::from_str(json).ok()?;
    (a.status == "ok").then_some(a.msg.data)
}

/// The listing's address: `page` from 1, newest first, 90 a page.
pub fn f95_latest_url(page: u32) -> String {
    format!("https://f95zone.to/sam/latest_alpha/latest_data.php?cmd=list&cat=games&page={page}&sort=date&rows=90")
}

// ---------------------------------------------------------------- DLsite

/// Read a DLsite product page (asked for with `locale=en_US`).
pub fn dlsite(html: &str, product: &str) -> SiteRead {
    let doc = Html::parse_document(html);
    let (og_title, og_desc, og_image) = card(&doc);
    let mut read = SiteRead {
        title: doc.select(&sel("#work_name")).next().map(text_of).filter(|t| !t.is_empty()).or(og_title),
        description: og_desc,
        engine: None,
        ..Default::default()
    };
    if let Some(m) = doc.select(&sel(".maker_name a, span.maker_name")).next() {
        read.developers = vec![text_of(m)];
    }
    for a in doc.select(&sel("a[href*='/genre/']")) {
        // the site's own search box lists its ten most popular genres on
        // every page ("1 ...", "2 ..."): they are not this work's
        if a.ancestors().filter_map(ElementRef::wrap).any(|e| {
            matches!(e.value().name(), "header" | "footer" | "nav") || e.value().classes().any(|c| c.starts_with("popular-keyword") || c.starts_with("search-suggestion"))
        }) {
            continue;
        }
        if let Some(t) = tag(&text_of(a)) {
            read.tags.push(t);
        }
    }
    read.tags.dedup();
    // the outline table: release date, and the newest update
    let mut newest: Option<u64> = None;
    for row in doc.select(&sel("#work_outline tr, table.work_outline tr")) {
        let th = row.select(&sel("th")).next().map(text_of).unwrap_or_default().to_lowercase();
        let td = row.select(&sel("td")).next().map(text_of).unwrap_or_default();
        let dated = th.contains("release") || th.contains("update") || th.contains("販売日") || th.contains("更新");
        if dated && let Some(d) = date_ms(&td) {
            newest = Some(newest.map_or(d, |n| n.max(d)));
        }
    }
    // the update notes (`.work_article.version_up`): the newest is first
    if let Some(up) = doc.select(&sel(".version_up, .work_update")).next() {
        let t = text_of(up);
        if let Some(d) = date_ms(&t) {
            newest = Some(newest.map_or(d, |n| n.max(d)));
        }
        read.notes = Some(t.chars().take(4000).collect());
    }
    if let Some(d) = newest {
        read.version = Some(day_string(d));
        read.date_ms = Some(d);
    }
    let mut pictures: Vec<String> = Vec::new();
    if let Some(i) = og_image {
        pictures.push(i);
    }
    for img in doc.select(&sel("[data-src*='img.dlsite.jp'], img[src*='img.dlsite.jp']")) {
        let src = img.value().attr("data-src").or_else(|| img.value().attr("src")).unwrap_or("");
        let src = if src.starts_with("//") { format!("https:{src}") } else { src.to_string() };
        if src.starts_with("https://") && !pictures.contains(&src) {
            pictures.push(src);
        }
    }
    if !pictures.is_empty() {
        read.cover = Some(pictures.remove(0));
    }
    read.screenshots = pictures.into_iter().take(12).collect();
    // bought works are downloaded signed in: the browser's
    if !product.is_empty() {
        let url = format!("https://www.dlsite.com/maniax/download/=/product_id/{product}.html");
        read.links = vec![GameLink { platform: "windows".into(), host: "dlsite".into(), url, label: "your purchase".into(), how: "browser".into() }];
    }
    read
}

// ---------------------------------------------------------------- itch.io

/// Read an itch.io game page.
pub fn itch_page(html: &str) -> SiteRead {
    let doc = Html::parse_document(html);
    let (og_title, og_desc, og_image) = card(&doc);
    let mut read = SiteRead { title: og_title, description: og_desc, cover: og_image, ..Default::default() };
    if let Some(d) = doc.select(&sel(".formatted_description")).next().map(text_of).filter(|d| !d.is_empty()) {
        read.description = Some(d.chars().take(6000).collect());
    }
    for row in doc.select(&sel(".game_info_panel_widget tr, .info_panel_wrapper tr")) {
        let cells: Vec<ElementRef<'_>> = row.select(&sel("td")).collect();
        let [label, value, ..] = cells.as_slice() else { continue };
        let label = text_of(*label).to_lowercase();
        match label.as_str() {
            "updated" | "published" => {
                let when = value.select(&sel("abbr")).next().and_then(|a| a.value().attr("title").map(str::to_string)).unwrap_or_else(|| text_of(*value));
                if let Some(d) = date_ms(&when) {
                    // the newer of the two
                    if read.date_ms.is_none_or(|old| d > old) {
                        read.date_ms = Some(d);
                    }
                }
            }
            "author" | "authors" => read.developers = value.select(&sel("a")).map(text_of).filter(|a| !a.is_empty()).collect(),
            "tags" | "genre" => {
                for a in value.select(&sel("a")) {
                    if let Some(t) = tag(&text_of(a)) {
                        read.tags.push(t);
                    }
                }
            }
            "made with" => {
                read.engine = value.select(&sel("a")).find_map(|a| engine_of(&text_of(a))).map(str::to_string);
            }
            _ => {}
        }
    }
    if let Some(d) = read.date_ms {
        read.version = Some(day_string(d));
    }
    for img in doc.select(&sel(".screenshot_list a")) {
        if let Some(h) = img.value().attr("href").filter(|h| h.starts_with("https://")) {
            read.screenshots.push(h.to_string());
        }
    }
    read.screenshots.truncate(12);
    read
}

/// itch.io's `data.json` beside a game page: its numeric id.
pub fn itch_game_id(json: &str) -> Option<u64> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    v["id"].as_u64()
}

/// The uploads API (`api.itch.io/games/<id>/uploads`): each file with its
/// platforms, and the newest build's version when the game uses butler.
/// Gives the links (each a download through the API, `api_key` added by
/// the caller) and the newest version.
pub fn itch_uploads(json: &str) -> (Vec<GameLink>, Option<String>) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return (Vec::new(), None) };
    let mut links = Vec::new();
    let mut version: Option<(String, String)> = None;
    for u in v["uploads"].as_array().into_iter().flatten() {
        let Some(id) = u["id"].as_u64() else { continue };
        let traits: Vec<&str> = u["traits"].as_array().into_iter().flatten().filter_map(|t| t.as_str()).collect();
        let on = |p: &str, t: &str| u[p].as_bool().unwrap_or(false) || traits.contains(&t);
        let platform = if on("p_windows", "p_windows") {
            "windows"
        } else if on("p_linux", "p_linux") {
            "linux"
        } else if on("p_osx", "p_osx") {
            "mac"
        } else if on("p_android", "p_android") {
            "android"
        } else {
            "any"
        };
        let name = u["display_name"].as_str().filter(|s| !s.is_empty()).or_else(|| u["filename"].as_str()).unwrap_or("file");
        let url = format!("https://api.itch.io/uploads/{id}/download");
        links.push(GameLink { platform: platform.into(), host: "itch".into(), url, label: name.to_string(), how: "nas".into() });
        let updated = u["updated_at"].as_str().unwrap_or("").to_string();
        let v = u["build"]["user_version"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        if let Some(v) = v
            && version.as_ref().is_none_or(|(_, at)| updated > *at)
        {
            version = Some((v, updated));
        }
    }
    (links, version.map(|v| v.0))
}

// ---------------------------------------------------------------- TFGamesSite

/// Read a TFGamesSite game page (its layout as of 2026-12, from a page the
/// owner saved):
/// - the "Game Information" box: `.viewgameinfo` rows of
///   `.viewgameitemleft` (Engine, Version, Last Update, Release Date, the
///   theme lists…) and `.viewgameitemright`; the theme rows' links are the
///   tags;
/// - the author's name: the first link of `.viewgamecontentauthor`;
/// - the downloads: `.download-card`s, the current version's first and the
///   rest `.older-version`; its links are `a.download-link-track`, the
///   platforms the `fa-windows`/`fa-linux`/`fa-apple`/`fa-android` icons
///   beside each;
/// - the screenshots: `.screenshot-item`'s `data-full`, the full picture
///   (the `<img>` is a thumbnail);
/// - the tabs: `#tabs-1` the synopsis, the tab called Changelog the notes.
pub fn tfgames(html: &str) -> SiteRead {
    const SITE: &str = "https://tfgames.site";
    let doc = Html::parse_document(html);
    let (og_title, og_desc, og_image) = card(&doc);
    let absolute = |h: &str| {
        let h = unescape(h.trim());
        if h.starts_with("//") {
            format!("https:{h}")
        } else if h.starts_with('/') {
            format!("{SITE}{h}")
        } else {
            h
        }
    };
    let mut read = SiteRead { title: og_title, description: og_desc, cover: og_image.as_deref().map(absolute), ..Default::default() };
    if let Some(h1) = doc.select(&sel("h1")).map(text_of).find(|t| !t.is_empty()) {
        read.title = Some(h1);
    }
    // the information box
    for row in doc.select(&sel(".viewgameinfo")) {
        let (Some(left), Some(right)) = (row.select(&sel(".viewgameitemleft")).next(), row.select(&sel(".viewgameitemright")).next()) else { continue };
        let label = text_of(left).trim_end_matches(':').to_lowercase();
        let value = text_of(right);
        match label.as_str() {
            "engine" => read.engine = engine_of(&value).map(str::to_string),
            "version" if !value.is_empty() => read.version = Some(value),
            "last update" | "last updated" => read.date_ms = date_ms(&value).or(read.date_ms),
            "release date" => read.date_ms = read.date_ms.or(date_ms(&value)),
            // the theme lists: each link a tag (the suggest-tags pencil is not)
            _ if label.contains("themes") || label == "multimedia" || label == "content warnings" => {
                for a in right.select(&sel("a[href*='module=search']")) {
                    if let Some(t) = tag(&text_of(a))
                        && !read.tags.contains(&t)
                    {
                        read.tags.push(t);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(name) = doc.select(&sel(".viewgamecontentauthor a")).map(text_of).find(|n| !n.is_empty()) {
        read.developers = vec![name];
    } else if let Some(name) = doc.select(&sel("meta[name='author']")).find_map(|m| m.value().attr("content").map(|c| squeeze(&unescape(c)))).filter(|n| !n.is_empty()) {
        read.developers = vec![name];
    }
    // the synopsis, paragraph by paragraph
    let paragraphs = |panel: ElementRef<'_>| {
        let ps: Vec<String> = panel.select(&sel("p")).map(text_of).filter(|p| !p.is_empty()).collect();
        if ps.is_empty() { text_of(panel) } else { ps.join("\n\n") }
    };
    if let Some(d) = doc.select(&sel("#tabs-1")).next().map(paragraphs).filter(|d| !d.is_empty()) {
        read.description = Some(d.chars().take(6000).collect());
    }
    // the tab called Changelog
    for a in doc.select(&sel(".tabs-nav a[href^='#']")) {
        if text_of(a).eq_ignore_ascii_case("changelog")
            && let Some(id) = a.value().attr("href").map(|h| h.trim_start_matches('#'))
            && let Ok(panel) = Selector::parse(&format!("#{id}"))
            && let Some(t) = doc.select(&panel).next().map(paragraphs).filter(|t| !t.is_empty())
        {
            read.notes = Some(t.chars().take(4000).collect());
        }
    }
    for item in doc.select(&sel(".screenshot-item[data-full]")) {
        if let Some(full) = item.value().attr("data-full").map(absolute)
            && !read.screenshots.contains(&full)
        {
            read.screenshots.push(full);
        }
    }
    // the current version's downloads: the first card that is not an older version
    let cards: Vec<ElementRef<'_>> = doc.select(&sel("#downloads .download-card, #downloads-list .download-card")).collect();
    let current = cards.iter().find(|c| !c.value().classes().any(|k| k == "older-version")).or(cards.first());
    if let Some(card) = current {
        for a in card.select(&sel("a.download-link-track")) {
            let Some(h) = a.value().attr("href").map(absolute) else { continue };
            if !h.starts_with("http") || read.links.iter().any(|l| l.url == h) {
                continue;
            }
            // the icons beside the link, in its `.download-link`
            let icons: Vec<&str> = a
                .parent()
                .and_then(ElementRef::wrap)
                .map(|box_| {
                    box_.select(&sel("i.platform-icon"))
                        .filter_map(|i| {
                            let c = i.value().attr("class").unwrap_or("");
                            [("fa-windows", "windows"), ("fa-linux", "linux"), ("fa-apple", "mac"), ("fa-android", "android")].into_iter().find(|(k, _)| c.split_whitespace().any(|w| w == *k)).map(|(_, p)| p)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let platform = match icons.as_slice() {
                [one] => (*one).to_string(),
                _ => "any".to_string(),
            };
            read.links.push(link(&platform, &h, &text_of(a)));
        }
    }
    read
}

/// Any other page: its card.
pub fn generic(html: &str) -> SiteRead {
    let doc = Html::parse_document(html);
    let (title, description, cover) = card(&doc);
    SiteRead { title, description, cover, ..Default::default() }
}

/// A host's page to the file itself, where Nexus can do that (the rest are
/// the browser's):
/// - pixeldrain `/u/<id>` is `/api/file/<id>?download`;
/// - mediafire's page carries the address in its download button.
pub fn pixeldrain_direct(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    let mut parts = u.path_segments()?;
    let (first, id) = (parts.next()?, parts.next()?);
    match first {
        "u" if !id.is_empty() => Some(format!("https://pixeldrain.com/api/file/{id}?download")),
        "api" => Some(url.to_string()),
        _ => None,
    }
}

pub fn mediafire_direct(html: &str) -> Option<String> {
    static BUTTON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)href="(https?://download[0-9]*\.mediafire\.com/[^"]+)""#).unwrap());
    BUTTON.captures(html).map(|c| unescape(&c[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_read_in_every_form() {
        let may1 = ms_of(2024, 5, 1).unwrap();
        for t in ["2024-05-01", "2024/05/01", "05/01/2024", "1 May 2024", "May 1, 2024", "Updated 1st May 2024 @ 10:00 UTC", "Thread Updated: 2024-05-01"] {
            assert_eq!(date_ms(t), Some(may1), "{t}");
        }
        assert_eq!(day_string(may1), "2024-05-01");
        assert_eq!(date_ms("no date"), None);
    }

    /// A thread page saved from a browser, `HYRUST_F95_PAGE`: what is read
    /// from it, said by shape only (host, a thumb or not, the file type),
    /// never its addresses or text.
    #[test]
    #[ignore]
    fn f95_saved_page() {
        let Some(path) = std::env::var_os("HYRUST_F95_PAGE") else { return };
        let r = f95_thread(&std::fs::read_to_string(path).unwrap());
        let shape = |u: &str| {
            let host = u.split('/').nth(2).unwrap_or("");
            let ext = u.rsplit('.').next().unwrap_or("");
            format!("{host} {}.{ext}", if u.contains("/thumb/") { "thumb" } else { "full" })
        };
        println!("cover: {:?}", r.cover.as_deref().map(shape));
        println!("screenshots: {} {:?}", r.screenshots.len(), r.screenshots.iter().map(|s| shape(s)).collect::<Vec<_>>());
        println!("cover among screenshots: {}", r.cover.as_ref().is_some_and(|c| r.screenshots.contains(c)));
        println!("links: {}, version found: {}, developer found: {}", r.links.len(), r.version.is_some(), !r.developers.is_empty());
    }

    /// The other ways a thread posts its pictures, and never the logo.
    #[test]
    fn f95_pictures_are_the_posts_never_the_logo() {
        let page = |post: &str| {
            format!(
                r#"<html><head><meta property="og:image" content="https://f95zone.to/data/styles/logo.png"></head><body>
                <h1 class="p-title-value">Lanterns [v1] [Mossbark]</h1>
                <article class="message-body"><div class="bbWrapper">{post}</div></article></body></html>"#
            )
        };
        // a plain banner first, then lightbox screenshots: the banner is the cover
        let r = f95_thread(&page(
            r#"<img src="https://attachments.f95zone.to/2024/05/1_banner.png" class="bbImage">
            <a href="https://attachments.f95zone.to/2024/05/2_a.png" class="js-lbImage"><img src="https://attachments.f95zone.to/2024/05/thumb/2_a.png"></a>
            <a href="https://attachments.f95zone.to/2024/05/3_b.jpg" class="js-lbImage"><img src="https://attachments.f95zone.to/2024/05/thumb/3_b.jpg"></a>"#,
        ));
        assert_eq!(r.cover.as_deref(), Some("https://attachments.f95zone.to/2024/05/1_banner.png"));
        assert_eq!(r.screenshots, ["https://attachments.f95zone.to/2024/05/2_a.png", "https://attachments.f95zone.to/2024/05/3_b.jpg"]);
        // lazy images with thumbs only, one address protocol-relative
        let r = f95_thread(&page(
            r#"<img src="data:image/gif;base64,R0" data-src="//attachments.f95zone.to/2024/05/thumb/4_c.webp" class="bbImage lazyload">
            <div class="lbContainer" data-src="https://attachments.f95zone.to/2024/05/5_d.png"></div>"#,
        ));
        assert_eq!(r.cover.as_deref(), Some("https://attachments.f95zone.to/2024/05/4_c.webp"));
        assert_eq!(r.screenshots, ["https://attachments.f95zone.to/2024/05/5_d.png"]);
        // no pictures at all: no cover, not the site's logo
        let r = f95_thread(&page("Overview: words"));
        assert_eq!(r.cover, None);
        assert!(r.screenshots.is_empty());
    }

    #[test]
    fn f95_titles_come_apart() {
        let (t, v, d) = f95_title("Ren'Py - Completed - Lanterns of the Deep Wood [v0.9.1] [Mossbark Studio]");
        assert_eq!((t.as_str(), v.as_deref(), d.as_deref()), ("Lanterns of the Deep Wood", Some("v0.9.1"), Some("Mossbark Studio")));
        let (t, v, d) = f95_title("Neon Petals [Ch. 3] [Arc Bloom] | F95zone");
        assert_eq!((t.as_str(), v.as_deref(), d.as_deref()), ("Neon Petals", Some("Ch. 3"), Some("Arc Bloom")));
        let (t, v, d) = f95_title("Saltwind [Harbor Lights]");
        assert_eq!((t.as_str(), v, d.as_deref()), ("Saltwind", None, Some("Harbor Lights")));
    }

    #[test]
    fn hosts_and_platforms_and_who_fetches() {
        assert_eq!(host_of("https://pixeldrain.com/u/abc"), "pixeldrain");
        assert_eq!(host_of("http://127.0.0.1:19788/game.zip"), "127.0.0.1");
        assert_eq!(host_of("https://files.example.org/game.zip"), "example");
        assert_eq!(how_for("https://pixeldrain.com/u/abc"), "nas");
        assert_eq!(how_for("https://pixeldrain.com/l/abc"), "browser");
        assert_eq!(how_for("https://mega.nz/file/x#y"), "browser");
        assert_eq!(how_for("https://www.mediafire.com/file/k3y/game.zip/file"), "nas");
        assert_eq!(how_for("https://f95zone.to/masked/abc"), "browser");
        assert_eq!(how_for("https://example.com/files/game-1.0.7z"), "nas");
        assert_eq!(platform_of("Win/Linux"), "windows");
        assert_eq!(platform_of("Mac"), "mac");
        assert_eq!(platform_of("Android"), "android");
        assert_eq!(platform_of("Extras"), "any");
        assert_eq!(pixeldrain_direct("https://pixeldrain.com/u/abc").as_deref(), Some("https://pixeldrain.com/api/file/abc?download"));
        assert_eq!(pixeldrain_direct("https://pixeldrain.com/l/abc"), None);
        assert_eq!(
            mediafire_direct(r#"<a class="input popsok" aria-label="Download file" href="https://download1234.mediafire.com/x/k3y/game.zip" id="downloadButton">"#).as_deref(),
            Some("https://download1234.mediafire.com/x/k3y/game.zip")
        );
    }

    #[test]
    fn the_latest_listing_is_read() {
        let json = r#"{"status":"ok","msg":{"data":[{"thread_id":101,"title":"Lanterns","creator":"Mossbark","version":"0.9.2","ts":1714521600,"tags":[1,2],"prefixes":[7]}],"pagination":{"page":1,"total":10},"count":900}}"#;
        let l = f95_latest(json).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].thread_id, l[0].version.as_str()), (101, "0.9.2"));
        assert!(f95_latest(r#"{"status":"error","msg":"no"}"#).is_none());
    }

    #[test]
    fn itch_uploads_give_links_and_the_newest_build() {
        let json = r#"{"uploads":[
            {"id":1,"filename":"game-win.zip","display_name":"Windows","p_windows":true,"updated_at":"2024-05-01T00:00:00Z","build":{"user_version":"1.2"}},
            {"id":2,"filename":"game-linux.tar.gz","traits":["p_linux"],"updated_at":"2024-06-01T00:00:00Z","build":{"user_version":"1.3"}}
        ]}"#;
        let (links, version) = itch_uploads(json);
        assert_eq!(links.len(), 2);
        assert_eq!((links[0].platform.as_str(), links[1].platform.as_str()), ("windows", "linux"));
        assert_eq!(links[1].url, "https://api.itch.io/uploads/2/download");
        assert_eq!(version.as_deref(), Some("1.3"));
    }
}
