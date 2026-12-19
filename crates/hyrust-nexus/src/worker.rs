//! Nexus's queue on the server: site checks and downloads to the NAS.
//!
//! Tasks are kept in the library (`nexus_tasks`), so a restart picks them
//! up: what was running goes back in the queue, and a download carries on
//! from its `.part` file. Two lanes run side by side, one for checks and
//! one for downloads, each a task at a time in the queue's order (the
//! Downloads page can move one to the front). Nothing is downloaded unless
//! someone pressed for it (the owner's rule); checks run when asked, and on
//! a schedule only when the settings give one.
//!
//! Every request goes through the shared fetcher (`get_for`/`download_to`),
//! so the per-site pacing, routes (the JP route for DLsite), cookies from
//! the companion extension, the bandwidth rules and challenge solving all
//! hold. F95zone is paced like pixiv.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hyrust_api_types::{
    Game, GameArchive, GameLink, NexusTask, NexusTaskKind, NexusTaskState, NoticeInfo, NoticeKind,
};
use hyrust_core::now_ms;
use hyrust_library::Library;
use hyrust_library::nexus_work::{SiteRead, file_name_from, same_version};
use hyrust_net::{Fetcher, NetError};
use sha2::Digest;

use crate::read;

const RUN: u8 = 0;
const PAUSE: u8 = 1;
const CANCEL: u8 = 2;

/// The bandwidth context every Nexus request is counted under too.
const CONTEXT: &str = "nexus";
/// How often the scheduler looks for games whose check is due.
const SCHEDULE_EVERY: Duration = Duration::from_secs(10 * 60);
/// At most this many pages of F95's latest-updates listing per check.
const LISTING_PAGES: u32 = 6;

type Error = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Error>;

pub struct Nexus {
    lib: Arc<Library>,
    fetcher: Arc<Fetcher>,
    wake: tokio::sync::Notify,
    /// Running tasks' controls: pause or cancel.
    ctl: Mutex<HashMap<u64, Arc<AtomicU8>>>,
    stopping: AtomicBool,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> hyrust_library::Result<T> + Send + 'static) -> Result<T> {
    Ok(tokio::task::spawn_blocking(f).await??)
}

impl Nexus {
    pub fn new(lib: Arc<Library>, fetcher: Arc<Fetcher>) -> Arc<Self> {
        Arc::new(Self { lib, fetcher, wake: tokio::sync::Notify::new(), ctl: Mutex::new(HashMap::new()), stopping: AtomicBool::new(false) })
    }

    pub fn library(&self) -> &Arc<Library> {
        &self.lib
    }

    /// Start the two lanes and the scheduler.
    pub fn start(self: &Arc<Self>) {
        if let Err(e) = self.lib.requeue_nexus_tasks() {
            tracing::warn!("nexus: the queue could not be read: {e}");
        }
        match self.lib.drop_ranked_tags() {
            Ok(0) => {}
            Ok(n) => tracing::info!("nexus: a site's top-list entries were taken off the tags of {n} games"),
            Err(e) => tracing::warn!("nexus: the games' tags could not be cleaned: {e}"),
        }
        for kind in [NexusTaskKind::Check, NexusTaskKind::Download] {
            let me = Arc::clone(self);
            tokio::spawn(async move { me.lane(kind).await });
        }
        let me = Arc::clone(self);
        tokio::spawn(async move { me.scheduler().await });
    }

    /// Stop taking tasks and stop the running ones at a safe point: they go
    /// back in the queue for the next start.
    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        for c in self.ctl.lock().unwrap_or_else(|p| p.into_inner()).values() {
            c.store(PAUSE, Ordering::SeqCst);
        }
        self.wake.notify_waiters();
    }

    async fn lane(self: Arc<Self>, kind: NexusTaskKind) {
        loop {
            if self.stopping.load(Ordering::SeqCst) {
                return;
            }
            let woken = self.wake.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            let lib = Arc::clone(&self.lib);
            let next = blocking(move || lib.nexus_tasks()).await.ok().and_then(|all| all.into_iter().find(|t| t.kind == kind && t.state == NexusTaskState::Queued));
            match next {
                Some(task) => {
                    let id = task.id;
                    let ctl = Arc::new(AtomicU8::new(RUN));
                    self.ctl.lock().unwrap_or_else(|p| p.into_inner()).insert(id, Arc::clone(&ctl));
                    let outcome = match kind {
                        NexusTaskKind::Check => self.run_check(task, &ctl).await,
                        NexusTaskKind::Download => self.run_download(task, &ctl).await,
                    };
                    self.ctl.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
                    if let Err(e) = outcome {
                        tracing::warn!("nexus task {id}: {e}");
                        let lib = Arc::clone(&self.lib);
                        let msg = e.to_string();
                        let _ = blocking(move || {
                            let mut t = lib.nexus_task(id)?;
                            if t.state == NexusTaskState::Running {
                                (t.state, t.message, t.speed) = (NexusTaskState::Failed, msg, 0);
                                lib.put_nexus_task(&t, true)?;
                            }
                            Ok(())
                        })
                        .await;
                    }
                }
                None => {
                    tokio::select! {
                        _ = &mut woken => {}
                        _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                    }
                }
            }
        }
    }

    async fn scheduler(self: Arc<Self>) {
        loop {
            tokio::time::sleep(SCHEDULE_EVERY).await;
            if self.stopping.load(Ordering::SeqCst) {
                return;
            }
            let lib = Arc::clone(&self.lib);
            let due = blocking(move || {
                let _ = lib.forget_old_nexus_tasks();
                let hours = lib.nexus_settings_kept()?.check_every_hours;
                if hours == 0 {
                    return Ok(Vec::new());
                }
                let waiting = lib.nexus_tasks()?.iter().any(|t| t.kind == NexusTaskKind::Check && matches!(t.state, NexusTaskState::Queued | NexusTaskState::Running));
                if waiting {
                    return Ok(Vec::new());
                }
                let older = now_ms().saturating_sub(u64::from(hours) * 3_600_000);
                Ok(lib
                    .games_all()?
                    .iter()
                    .filter(|g| g.sources.iter().any(|s| s.site != "web" && s.checked_ms.is_none_or(|c| c < older)))
                    .map(|g| g.id)
                    .collect::<Vec<u64>>())
            })
            .await
            .unwrap_or_default();
            if !due.is_empty() {
                let n = due.len();
                let _ = self.add(NexusTask { kind: NexusTaskKind::Check, title: format!("scheduled check of {n} game{}", if n == 1 { "" } else { "s" }), games: due, ..Default::default() }, false).await;
            }
        }
    }

    async fn add(&self, task: NexusTask, first: bool) -> Result<NexusTask> {
        let lib = Arc::clone(&self.lib);
        let t = blocking(move || lib.add_nexus_task(task, first)).await?;
        self.wake.notify_waiters();
        Ok(t)
    }

    /// Read these games' sites now (every game with a site when empty).
    pub async fn queue_check(&self, games: Vec<u64>) -> Result<NexusTask> {
        self.queue_check_with(games, false).await
    }

    /// Read these games' sites now; when `refetch` is true, refresh metadata and
    /// re-download cover, banner, and screenshots from source URLs.
    pub async fn queue_check_with(&self, games: Vec<u64>, refetch: bool) -> Result<NexusTask> {
        let lib = Arc::clone(&self.lib);
        let (games, title) = blocking(move || {
            let all = lib.games_all()?;
            let picked: Vec<&Game> = if games.is_empty() { all.iter().filter(|g| !g.sources.is_empty()).collect() } else { all.iter().filter(|g| games.contains(&g.id)).collect() };
            let verb = if refetch { "refetch" } else { "check" };
            let title = match picked.as_slice() {
                [one] => format!("{verb} {}", one.title),
                many => format!("{verb} {} games", many.len()),
            };
            Ok((picked.iter().map(|g| g.id).collect::<Vec<u64>>(), title))
        })
        .await?;
        if games.is_empty() {
            return Err("No game here has a source URL. Add a source URL under Edit > Sources first.".into());
        }
        // one game asked for by hand goes before a long scheduled check
        let first = games.len() == 1;
        self.add(NexusTask { kind: NexusTaskKind::Check, title, games, refetch, ..Default::default() }, first).await
    }

    /// Fetch one of a release's links to the NAS.
    pub async fn queue_download(&self, game: &Game, version: &str, url: &str) -> Result<NexusTask> {
        let link = game
            .releases
            .iter()
            .filter(|r| same_version(&r.version, version))
            .flat_map(|r| r.links.iter())
            .find(|l| l.url == url)
            .cloned()
            .unwrap_or_else(|| GameLink { platform: read::platform_of(url), host: read::host_of(url), url: url.to_string(), label: String::new(), how: read::how_for(url).to_string() });
        let title = format!("{} {} ({})", game.title, version, link.host);
        self.add(NexusTask { kind: NexusTaskKind::Download, title, games: vec![game.id], version: version.to_string(), link: Some(link), ..Default::default() }, false).await
    }

    /// `pause`, `resume`, `cancel`, `first` (to the front) or `remove` (a
    /// finished one off the list).
    pub async fn control(&self, id: u64, what: &str) -> Result<Option<NexusTask>> {
        let running = self.ctl.lock().unwrap_or_else(|p| p.into_inner()).get(&id).cloned();
        let lib = Arc::clone(&self.lib);
        let what = what.to_string();
        let out = blocking(move || {
            let mut t = lib.nexus_task(id)?;
            match (what.as_str(), &running) {
                ("pause", Some(c)) => c.store(PAUSE, Ordering::SeqCst),
                ("cancel", Some(c)) => c.store(CANCEL, Ordering::SeqCst),
                ("pause", None) if t.state == NexusTaskState::Queued => t.state = NexusTaskState::Paused,
                ("cancel", None) if !matches!(t.state, NexusTaskState::Done | NexusTaskState::Cancelled) => {
                    t.state = NexusTaskState::Cancelled;
                    t.message = "cancelled".into();
                }
                ("resume", None) if matches!(t.state, NexusTaskState::Paused | NexusTaskState::Failed | NexusTaskState::Waiting | NexusTaskState::Cancelled) => {
                    t.state = NexusTaskState::Queued;
                    t.message = String::new();
                }
                ("first", _) => t.order = lib.nexus_tasks()?.iter().map(|o| o.order).min().unwrap_or(0) - 1,
                ("remove", None) => {
                    lib.delete_nexus_task(id)?;
                    return Ok(None);
                }
                ("pause" | "cancel" | "resume" | "remove", _) => return Ok(Some(t)),
                (other, _) => return Err(hyrust_library::LibraryError::Invalid(format!("a task can pause, resume, cancel, first or remove, not {other}"))),
            }
            lib.put_nexus_task(&t, true)?;
            Ok(Some(t))
        })
        .await?;
        self.wake.notify_waiters();
        Ok(out)
    }

    /// Write the task as it is, said to every app when `loud`.
    async fn save(&self, task: &NexusTask, loud: bool) {
        let lib = Arc::clone(&self.lib);
        let t = task.clone();
        if let Err(e) = blocking(move || lib.put_nexus_task(&t, loud)).await {
            tracing::warn!("nexus: a task could not be written: {e}");
        }
    }

    /// The control said stop: paused (back to the queue's paused) or
    /// cancelled. True when the task was stopped.
    async fn stopped(&self, task: &mut NexusTask, ctl: &AtomicU8) -> bool {
        match ctl.load(Ordering::SeqCst) {
            PAUSE => {
                let shutting = self.stopping.load(Ordering::SeqCst);
                task.state = if shutting { NexusTaskState::Queued } else { NexusTaskState::Paused };
                task.message = if shutting { "the server is stopping: it goes on at the next start".into() } else { "paused".into() };
                task.speed = 0;
                self.save(task, true).await;
                true
            }
            CANCEL => {
                (task.state, task.message, task.speed) = (NexusTaskState::Cancelled, "cancelled".into(), 0);
                self.save(task, true).await;
                true
            }
            _ => false,
        }
    }

    // ------------------------------------------------------------ checks

    async fn get_text(&self, url: &str, referer: Option<&str>) -> Result<String> {
        let headers: Vec<(String, String)> = referer.map(|r| vec![("Referer".to_string(), r.to_string())]).unwrap_or_default();
        self.get_with(url, &headers).await
    }

    async fn get_with(&self, url: &str, headers: &[(String, String)]) -> Result<String> {
        let f = self.fetcher.get_for(None, url, headers, &[CONTEXT.to_string()]).await?;
        Ok(String::from_utf8_lossy(&f.bytes).into_owned())
    }

    async fn run_check(&self, mut task: NexusTask, ctl: &AtomicU8) -> Result<()> {
        task.state = NexusTaskState::Running;
        task.message = "reading the sites".into();
        task.total = task.games.len() as u64;
        self.save(&task, true).await;
        let lib = Arc::clone(&self.lib);
        let ids = task.games.clone();
        let games: Vec<Game> = blocking(move || Ok(lib.games_all()?.iter().filter(|g| ids.contains(&g.id)).cloned().collect())).await?;
        let settings = {
            let lib = Arc::clone(&self.lib);
            blocking(move || lib.nexus_settings_kept()).await?
        };
        // many F95 threads: the latest-updates listing first, so only the
        // threads that changed are opened (skipped on explicit metadata refetch)
        let f95: Vec<&Game> = games.iter().filter(|g| g.sources.iter().any(|s| s.site == "f95" && s.checked_ms.is_some())).collect();
        let listing = if !task.refetch && f95.len() > 3 {
            let oldest = f95.iter().flat_map(|g| g.sources.iter().filter_map(|s| s.checked_ms)).min().unwrap_or(0);
            self.f95_listing(oldest).await.ok()
        } else {
            None
        };
        let mut problems: Vec<String> = Vec::new();
        let mut new_games: Vec<String> = Vec::new();
        for (at, game) in games.iter().enumerate() {
            // skip what was done before a restart
            if (at as u64) < task.done {
                continue;
            }
            if self.stopped(&mut task, ctl).await {
                return Ok(());
            }
            task.message = if task.refetch { format!("refetching {}", game.title) } else { format!("reading {}", game.title) };
            self.save(&task, true).await;
            for source in &game.sources {
                match self.check_source(game, source, listing.as_ref(), &settings.itch_api_key, task.refetch).await {
                    Ok(true) => {
                        task.found += 1;
                        new_games.push(game.title.clone());
                    }
                    Ok(false) => {}
                    Err(e) => problems.push(format!("{}: {}", game.title, short(&e.to_string()))),
                }
            }
            task.done = at as u64 + 1;
            self.save(&task, true).await;
        }
        task.state = NexusTaskState::Done;
        task.message = match (task.found, problems.len()) {
            (0, 0) if task.refetch => "metadata and images refreshed".into(),
            (0, 0) => "nothing new".into(),
            (n, 0) => format!("{n} new release{}", if n == 1 { "" } else { "s" }),
            (n, p) => format!("{n} new, {p} could not be read: {}", problems.iter().take(3).cloned().collect::<Vec<_>>().join("; ")),
        };
        self.save(&task, true).await;
        if !new_games.is_empty() {
            let lib = Arc::clone(&self.lib);
            let body = new_games.iter().take(8).map(|t| format!("<b>{}</b>", html_safe(t))).collect::<Vec<_>>().join(", ");
            let n = new_games.len();
            let _ = blocking(move || {
                lib.add_notice(
                    NoticeInfo {
                        kind: NoticeKind::Success,
                        title: format!("{n} game{} {} a new version", if n == 1 { "" } else { "s" }, if n == 1 { "has" } else { "have" }),
                        body: Some(format!("{body}. See Nexus's updates.")),
                        key: Some("nexus-updates".into()),
                        ..Default::default()
                    },
                    None,
                )
            })
            .await;
        }
        Ok(())
    }

    /// F95's latest updates back to `since` (ms), thread id to entry.
    async fn f95_listing(&self, since: u64) -> Result<HashMap<u64, read::F95Latest>> {
        let mut out = HashMap::new();
        for page in 1..=LISTING_PAGES {
            let text = self.get_text(&read::f95_latest_url(page), Some("https://f95zone.to/sam/latest_alpha/")).await?;
            let entries = read::f95_latest(&text).ok_or("F95's latest-updates listing did not read as expected")?;
            let done = entries.is_empty() || entries.iter().all(|e| e.ts * 1000 < since);
            for e in entries {
                out.entry(e.thread_id).or_insert(e);
            }
            if done {
                return Ok(out);
            }
        }
        Ok(out)
    }

    /// Read one source and keep what it says. True when it offers a new
    /// release.
    async fn check_source(&self, game: &Game, source: &hyrust_api_types::GameSource, listing: Option<&HashMap<u64, read::F95Latest>>, itch_key: &str, refetch: bool) -> Result<bool> {
        let read: SiteRead = match source.site.as_str() {
            "f95" => {
                if !refetch && let (Some(map), Some(_), Ok(thread)) = (listing, source.checked_ms, source.id.parse::<u64>()) {
                    let unchanged = match map.get(&thread) {
                        None => true,
                        Some(e) => !e.version.is_empty() && same_version(&e.version, &game.version),
                    };
                    if unchanged {
                        let lib = Arc::clone(&self.lib);
                        let (id, url) = (game.id, source.url.clone());
                        blocking(move || lib.mark_source_checked(id, &url)).await?;
                        return Ok(false);
                    }
                }
                read::f95_thread(&self.get_text(&source.url, None).await?)
            }
            "dlsite" => {
                let url = if source.url.contains("locale=") { source.url.clone() } else { format!("{}{}locale=en_US", source.url, if source.url.contains('?') { '&' } else { '?' }) };
                read::dlsite(&self.get_text(&url, None).await?, &source.id)
            }
            "itch" => {
                let mut r = read::itch_page(&self.get_text(&source.url, None).await?);
                if !itch_key.is_empty() {
                    let data = format!("{}/data.json", source.url.trim_end_matches('/'));
                    if let Some(id) = self.get_text(&data, None).await.ok().as_deref().and_then(read::itch_game_id) {
                        // the key in a header, never in an address that logs and errors show
                        let uploads = format!("https://api.itch.io/games/{id}/uploads");
                        if let Ok(text) = self.get_with(&uploads, &itch_auth(itch_key)).await {
                            let (links, version) = read::itch_uploads(&text);
                            if !links.is_empty() {
                                r.links = links;
                            }
                            if version.is_some() {
                                r.version = version;
                            }
                        }
                    }
                }
                r
            }
            "tfgames" => read::tfgames(&self.get_text(&source.url, None).await?),
            _ => read::generic(&self.get_text(&source.url, None).await?),
        };
        let lib = Arc::clone(&self.lib);
        let (id, url) = (game.id, source.url.clone());
        let (_, applied) = blocking(move || lib.apply_site_read_with(id, &url, read, refetch)).await?;
        // the pictures it named, kept here
        let referer = (source.site == "f95").then_some("https://f95zone.to/");
        let headers: Vec<(String, String)> = referer.map(|r| vec![("Referer".to_string(), r.to_string())]).unwrap_or_default();
        if refetch {
            let mut fetched: HashMap<String, Vec<u8>> = HashMap::new();
            let mut cover: Option<Vec<u8>> = None;
            let mut banner: Option<Vec<u8>> = None;
            let mut shots: Vec<Vec<u8>> = Vec::new();
            for (what, address) in applied.pictures {
                let bytes = if let Some(b) = fetched.get(&address) {
                    Some(b.clone())
                } else {
                    match self.fetcher.get_for(None, &address, &headers, &[CONTEXT.to_string()]).await {
                        Ok(f) => {
                            fetched.insert(address.clone(), f.bytes.clone());
                            Some(f.bytes)
                        }
                        Err(e) => {
                            tracing::info!("nexus: picture {address} for game {id}: {e}");
                            None
                        }
                    }
                };
                if let Some(b) = bytes {
                    match what.as_str() {
                        "cover" => cover = Some(b),
                        "banner" => banner = Some(b),
                        _ => shots.push(b),
                    }
                }
            }
            if cover.is_some() || banner.is_some() || !shots.is_empty() {
                let lib = Arc::clone(&self.lib);
                if let Err(e) = blocking(move || lib.replace_fetched_pictures(id, cover.as_deref(), banner.as_deref(), &shots)).await {
                    tracing::info!("nexus: replacing refetched pictures for game {id}: {e}");
                }
            }
        } else {
            for (what, address) in applied.pictures {
                match self.fetcher.get_for(None, &address, &headers, &[CONTEXT.to_string()]).await {
                    Ok(f) => {
                        let lib = Arc::clone(&self.lib);
                        let (w, a) = (what.clone(), address.clone());
                        if let Err(e) = blocking(move || lib.keep_fetched_picture(id, &w, &a, &f.bytes)).await {
                            tracing::info!("nexus: picture {address} for game {id} not kept: {e}");
                        }
                    }
                    Err(e) => tracing::info!("nexus: picture {address} for game {id}: {e}"),
                }
            }
        }
        Ok(applied.new_release)
    }

    // ------------------------------------------------------------ downloads

    /// The address of the file itself, where Nexus can get it; None when
    /// a person must (the browser hand-off).
    async fn direct(&self, link: &GameLink) -> Result<Option<(String, Vec<(String, String)>)>> {
        if link.how != "nas" {
            return Ok(None);
        }
        Ok(match link.host.as_str() {
            "pixeldrain" => read::pixeldrain_direct(&link.url).map(|u| (u, Vec::new())),
            "mediafire" => {
                let page = self.get_text(&link.url, None).await?;
                read::mediafire_direct(&page).map(|u| (u, vec![("Referer".to_string(), link.url.clone())]))
            }
            "itch" => {
                let lib = Arc::clone(&self.lib);
                let key = blocking(move || lib.nexus_settings_kept()).await?.itch_api_key;
                if key.is_empty() {
                    return Err("itch.io downloads need an API key: Nexus settings > itch.io API key".into());
                }
                // the API answers with where the file is
                let text = self.get_with(&link.url, &itch_auth(&key)).await?;
                let v: serde_json::Value = serde_json::from_str(&text).map_err(|_| "itch.io's answer was not what was expected")?;
                Some((v["url"].as_str().ok_or("itch.io gave no address for that file: is the game yours on that account?")?.to_string(), Vec::new()))
            }
            _ => Some((link.url.clone(), Vec::new())),
        })
    }

    async fn run_download(&self, mut task: NexusTask, ctl: &Arc<AtomicU8>) -> Result<()> {
        let Some(link) = task.link.clone() else { return Err("a download without a link".into()) };
        let Some(&game_id) = task.games.first() else { return Err("a download without a game".into()) };
        task.state = NexusTaskState::Running;
        task.message = format!("asking {}", link.host);
        task.speed = 0;
        self.save(&task, true).await;
        let direct = match self.direct(&link).await {
            Ok(d) => d,
            Err(e) => {
                (task.state, task.message) = (NexusTaskState::Failed, short(&e.to_string()));
                self.save(&task, true).await;
                return Ok(());
            }
        };
        let Some((url, headers)) = direct else {
            task.state = NexusTaskState::Waiting;
            task.message = format!("{} wants a person: open it in the browser, then give Nexus the file (the game's page > archives > add a file)", link.host);
            self.save(&task, true).await;
            return Ok(());
        };
        let lib = Arc::clone(&self.lib);
        let dir = blocking(move || lib.game_archive_dir(game_id)).await?;
        let incoming = dir.join(format!("incoming-{}.bin", task.id));
        task.message = format!("downloading from {}", link.host);
        self.save(&task, true).await;
        // progress: written about once a second, with the speed over that second
        let shared = Arc::new(Mutex::new((task.clone(), Instant::now(), 0u64)));
        let progress = {
            let shared = Arc::clone(&shared);
            let ctl = Arc::clone(ctl);
            let lib = Arc::clone(&self.lib);
            move |done: u64, total: Option<u64>| {
                let mut s = shared.lock().unwrap_or_else(|p| p.into_inner());
                let (t, since, at_last) = &mut *s;
                t.done = done;
                t.total = total.unwrap_or(0);
                let gap = since.elapsed();
                if gap >= Duration::from_secs(1) {
                    t.speed = ((done.saturating_sub(*at_last)) as f64 / gap.as_secs_f64()) as u64;
                    (*since, *at_last) = (Instant::now(), done);
                    let _ = lib.put_nexus_task(t, true);
                }
                ctl.load(Ordering::SeqCst) == RUN
            }
        };
        let got = self.fetcher.download_to(None, &url, &headers, &[CONTEXT.to_string()], &incoming, progress).await;
        task = shared.lock().unwrap_or_else(|p| p.into_inner()).0.clone();
        let got = match got {
            Ok(g) => g,
            Err(NetError::Stopped) => {
                if ctl.load(Ordering::SeqCst) == CANCEL {
                    let part = incoming.with_extension("bin.part");
                    let _ = tokio::fs::remove_file(part).await;
                }
                self.stopped(&mut task, ctl).await;
                return Ok(());
            }
            Err(e) => {
                // the part is kept: resuming carries on from it
                (task.state, task.message, task.speed) = (NexusTaskState::Failed, short(&e.to_string()), 0);
                self.save(&task, true).await;
                return Ok(());
            }
        };
        // its own name: what the host called it, else the address's
        let fallback = format!("{}-{}.bin", task.version.replace(['/', '\\', ' '], "_"), task.id);
        let wanted = got.file_name.as_deref().map(|n| file_name_from(n, &fallback)).unwrap_or_else(|| file_name_from(&got.final_url, &fallback));
        let name = free_name(&dir, &wanted);
        tokio::fs::rename(&incoming, dir.join(&name)).await?;
        task.message = "checking the file".into();
        self.save(&task, true).await;
        let path = dir.join(&name);
        let sha = tokio::task::spawn_blocking(move || sha256_of(&path)).await??;
        let archive = GameArchive { name: name.clone(), version: task.version.clone(), kind: "release".into(), size_bytes: got.bytes, sha256: sha, from: link.url.clone(), added_ms: now_ms() };
        let lib = Arc::clone(&self.lib);
        blocking(move || lib.add_game_archive(game_id, archive)).await?;
        (task.state, task.message, task.speed) = (NexusTaskState::Done, format!("on the NAS as {name}"), 0);
        task.done = got.bytes;
        task.total = got.bytes;
        self.save(&task, true).await;
        Ok(())
    }
}

/// itch.io's API key, as a header.
fn itch_auth(key: &str) -> Vec<(String, String)> {
    vec![("Authorization".to_string(), format!("Bearer {key}"))]
}

/// `name`, or `name (2)`, ... when that is taken in `dir`.
fn free_name(dir: &std::path::Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let (stem, ext) = match name.find('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..).map(|n| format!("{stem} ({n}){ext}")).find(|n| !dir.join(n).exists()).unwrap_or_else(|| name.to_string())
}

/// SHA-256 of a file, hex.
pub fn sha256_of(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn short(s: &str) -> String {
    s.chars().take(300).collect()
}

fn html_safe(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}
