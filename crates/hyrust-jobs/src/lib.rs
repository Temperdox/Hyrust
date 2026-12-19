//! The job runner: executes queued jobs from the store on a tokio runtime.
//!
//! Jobs are persisted by `hyrust-library`; this crate only drives them. A
//! fixed number of jobs run concurrently; each one walks its items in order,
//! writing every outcome back so a restart resumes where it stopped. Pause
//! and cancel are flags checked between items.
//!
//! Downloads take turns, one job at a time: a job (one subscription query,
//! one gallery, one send from the browser) downloads all it may before the
//! next starts, so one query's files arrive together and never interlaced
//! with another's. What was sent by hand (the companion extension, the
//! app) goes before subscription checks: a check that is downloading steps
//! aside at its next item, back in the queue, and carries on where it
//! stopped once the send is done. Every request still keeps the site's pace.
//! A job that runs out of a site's allowance steps aside (a subscription
//! leaves the rest for its next check; another job waits, queued, until the
//! allowance is back) so the next one, maybe for another site, can go.
//! Imports from disk do not download and run beside them.
//!
//! URL items go through the downloader definitions: a direct file is
//! downloaded as is, a post page is fetched (via its API form when the url
//! class has one) and parsed for the file url, tags, hashes, source urls and
//! notes, and a gallery page is parsed into posts that are queued as further
//! items of the same job, followed by the next page until the file limit or
//! the end of the gallery.
//!
//! Subscriptions are gallery searches the scheduler loop queues whenever a
//! query is due. A subscription remembers every post url it has handled, so
//! a check stops at the first page that holds nothing new.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use hyrust_api_types::{ImportJobParams, NoticeInfo, NoticeKind, SubscriptionInfo};
use hyrust_core::{
    FileId, JobItemStatus, JobKind, JobRecord, JobState, LogLevel, ServiceId, now_ms,
};
use hyrust_downloader::{DownloaderSet, Plan, PostData, URL_SUB_GALLERY};
use hyrust_library::tagging::site_name;
use hyrust_library::{ImportOptions, Library, LibraryError};
use hyrust_net::Fetcher;
use thiserror::Error;
use tokio::sync::{Mutex, Notify};

#[derive(Debug, Error)]
pub enum JobsError {
    #[error(transparent)]
    Library(#[from] LibraryError),
    #[error("job {0} is {1:?}; cannot {2}")]
    WrongState(u64, JobState, &'static str),
    #[error("bad job parameters: {0}")]
    Params(String),
    /// A route says which country it must come out in, and that could not
    /// be confirmed, so the job did not start. Usually the route's VPN or
    /// proxy is down; the job's own settings are fine.
    #[error("could not check where route \"{route}\" comes out, so nothing was downloaded: {why}. Its VPN or proxy may be down; try again when it is back")]
    Route { route: String, why: String },
    #[error("task failed: {0}")]
    Join(String),
}

pub type Result<T> = std::result::Result<T, JobsError>;

const CTL_RUN: u8 = 0;
const CTL_PAUSE: u8 = 1;
const CTL_CANCEL: u8 = 2;
/// The daemon is stopping: leave the job queued, to go on at the next start.
const CTL_STOP: u8 = 3;

/// Most gallery pages one job will walk.
const MAX_GALLERY_PAGES: u32 = 500;
/// Extra pages a post parser may ask the runner to fetch and merge in
/// (pixiv's pages api, say).
const MAX_SUB_GALLERIES: usize = 4;

pub struct Runner {
    lib: Arc<Library>,
    fetcher: Arc<Fetcher>,
    downloaders: Arc<RwLock<DownloaderSet>>,
    workers: usize,
    wake: Notify,
    controls: Mutex<HashMap<u64, Arc<AtomicU8>>>,
    /// Running jobs, and whether each one downloads.
    running: Mutex<HashMap<u64, (tokio::task::JoinHandle<()>, bool)>>,
    /// Queued jobs that stepped aside for want of a site's allowance, and
    /// when they may go again.
    resting: std::sync::Mutex<HashMap<u64, Instant>>,
    /// A download sent by hand waits: a subscription check that is
    /// downloading steps aside at its next item.
    urgent: AtomicBool,
    /// Set by `shutdown`: nothing new is started.
    stopping: AtomicBool,
}

type Boxed = Box<dyn std::error::Error + Send + Sync>;
/// How often an item may be under way when the server is cut off (a crash,
/// no memory, the power) before it is left out.
const MOST_CUT_OFF: u32 = 2;

type ItemOutcome = std::result::Result<(JobItemStatus, String, Option<FileId>), Boxed>;

/// Text for the notice markup: a name or an error must not open a tag.
fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// "pixiv" or "fanbox" for a url of theirs: the sites that need an exit in
/// Japan and a challenge solver.
fn japan_only_site(url: &str) -> Option<&'static str> {
    let host = hyrust_net::host_of(url)?;
    let under = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    if under("fanbox.cc") {
        Some("fanbox")
    } else if under("pixiv.net") || under("pximg.net") {
        Some("pixiv")
    } else {
        None
    }
}

/// What stands in the way of a pixiv or fanbox download, in plain words.
/// `exit` is the country code and address the connection comes out at,
/// when that could be found out.
fn japan_problems(exit: Option<(&str, &str)>, solver: bool) -> Vec<String> {
    let mut out = Vec::new();
    if let Some((country, ip)) = exit
        && !country.eq_ignore_ascii_case("JP")
    {
        let place = if country.is_empty() { "an unknown country".to_string() } else { country.to_ascii_uppercase() };
        out.push(format!("this connection comes out in {place} ({}), not Japan", hyrust_net::mask_ip(ip)));
    }
    if !solver {
        out.push("FlareSolverr is not set up".to_string());
    }
    out
}

mod original;
use original::Lookup;
pub use original::{FOUND_BY, NO_ORIGINAL};

/// Ends the note of a post page whose downloader was refused, when the
/// files the browser showed are taken in its place.
/// `creator:<name>` from the address of a post on X
/// (`https://x.com/name/status/123/photo/1`), for a file taken as the
/// browser showed it: the image's own address names nobody.
pub fn creator_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").or_else(|| host.strip_prefix("mobile.")).unwrap_or(&host);
    if host != "x.com" && host != "twitter.com" {
        return None;
    }
    let mut parts = path.split(['/', '?', '#']);
    let (name, status, id) = (parts.next()?, parts.next()?, parts.next()?);
    let named = (1..=15).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    // x.com/i/status/1 names nobody
    if !named || name == "i" || status != "status" || id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(format!("creator:{}", name.to_ascii_lowercase()))
}

pub const SEEN_INSTEAD: &str = "taking what the browser showed instead";

/// The context and wait when an item failed only for want of bandwidth.
fn bandwidth_wait(e: &Boxed) -> Option<(String, u64)> {
    match e.downcast_ref::<hyrust_net::NetError>() {
        Some(hyrust_net::NetError::Bandwidth { context, wait_secs, .. }) => Some((context.clone(), *wait_secs)),
        _ => None,
    }
}

/// A site's allowance per subscription query, in place of the site's
/// request caps and the subscription's daily budget: files on a query's
/// first check, then files a day for each query. e621 and e926 publish a
/// pace (at most one request a second, sustained) and no count; Hyrust
/// keeps the pace, and takes 300 files on a first check and 100 a day per
/// query after that (the owner's choice, 2026-12-10).
pub fn query_allowance(host: &str) -> Option<(u32, u32)> {
    ["e621.net", "e926.net"].iter().any(|d| hyrust_net::domain_matches(d, host)).then_some((300, 100))
}

/// The note on a check paused because its query or subscription was: the
/// mark by which it is resumed with them (a check paused by hand is not).
pub const PAUSED_WITH_SUBSCRIPTION: &str = "paused with its subscription";

/// A day, in milliseconds: the window a query's daily allowance counts.
const DAY_MS: u64 = 86_400_000;

/// Whether a job of this kind downloads (and so takes its turn with the
/// other downloads) or only reads files from disk.
fn downloads(kind: JobKind) -> bool {
    !matches!(kind, JobKind::ImportPaths)
}

impl Runner {
    pub fn new(lib: Arc<Library>, fetcher: Arc<Fetcher>, workers: usize) -> Arc<Self> {
        Self::with_downloaders(lib, fetcher, workers, hyrust_downloader::builtin())
    }

    pub fn with_downloaders(
        lib: Arc<Library>,
        fetcher: Arc<Fetcher>,
        workers: usize,
        downloaders: DownloaderSet,
    ) -> Arc<Self> {
        Arc::new(Self {
            lib,
            fetcher,
            downloaders: Arc::new(RwLock::new(downloaders)),
            workers: workers.max(1),
            wake: Notify::new(),
            controls: Mutex::new(HashMap::new()),
            running: Mutex::new(HashMap::new()),
            resting: std::sync::Mutex::new(HashMap::new()),
            urgent: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
        })
    }

    /// Stop for the daemon's shutdown: no job is started or checked for
    /// any more, and every running one is asked to stop at its next safe
    /// point (between items: a file is never left half-imported) and is put
    /// back in the queue, to carry on at the next start. Waits up to
    /// `grace` for them; one still busy then (a long download) is dropped,
    /// which is safe too: files are written to a temporary name and renamed,
    /// the store commits whole, and a job left running is queued again at
    /// the next start. Gives how many jobs had to be dropped.
    pub async fn shutdown(&self, grace: Duration) -> usize {
        self.stopping.store(true, Ordering::SeqCst);
        for c in self.controls.lock().await.values() {
            // a pause or cancel already asked for stands
            let _ = c.compare_exchange(CTL_RUN, CTL_STOP, Ordering::SeqCst, Ordering::SeqCst);
        }
        let handles: Vec<_> = self.running.lock().await.drain().map(|(_, (h, _))| h).collect();
        let deadline = Instant::now() + grace;
        let mut dropped = 0;
        for mut h in handles {
            let left = deadline.saturating_duration_since(Instant::now());
            if tokio::time::timeout(left, &mut h).await.is_err() {
                h.abort();
                dropped += 1;
            }
        }
        dropped
    }

    pub fn library(&self) -> &Arc<Library> {
        &self.lib
    }

    /// The built-in definitions with the library's imported Hydrus objects
    /// applied on top.
    pub fn load_downloaders(lib: &Library) -> DownloaderSet {
        let mut set = hyrust_downloader::builtin();
        match lib.downloader_imports() {
            Ok(imports) => {
                for (id, json) in imports {
                    match serde_json::from_str::<serde_json::Value>(&json)
                        .map_err(|e| e.to_string())
                        .and_then(|v| set.import_hydrus_json(&v).map_err(|e| e.to_string()))
                    {
                        Ok(n) => {
                            tracing::info!(import = id, objects = n, "loaded downloader import")
                        }
                        Err(e) => {
                            tracing::warn!(import = id, error = %e, "skipping downloader import")
                        }
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "could not read downloader imports"),
        }
        set
    }

    /// The downloader definitions in use; writers replace them wholesale.
    /// The daemon's HTTP client, for the API to re-apply network settings.
    pub fn fetcher(&self) -> &Arc<Fetcher> {
        &self.fetcher
    }

    pub fn workers(&self) -> usize {
        self.workers
    }

    pub fn downloaders(&self) -> &Arc<RwLock<DownloaderSet>> {
        &self.downloaders
    }

    /// Start the scheduling loop. Jobs left `Running` by a previous process
    /// are put back in the queue first. Due subscription queries are turned
    /// into jobs on every pass.
    pub fn start(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let this = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(e) = this.recover().await {
                tracing::error!(error = %e, "job recovery failed");
            }
            // the library's monthly upkeep: looked at once an hour, run
            // when a month has passed (it keeps its own last run)
            let mut upkeep_at = Instant::now() + Duration::from_secs(60);
            loop {
                if Instant::now() >= upkeep_at && !this.stopping.load(Ordering::SeqCst) {
                    upkeep_at = Instant::now() + Duration::from_secs(3600);
                    let lib = Arc::clone(&this.lib);
                    match blocking(move || lib.upkeep_if_due()).await {
                        Ok(Some(n)) => tracing::info!(files = n, "monthly upkeep: cleared what discarded files left behind"),
                        Ok(None) => {}
                        Err(e) => tracing::error!(error = %e, "monthly upkeep failed"),
                    }
                }
                if let Err(e) = this.check_subscriptions().await {
                    tracing::error!(error = %e, "subscription check failed");
                }
                if let Err(e) = this.schedule().await {
                    tracing::error!(error = %e, "job scheduling failed");
                }
                tokio::select! {
                    _ = this.wake.notified() => {}
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                }
            }
        })
    }

    async fn recover(&self) -> Result<()> {
        let lib = Arc::clone(&self.lib);
        let jobs = blocking(move || lib.jobs()).await?;
        for j in jobs.into_iter().filter(|j| j.state == JobState::Running) {
            // A clean stop queues its jobs again first, so this one was cut
            // off. What it was at is tried once more, then left alone: an
            // item that ends the server would end it at every start.
            let lib = Arc::clone(&self.lib);
            let left = blocking(move || {
                let mut left = Vec::new();
                let mut from = 0;
                loop {
                    let page = lib.job_items(j.id, from, 1000)?;
                    let Some((last, _)) = page.last() else { break };
                    from = last + 1;
                    for (i, mut item) in page {
                        if item.status == JobItemStatus::Working && item.attempts >= MOST_CUT_OFF {
                            item.status = JobItemStatus::Failed;
                            item.note = format!("the server stopped {} times while working on this, so it was left out", item.attempts);
                            item.updated_ms = now_ms();
                            lib.put_job_item(j.id, i, &item)?;
                            left.push(i);
                        }
                    }
                }
                Ok(left)
            })
            .await?;
            for i in left {
                self.log(j.id, LogLevel::Warn, format!("item {}: left out, the server kept stopping while working on it", i + 1)).await;
            }
            let lib = Arc::clone(&self.lib);
            blocking(move || lib.update_job(j.id, |r| r.state = JobState::Queued)).await?;
            tracing::info!(job = j.id, "requeued job interrupted by shutdown");
        }
        Ok(())
    }

    async fn schedule(self: &Arc<Self>) -> Result<()> {
        if self.stopping.load(Ordering::SeqCst) {
            return Ok(());
        }
        {
            let mut running = self.running.lock().await;
            running.retain(|_, (h, _)| !h.is_finished());
            if running.len() >= self.workers {
                return Ok(());
            }
        }
        let now = Instant::now();
        let resting: HashMap<u64, Instant> = {
            let mut r = self.resting.lock().expect("resting lock poisoned");
            r.retain(|_, until| *until > now);
            r.clone()
        };
        let lib = Arc::clone(&self.lib);
        let mut queued: Vec<JobRecord> = blocking(move || lib.jobs())
            .await?
            .into_iter()
            .filter(|j| j.state == JobState::Queued && !resting.contains_key(&j.id))
            .collect();
        // what was asked for by hand first, then subscription checks; each
        // in the order queued
        queued.sort_by_key(|j| (j.kind == JobKind::Subscription, j.id));
        self.urgent.store(queued.iter().any(|j| downloads(j.kind) && j.kind != JobKind::Subscription), Ordering::SeqCst);
        for job in queued {
            let mut running = self.running.lock().await;
            if running.len() >= self.workers {
                break;
            }
            if running.contains_key(&job.id) {
                continue;
            }
            // one download at a time: its files together, not interlaced
            let downloads = downloads(job.kind);
            if downloads && running.values().any(|(_, d)| *d) {
                continue;
            }
            let ctl = Arc::new(AtomicU8::new(CTL_RUN));
            let id = job.id;
            self.controls.lock().await.insert(id, Arc::clone(&ctl));
            let lib = Arc::clone(&self.lib);
            let updated = blocking(move || {
                lib.update_job(id, |r| {
                    if r.state == JobState::Queued {
                        r.state = JobState::Running;
                    }
                })
            })
            .await;
            // gone since the list was read (deleted), or the store failed:
            // the others still get their turn
            let updated = match updated {
                Ok(u) => u,
                Err(e) => {
                    tracing::warn!(job = id, error = %e, "could not start the job");
                    self.controls.lock().await.remove(&id);
                    continue;
                }
            };
            if updated.state != JobState::Running {
                self.controls.lock().await.remove(&id);
                continue;
            }
            let this = Arc::clone(self);
            running.insert(
                id,
                (tokio::spawn(async move {
                    struct Cleanup {
                        runner: Arc<Runner>,
                        id: u64,
                        done: bool,
                    }
                    impl Drop for Cleanup {
                        fn drop(&mut self) {
                            // a task that ended without finishing panicked,
                            // unless the runner is stopping: shutdown aborts
                            // what is still running, which stays Running so
                            // the next start puts it back in the queue
                            // (`recover`). (Not `thread::panicking()`: tokio
                            // drops a panicked task after catching it.)
                            if !self.done && !self.runner.stopping.load(Ordering::SeqCst) {
                                let runner = Arc::clone(&self.runner);
                                let id = self.id;
                                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                                    handle.spawn(async move {
                                        runner.controls.lock().await.remove(&id);
                                        let lib = Arc::clone(&runner.lib);
                                        let _ = blocking(move || {
                                            lib.update_job(id, |r| {
                                                if r.state == JobState::Running {
                                                    r.state = JobState::Failed;
                                                    r.error = Some("job task stopped unexpectedly".into());
                                                }
                                            })
                                        })
                                        .await;
                                        runner.wake.notify_one();
                                    });
                                }
                            }
                        }
                    }
                    let mut guard = Cleanup { runner: Arc::clone(&this), id, done: false };
                    let outcome = this.run_job(updated, ctl).await;
                    this.controls.lock().await.remove(&id);
                    if let Err(e) = outcome {
                        tracing::error!(job = id, error = %e, "job failed");
                        let lib = Arc::clone(&this.lib);
                        let msg = e.to_string();
                        let failed = blocking(move || {
                            lib.update_job(id, |r| {
                                r.state = JobState::Failed;
                                r.error = Some(msg);
                            })
                        })
                        .await;
                        if let Ok(rec) = failed {
                            if let Ok(p) = serde_json::from_str::<ImportJobParams>(&rec.params) {
                                this.report_subscription(&p, &rec, "failed").await;
                            }
                            this.announce(&rec).await;
                        }
                    }
                    guard.done = true;
                    this.wake.notify_one();
                }),
                downloads,
            ));
        }
        Ok(())
    }

    /// Queue a check for every enabled query whose next check is due and
    /// has no job already queued or running.
    async fn check_subscriptions(&self) -> Result<()> {
        if self.stopping.load(Ordering::SeqCst) {
            return Ok(());
        }
        let lib = Arc::clone(&self.lib);
        let subs = blocking(move || lib.subscriptions()).await?;
        if subs.is_empty() {
            return Ok(());
        }
        let lib = Arc::clone(&self.lib);
        let jobs = blocking(move || lib.jobs()).await?;
        let active: Vec<(u64, u32)> = jobs
            .iter()
            .filter(|j| j.kind == JobKind::Subscription && !j.state.is_final())
            .filter_map(|j| {
                let p: ImportJobParams = serde_json::from_str(&j.params).ok()?;
                Some((p.subscription?, p.query_index?))
            })
            .collect();
        // a check whose query or subscription was paused pauses with it, and
        // carries on when they are resumed
        for j in jobs.iter().filter(|j| j.kind == JobKind::Subscription && !j.state.is_final()) {
            let Ok(p) = serde_json::from_str::<ImportJobParams>(&j.params) else { continue };
            let (Some(sid), Some(qi)) = (p.subscription, p.query_index) else { continue };
            let Some(sub) = subs.iter().find(|s| s.id == sid) else { continue };
            let held = sub.paused || sub.queries.get(qi as usize).is_none_or(|q| q.paused || !q.enabled);
            let marked = j.error.as_deref() == Some(PAUSED_WITH_SUBSCRIPTION);
            let id = j.id;
            if held && matches!(j.state, JobState::Running | JobState::Queued) {
                if self.pause(id).await.is_ok() {
                    let lib = Arc::clone(&self.lib);
                    blocking(move || lib.update_job(id, |r| r.error = Some(PAUSED_WITH_SUBSCRIPTION.into()))).await?;
                    self.log(id, LogLevel::Info, "pausing: its subscription or query was paused".into()).await;
                }
            } else if !held && j.state == JobState::Paused && marked {
                let _ = self.resume(id).await;
            }
        }
        let now = now_ms();
        // files each query took over the last day, and when the oldest of
        // those checks ended (when room frees up again)
        let mut today: HashMap<(u64, u32), (u32, u64)> = HashMap::new();
        for j in jobs.iter().filter(|j| j.kind == JobKind::Subscription && j.files > 0 && j.updated_ms + DAY_MS > now) {
            let Ok(p) = serde_json::from_str::<ImportJobParams>(&j.params) else { continue };
            let (Some(sid), Some(qi)) = (p.subscription, p.query_index) else { continue };
            let e = today.entry((sid, qi)).or_insert((0, u64::MAX));
            e.0 += j.files;
            e.1 = e.1.min(j.updated_ms);
        }
        for sub in subs.into_iter().filter(|s| !s.paused) {
            for (i, q) in sub.queries.iter().enumerate() {
                if !q.enabled || q.paused || q.dead || active.contains(&(sub.id, i as u32)) {
                    continue;
                }
                if q.next_check_ms.is_some_and(|t| t > now) {
                    continue;
                }
                let used = today.get(&(sub.id, i as u32)).copied();
                let allowance = self.allowance_of(&sub, i as u32);
                if let (Some((_, per_day)), Some((files, oldest)), Some(_)) = (allowance, used, q.last_check_ms)
                    && files >= per_day
                {
                    // the day's files are taken: try again when the oldest
                    // check of the day leaves the window
                    let (lib, sid, qi) = (Arc::clone(&self.lib), sub.id, i as u32);
                    let at = oldest.saturating_add(DAY_MS).max(now + 60_000);
                    blocking(move || lib.subscription_query_later(sid, qi, at)).await?;
                    continue;
                }
                let left = match (allowance, used) {
                    (Some((_, per_day)), Some((files, _))) => Some(per_day.saturating_sub(files)),
                    _ => None,
                };
                if let Err(e) = self.queue_subscription_check(&sub, i as u32, left).await {
                    tracing::warn!(subscription = sub.id, query = i, error = %e, "could not queue subscription check");
                    // Say so where the person looks: on the query, and once
                    // as a notice. It is tried again in an hour.
                    let why = match &e {
                        JobsError::Params(m) => format!("this check could not start: {m}"),
                        other => format!("this check could not start: {other}"),
                    };
                    let lib = Arc::clone(&self.lib);
                    let (sid, name) = (sub.id, sub.name.clone());
                    let _ = blocking(move || {
                        lib.subscription_check_not_started(sid, i as u32, &why)?;
                        lib.add_notice(
                            hyrust_api_types::NoticeInfo {
                                kind: hyrust_api_types::NoticeKind::Warn,
                                title: format!("{name}: a subscription check could not start"),
                                body: Some(format!("{why}. Open subscriptions to change its downloader or query; it is tried again in an hour.")),
                                ttl_ms: Some(0),
                                key: Some(format!("subscription-start:{sid}:{i}")),
                                ..Default::default()
                            },
                            None,
                        )?;
                        Ok(())
                    })
                    .await;
                }
            }
        }
        Ok(())
    }

    /// The site allowance (`query_allowance`) for a query, by the host its
    /// gallery search goes to.
    fn allowance_of(&self, sub: &SubscriptionInfo, query_index: u32) -> Option<(u32, u32)> {
        let q = sub.queries.get(query_index as usize)?;
        let set = self.downloaders.read().expect("downloader lock poisoned");
        let url = set.gug_by_name(&sub.gug)?.generate(&q.text).ok()?;
        query_allowance(&hyrust_net::host_of(&url)?)
    }

    /// `left_today`: what the query's daily allowance has left, when its
    /// site has one and it has taken files today.
    async fn queue_subscription_check(
        &self,
        sub: &SubscriptionInfo,
        query_index: u32,
        left_today: Option<u32>,
    ) -> Result<JobRecord> {
        let query = sub
            .queries
            .get(query_index as usize)
            .ok_or_else(|| JobsError::Params("no such query".into()))?;
        let first_time = query.last_check_ms.is_none();
        let mut tags = sub.params.tags.clone();
        for t in &query.tags {
            if !tags.contains(t) {
                tags.push(t.clone());
            }
        }
        // the lower of the subscription's own limit (0 = none) and the
        // site's allowance for one query
        let lower = |own: u32, site: u32| if own == 0 { site } else { own.min(site) };
        let own = if first_time { sub.initial_file_limit } else { sub.periodic_file_limit };
        let file_limit = match self.allowance_of(sub, query_index) {
            Some((first, _)) if first_time => lower(own, first),
            Some((_, per_day)) => lower(own, left_today.unwrap_or(per_day)),
            None => own,
        };
        let params = ImportJobParams {
            gug: Some(sub.gug.clone()),
            query: Some(query.text.clone()),
            file_limit,
            subscription: Some(sub.id),
            query_index: Some(query_index),
            tags,
            ..sub.params.clone()
        };
        let shown = if query.name.is_empty() { &query.text } else { &query.name };
        let name = format!("{}: {shown}", sub.name);
        let rec = self
            .create(JobKind::Subscription, &name, &params, Vec::new())
            .await?;
        let lib = Arc::clone(&self.lib);
        let (sid, jid) = (sub.id, rec.id);
        blocking(move || lib.subscription_run_started(sid, query_index, jid)).await?;
        tracing::info!(
            subscription = sub.id,
            query = query_index,
            job = rec.id,
            "queued subscription check"
        );
        Ok(rec)
    }

    /// Make every query of a subscription (or one of them) due now, reviving
    /// a dead one, and nudge the scheduler.
    pub async fn run_subscription_now(&self, id: u64, query: Option<u32>) -> Result<SubscriptionInfo> {
        let lib = Arc::clone(&self.lib);
        let now = now_ms();
        let info = blocking(move || {
            lib.modify_subscription(id, |s| {
                for (i, q) in s.queries.iter_mut().enumerate() {
                    if query.is_none_or(|want| want == i as u32) {
                        q.next_check_ms = Some(now);
                        q.dead = false;
                    }
                }
            })
        })
        .await?;
        self.wake.notify_one();
        Ok(info)
    }

    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Queue a new job and nudge the scheduler. Gallery and subscription
    /// jobs resolve their generator and query into the first gallery page.
    pub async fn create(
        &self,
        kind: JobKind,
        name: &str,
        params: &ImportJobParams,
        mut sources: Vec<String>,
    ) -> Result<JobRecord> {
        if matches!(kind, JobKind::Gallery | JobKind::Subscription) {
            let gug_name = params
                .gug
                .clone()
                .ok_or_else(|| JobsError::Params("gallery jobs need a gug".into()))?;
            let query = params.query.clone().unwrap_or_default();
            if query.trim().is_empty() {
                return Err(JobsError::Params("gallery jobs need a query".into()));
            }
            let set = self.downloaders.read().expect("downloader lock poisoned");
            let gug = set.gug_by_name(&gug_name).ok_or_else(|| {
                JobsError::Params(format!("no gallery url generator named {gug_name:?}"))
            })?;
            let url = gug
                .generate(query.trim())
                .map_err(|e| JobsError::Params(e.to_string()))?;
            sources = vec![url];
        }
        let mut params = params.clone();
        self.let_deleted_in(&mut params).await?;
        let lib = Arc::clone(&self.lib);
        let name = name.to_string();
        let params = serde_json::to_string(&params).map_err(|e| JobsError::Params(e.to_string()))?;
        let rec = blocking(move || lib.create_job(kind, &name, &params, &sources)).await?;
        self.wake.notify_one();
        Ok(rec)
    }

    /// The library's switch that lets files deleted for good back in, put
    /// into a job as it is made: what is sent while it is on brings them
    /// back, also if it runs after the switch is off again. Never a
    /// subscription's, which would fetch all that was weeded out of it.
    async fn let_deleted_in(&self, params: &mut ImportJobParams) -> Result<()> {
        if params.subscription.is_none() && !params.allow_deleted {
            let lib = Arc::clone(&self.lib);
            params.allow_deleted = blocking(move || lib.deleted_let_in()).await?;
        }
        Ok(())
    }

    /// A browser's "send to Hyrust". A page (or the link an image sits
    /// in) that a downloader knows is handed to that downloader, which
    /// gets the original file with its tags; a search or listing page is
    /// only used that way when the whole page was sent. Otherwise the
    /// image urls are downloaded as they are, each with the page as its
    /// source url (and Referer), so "files from this site" still finds
    /// them when the images live on another host.
    pub async fn create_web(&self, send: &hyrust_api_types::WebSendBody, params: &ImportJobParams) -> Result<(JobRecord, &'static str, u32)> {
        let web = |u: &Option<String>| u.as_deref().map(str::trim).filter(|u| u.starts_with("http://") || u.starts_with("https://")).map(String::from);
        let (page, link) = (web(&send.page), web(&send.link));
        let mut images: Vec<String> = Vec::new();
        for u in &send.images {
            if let Some(u) = web(&Some(u.clone()))
                && !images.contains(&u)
            {
                images.push(u);
            }
        }
        // Some(true) a listing, Some(false) a post page, None unknown.
        let kind_of = |url: &str| -> Option<bool> {
            let set = self.downloaders.read().expect("downloader lock poisoned");
            match set.plan(url) {
                Ok(Plan::Parse { class, .. }) => Some(class.is_gallery()),
                _ => None,
            }
        };
        let parsed: Option<(String, &'static str)> = if send.whole_page {
            page.as_ref().and_then(|p| kind_of(p).map(|g| (p.clone(), if g { "gallery" } else { "post" })))
        } else {
            [&link, &page].into_iter().flatten().find(|u| kind_of(u) == Some(false)).map(|u| (u.clone(), "post"))
        };
        let title = send.title.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(|t| t.chars().take(80).collect::<String>());
        let host = |u: &str| hyrust_net::host_of(u).unwrap_or_else(|| "the web".into());
        // One image whose original is to be looked for first.
        let mut params = params.clone();
        if send.find_original && !send.whole_page && let Some(image) = images.first() {
            params.find_original = Some(image.clone());
            params.seen_site =
                page.as_deref().or(link.as_deref()).and_then(site_name);
        }
        let params = &params;
        if let Some((url, mode)) = parsed {
            let name = title.clone().unwrap_or_else(|| format!("page from {}", host(&url)));
            // A post: keep what the browser showed, in case the site will
            // not give the post to the downloader.
            let mut params = params.clone();
            if mode == "post" {
                params.seen_files = images.iter().take(500).cloned().collect();
                params.seen_title = title;
            }
            return Ok((self.create(JobKind::ImportUrls, &name, &params, vec![url]).await?, mode, 0));
        }
        if images.is_empty() {
            return Err(JobsError::Params(match &page {
                Some(p) if send.whole_page => format!("Hyrust has no downloader for {} and no images were found on the page", host(p)),
                _ => "nothing to download: the image has no web address (it may be drawn by the page itself)".into(),
            }));
        }
        if images.len() > 500 {
            return Err(JobsError::Params(format!("{} images is more than one send takes (500)", images.len())));
        }
        let name = match (&title, &page) {
            (Some(t), _) => t.clone(),
            (None, Some(p)) => format!("{} from {}", if images.len() == 1 { "image" } else { "images" }, host(p)),
            (None, None) => format!("image from {}", host(&images[0])),
        };
        // Who posted it, when the page's address says so (x.com/name/status/1):
        // the image's own address does not. An original found by a lookup is
        // taken in place of this item, with its own creator tag.
        let creator = [&link, &page].into_iter().flatten().find_map(|u| creator_of(u));
        let items: Vec<(String, Option<String>)> = images
            .iter()
            .map(|u| {
                let post = PostData {
                    file_urls: vec![u.clone()],
                    source_urls: page.iter().cloned().collect(),
                    title: title.clone(),
                    // the page is every image's source: dedupe by the image's own url
                    shared_source: true,
                    referer: page.clone(),
                    site: page.as_deref().and_then(site_name),
                    tags: creator.iter().cloned().collect(),
                    ..Default::default()
                };
                (u.clone(), serde_json::to_string(&post).ok())
            })
            .collect();
        // How many are in the library already under their own url, so the
        // sender can say so at once. (The job still runs: it adds the page
        // and the tags to those files.)
        let normal: Vec<String> = {
            let set = self.downloaders.read().expect("downloader lock poisoned");
            images.iter().map(|u| set.normalise(u)).collect()
        };
        let mut params = params.clone();
        self.let_deleted_in(&mut params).await?;
        let lib = Arc::clone(&self.lib);
        let again = params.allow_deleted;
        let known = blocking(move || {
            let mut n = 0u32;
            for u in &normal {
                if known_under(&lib, u, again)?.is_some() {
                    n += 1;
                }
            }
            Ok(n)
        })
        .await?;
        let lib = Arc::clone(&self.lib);
        // Already here under its own address: nothing to ask SauceNAO for.
        if known as usize >= images.len() {
            params.find_original = None;
        }
        let params = serde_json::to_string(&params).map_err(|e| JobsError::Params(e.to_string()))?;
        let rec = blocking(move || lib.create_job_with_payloads(JobKind::ImportUrls, &name, &params, &items)).await?;
        self.wake.notify_one();
        Ok((rec, "images", known))
    }

    pub async fn pause(&self, id: u64) -> Result<JobRecord> {
        let lib = Arc::clone(&self.lib);
        let job = blocking(move || lib.job(id)).await?;
        match job.state {
            JobState::Running => {
                if let Some(c) = self.controls.lock().await.get(&id) {
                    c.store(CTL_PAUSE, Ordering::SeqCst);
                }
                Ok(job)
            }
            JobState::Queued => {
                let lib = Arc::clone(&self.lib);
                Ok(blocking(move || lib.update_job(id, |r| r.state = JobState::Paused)).await?)
            }
            s => Err(JobsError::WrongState(id, s, "pause")),
        }
    }

    pub async fn resume(&self, id: u64) -> Result<JobRecord> {
        let lib = Arc::clone(&self.lib);
        let job = blocking(move || lib.job(id)).await?;
        match job.state {
            JobState::Paused | JobState::Failed => {
                let lib = Arc::clone(&self.lib);
                let rec = blocking(move || {
                    lib.update_job(id, |r| {
                        r.state = JobState::Queued;
                        r.error = None;
                    })
                })
                .await?;
                self.wake.notify_one();
                Ok(rec)
            }
            JobState::Running
                if self
                    .controls
                    .lock()
                    .await
                    .get(&id)
                    .is_some_and(|c| c.load(Ordering::SeqCst) == CTL_PAUSE) =>
            {
                if let Some(c) = self.controls.lock().await.get(&id) {
                    c.store(CTL_RUN, Ordering::SeqCst);
                }
                Ok(job)
            }
            s => Err(JobsError::WrongState(id, s, "resume")),
        }
    }

    pub async fn cancel(&self, id: u64) -> Result<JobRecord> {
        let lib = Arc::clone(&self.lib);
        let job = blocking(move || lib.job(id)).await?;
        match job.state {
            JobState::Running => {
                if let Some(c) = self.controls.lock().await.get(&id) {
                    c.store(CTL_CANCEL, Ordering::SeqCst);
                }
                Ok(job)
            }
            JobState::Queued | JobState::Paused => {
                let lib = Arc::clone(&self.lib);
                Ok(blocking(move || lib.update_job(id, |r| r.state = JobState::Cancelled)).await?)
            }
            s => Err(JobsError::WrongState(id, s, "cancel")),
        }
    }

    /// Delete a job that is not running.
    pub async fn delete(&self, id: u64) -> Result<bool> {
        let lib = Arc::clone(&self.lib);
        let job = blocking(move || lib.job(id)).await?;
        if job.state == JobState::Running {
            return Err(JobsError::WrongState(id, job.state, "delete"));
        }
        let lib = Arc::clone(&self.lib);
        blocking(move || lib.delete_job(id)).await
    }

    async fn run_job(&self, job: JobRecord, ctl: Arc<AtomicU8>) -> Result<()> {
        let id = job.id;
        let mut params: ImportJobParams =
            serde_json::from_str(&job.params).map_err(|e| JobsError::Params(e.to_string()))?;
        // `schedule` made it Running (only if it was still Queued), so a
        // pause or cancel in between is not overwritten here
        self.log(id, LogLevel::Info, format!("started: {} items", job.total))
            .await;
        // A route that must exit in a given country is checked first, so a
        // VPN that is down fails the job instead of downloading from home.
        {
            let first = {
                let lib = Arc::clone(&self.lib);
                blocking(move || lib.job_item(id, 0)).await?.map(|it| it.source)
            };
            let route = match params.route.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
                Some(r) => Some(r.to_string()),
                None => first
                    .as_deref()
                    .and_then(|url| self.fetcher.route_for(None, url).ok())
                    .map(|c| c.route)
                    .filter(|r| !r.is_empty()),
            };
            if let Some(route) = &route {
                match self.fetcher.verify_route(route).await {
                    Ok(Some(exit)) => {
                        self.log(id, LogLevel::Info, format!("route {route} exits in {} ({})", exit.country, exit.city))
                            .await;
                    }
                    Ok(None) => {}
                    Err(e) => return Err(JobsError::Route { route: route.clone(), why: e.to_string() }),
                }
            }
            // pixiv and fanbox only serve Japan properly and sit behind
            // challenge pages: without both in place nothing is asked of them.
            if let Some(site) = first.as_deref().and_then(japan_only_site) {
                self.japan_preflight(id, &params, site, route.as_deref()).await?;
            }
        }
        let mut ctx = self.context(&params).await?;

        let mut index: u32 = 0;
        let mut gallery = GalleryProgress::default();
        // carrying on after stepping aside (or a restart): the posts queued
        // already count toward the file limit, and the pages read
        if matches!(job.kind, JobKind::Gallery | JobKind::Subscription) && job.total > 1 {
            let lib = Arc::clone(&self.lib);
            let total = job.total;
            let (posts, pages) = blocking(move || {
                let mut n = (0usize, 0u32);
                for i in 0..total {
                    if lib.job_item_payload(id, i)?.is_some() { n.0 += 1 } else { n.1 += 1 }
                }
                Ok(n)
            })
            .await?;
            gallery = GalleryProgress { pages, queued: posts };
        }
        loop {
            let lib = Arc::clone(&self.lib);
            let current = blocking(move || lib.job(id)).await?;
            if index >= current.total {
                break;
            }
            match ctl.load(Ordering::SeqCst) {
                CTL_PAUSE => {
                    let lib = Arc::clone(&self.lib);
                    let rec = blocking(move || lib.update_job(id, |r| r.state = JobState::Paused))
                        .await?;
                    self.log(id, LogLevel::Info, "paused".into()).await;
                    self.report_subscription(&params, &rec, "paused").await;
                    return Ok(());
                }
                CTL_STOP => {
                    let lib = Arc::clone(&self.lib);
                    blocking(move || lib.update_job(id, |r| r.state = JobState::Queued)).await?;
                    self.log(id, LogLevel::Info, "stopped with the server; it carries on at the next start".into()).await;
                    return Ok(());
                }
                CTL_CANCEL => {
                    let lib = Arc::clone(&self.lib);
                    let rec =
                        blocking(move || lib.update_job(id, |r| r.state = JobState::Cancelled))
                            .await?;
                    self.log(id, LogLevel::Info, "cancelled".into()).await;
                    self.report_subscription(&params, &rec, "cancelled").await;
                    self.announce(&rec).await;
                    return Ok(());
                }
                _ => {}
            }
            // something sent by hand is waiting: a subscription check
            // steps aside and carries on after it
            if job.kind == JobKind::Subscription && self.urgent.load(Ordering::SeqCst) {
                let lib = Arc::clone(&self.lib);
                blocking(move || {
                    lib.update_job(id, |r| {
                        if r.state == JobState::Running {
                            r.state = JobState::Queued;
                        }
                    })
                })
                .await?;
                self.log(id, LogLevel::Info, "stepping aside for a download sent by hand; it carries on after it".into()).await;
                return Ok(());
            }
            let lib = Arc::clone(&self.lib);
            let i = index;
            let Some(item) = blocking(move || lib.job_item(id, i)).await? else {
                index += 1;
                continue;
            };
            if !matches!(item.status, JobItemStatus::Pending | JobItemStatus::Working) {
                index += 1;
                continue;
            }
            let mut item = item;
            item.status = JobItemStatus::Working;
            item.attempts += 1;
            item.updated_ms = now_ms();
            {
                let lib = Arc::clone(&self.lib);
                let it = item.clone();
                blocking(move || lib.put_job_item(id, i, &it)).await?;
            }
            // A browser's send that wants the original: the lookup services
            // are asked once, one after the other until one leads to a post
            // that can be had, before anything is downloaded.
            let mut original: Option<ItemOutcome> = None;
            // Why what was sent is taken after all; told in the item's note.
            let mut unfound: Option<String> = None;
            if index == 0
                && let Some(image) = params.find_original.take()
            {
                let lookups = self.lookups();
                let mut whys: Vec<String> = Vec::new();
                if lookups.is_empty() {
                    whys.push(
                        "no image lookup is on: add a FuzzySearch key (header x-api-key for api.fuzzysearch.net) or a SauceNAO key (query parameter api_key for saucenao.com) in settings"
                            .into(),
                    );
                }
                for by in lookups {
                    match self.find_original(by, &image, params.seen_site.as_deref()).await {
                        Ok(url) => {
                            self.log(id, LogLevel::Info, format!("{} found the original: {url}", by.name())).await;
                            match self.import_url(id, &url, &ctx, &mut gallery).await {
                                Ok((status, note, Some(file))) => {
                                    let note = if note.is_empty() { String::new() } else { format!("{note}; ") };
                                    original = Some(Ok((status, format!("{note}{} {}: {url}", original::FOUND_BY, by.name()), Some(file))));
                                    break;
                                }
                                Ok((_, note, None)) => whys.push(format!("{}'s match {url} could not be taken ({note})", by.name())),
                                Err(e) => whys.push(format!("{}'s match {url} could not be taken ({e})", by.name())),
                            }
                        }
                        Err(why) => whys.push(why),
                    }
                }
                if original.is_none() {
                    let why = whys.join("; ");
                    self.log(id, LogLevel::Warn, format!("{why}; taking what was sent")).await;
                    unfound = Some(format!("{} {why}", original::NO_ORIGINAL));
                }
                // What was sent is taken as it is, and says where it is from.
                if original.is_none()
                    && let Some(site) = &params.seen_site
                {
                    let tag = format!("source:{site}");
                    if !params.tags.contains(&tag) {
                        params.tags.push(tag);
                    }
                }
                // Asked once: kept so with the job, for a run after a restart.
                let json = serde_json::to_string(&params).map_err(|e| JobsError::Params(e.to_string()))?;
                let lib = Arc::clone(&self.lib);
                blocking(move || lib.update_job(id, |r| r.params = json)).await?;
                ctx = self.context(&params).await?;
            }
            let outcome = match original {
                Some(o) => o,
                None => match job.kind {
                JobKind::ImportPaths => self.import_path(&item.source, &ctx).await,
                JobKind::RecoverFiles => self.recover_file(&item.source, &ctx).await,
                JobKind::ImportUrls | JobKind::Gallery | JobKind::Subscription => {
                    let lib = Arc::clone(&self.lib);
                    let payload = blocking(move || lib.job_item_payload(id, i)).await?;
                    match payload.and_then(|p| serde_json::from_str::<PostData>(&p).ok()) {
                        Some(post) => {
                            // A gallery that only lists post pages (pixiv's
                            // profile and search) hands each page on as a
                            // url item: fetched and parsed, not downloaded.
                            let page = post.file_urls.len() == 1 && {
                                let set = self.downloaders.read().expect("downloader lock poisoned");
                                matches!(set.plan(&post.file_urls[0]), Ok(Plan::Parse { .. }))
                            };
                            let r = if page {
                                self.import_url(id, &post.file_urls[0], &ctx, &mut gallery).await
                            } else {
                                self.import_post(id, post, &ctx).await
                            };
                            if let Some(sid) = ctx.subscription {
                                let lib = Arc::clone(&self.lib);
                                let url = item.source.clone();
                                let _ =
                                    blocking(move || lib.mark_subscription_seen(sid, &[url])).await;
                            }
                            r
                        }
                        None => self.import_url(id, &item.source, &ctx, &mut gallery).await,
                    }
                }
            },
            };
            // A post page sent from a browser that its downloader could not
            // get (vetoed, or failed for anything but bandwidth): take the
            // files the browser showed there instead, with the page as
            // their source.
            let refused = match &outcome {
                Ok((JobItemStatus::Skipped, note, None)) if note.starts_with("vetoed") => Some(note.clone()),
                Err(e) if bandwidth_wait(e).is_none() => Some(e.to_string()),
                _ => None,
            };
            let outcome = match refused {
                Some(why) if index == 0 && !params.seen_files.is_empty() => {
                    let page = item.source.clone();
                    let items: Vec<(String, Option<String>)> = params
                        .seen_files
                        .iter()
                        .map(|u| {
                            let post = PostData {
                                file_urls: vec![u.clone()],
                                source_urls: vec![page.clone()],
                                title: params.seen_title.clone(),
                                shared_source: true,
                                referer: Some(page.clone()),
                                site: site_name(&page),
                                tags: creator_of(&page).into_iter().collect(),
                                ..Default::default()
                            };
                            (u.clone(), serde_json::to_string(&post).ok())
                        })
                        .collect();
                    let n = items.len();
                    let lib = Arc::clone(&self.lib);
                    blocking(move || lib.append_job_items(id, &items)).await?;
                    self.log(id, LogLevel::Warn, format!("{page}: {why}; taking what the browser showed instead ({n} queued)")).await;
                    Ok((JobItemStatus::Skipped, format!("{why}; {SEEN_INSTEAD}"), None))
                }
                _ => outcome,
            };
            match outcome {
                Ok((status, note, file)) => {
                    item.status = status;
                    item.note = match unfound {
                        Some(why) if note.is_empty() => why,
                        Some(why) => format!("{note}; {why}"),
                        None => note,
                    };
                    item.file_id = file.map(FileId::raw);
                }
                Err(e) if bandwidth_wait(&e).is_some() => {
                    // Not a failure of the item: the rules say later. The
                    // item goes back to pending untouched.
                    let (context, wait_secs) = bandwidth_wait(&e).expect("checked");
                    item.status = JobItemStatus::Pending;
                    item.attempts = item.attempts.saturating_sub(1);
                    item.updated_ms = now_ms();
                    {
                        let lib = Arc::clone(&self.lib);
                        let it = item.clone();
                        blocking(move || lib.put_job_item(id, i, &it)).await?;
                    }
                    let left = current.total.saturating_sub(index);
                    if params.subscription.is_some() {
                        // A subscription leaves the rest for its next check,
                        // as Hydrus does: "no more bandwidth to download
                        // files, will do some more later".
                        let lib = Arc::clone(&self.lib);
                        let rec = blocking(move || lib.update_job(id, |r| r.state = JobState::Done)).await?;
                        let note = format!(
                            "short on bandwidth for {context}: {left} items wait for the next check in about {}",
                            hyrust_net::human_wait(wait_secs)
                        );
                        self.log(id, LogLevel::Warn, note.clone()).await;
                        self.report_subscription_deferred(&params, &rec, wait_secs, &note).await;
                        return Ok(());
                    }
                    self.log(
                        id,
                        LogLevel::Warn,
                        format!(
                            "waiting about {} to stay within the pace set for {}; the next download goes meanwhile, and this one carries on by itself",
                            hyrust_net::human_wait(wait_secs),
                            context.strip_prefix("domain:").unwrap_or(&context)
                        ),
                    )
                    .await;
                    // Step aside: back in the queue, not started again
                    // until the allowance is back, so the next download
                    // (maybe for another site) need not wait for this one.
                    self.resting.lock().expect("resting lock poisoned").insert(id, Instant::now() + Duration::from_secs(wait_secs.max(1)));
                    let lib = Arc::clone(&self.lib);
                    blocking(move || {
                        lib.update_job(id, |r| {
                            if r.state == JobState::Running {
                                r.state = JobState::Queued;
                            }
                        })
                    })
                    .await?;
                    return Ok(());
                }
                Err(e) => {
                    item.status = JobItemStatus::Failed;
                    item.note = e.to_string();
                    self.log(id, LogLevel::Error, format!("{}: {e}", item.source))
                        .await;
                }
            }
            item.updated_ms = now_ms();
            let lib = Arc::clone(&self.lib);
            let it = item.clone();
            blocking(move || lib.put_job_item(id, i, &it)).await?;
            index += 1;
        }

        let lib = Arc::clone(&self.lib);
        let rec = blocking(move || lib.update_job(id, |r| r.state = JobState::Done)).await?;
        self.log(
            id,
            LogLevel::Info,
            format!(
                "finished: {} done, {} skipped, {} failed",
                rec.done, rec.skipped, rec.failed
            ),
        )
        .await;
        self.report_subscription(&params, &rec, "done").await;
        self.announce(&rec).await;
        Ok(())
    }

    /// Keep a notice about a finished job, in the notice markup: the name
    /// as a pill, the outcome coloured, the counts by meaning. A
    /// subscription check that found nothing and failed nothing is not
    /// news and leaves none.
    async fn announce(&self, rec: &JobRecord) {
        if rec.kind == JobKind::Subscription && rec.state == JobState::Done && rec.files == 0 && rec.failed == 0 {
            return;
        }
        let kind_label = match rec.kind {
            JobKind::Subscription => "subscription",
            JobKind::Gallery => "gallery download",
            JobKind::ImportUrls => "download",
            JobKind::ImportPaths => "import",
            JobKind::RecoverFiles => "file recovery",
        };
        let (word, kind) = match rec.state {
            JobState::Done if rec.failed > 0 && rec.files == 0 => ("<bad>completed with failures</bad>", NoticeKind::Danger),
            JobState::Done if rec.failed > 0 => ("<warn>completed with failures</warn>", NoticeKind::Warn),
            JobState::Done => ("<good>completed</good>", NoticeKind::Success),
            JobState::Failed => ("<bad>failed</bad>", NoticeKind::Danger),
            JobState::Cancelled => ("<warn>cancelled</warn>", NoticeKind::Warn),
            _ => return,
        };
        let mut parts = vec![if rec.files > 0 { format!("<good>{} new</good>", rec.files) } else { "<muted>nothing new</muted>".to_string() }];
        if rec.skipped > 0 {
            parts.push(format!("<warn>{} skipped</warn>", rec.skipped));
        }
        if rec.failed > 0 {
            parts.push(format!("<bad>{} failed</bad>", rec.failed));
        }
        let pages = rec.done.saturating_sub(rec.files);
        if pages > 0 && matches!(rec.kind, JobKind::Gallery | JobKind::Subscription) {
            parts.push(format!("<muted>{pages} {}</muted>", if pages == 1 { "page" } else { "pages" }));
        }
        let body = match (&rec.error, rec.state) {
            (Some(e), JobState::Failed) => format!("<bad>{}</bad>", esc(e)),
            _ => parts.join(", "),
        };
        let notice = NoticeInfo {
            id: 0,
            kind,
            title: format!("<tag>{}</tag> {kind_label} {word}", esc(&rec.name)),
            body: Some(body),
            ttl_ms: Some(0),
            source: Some("jobs".into()),
            at_ms: 0,
            read: false,
            job: Some(rec.id),
            key: Some(format!("job:{}", rec.id)),
        };
        let lib = Arc::clone(&self.lib);
        if let Err(e) = blocking(move || lib.add_notice(notice, None)).await {
            tracing::warn!(job = rec.id, error = %e, "could not keep the job's notice");
        }
    }

    /// Tell the subscription how its check went. Files counted are the
    /// items that added a file (gallery page items carry none). A job that
    /// ran to the end but added nothing while something failed (the gallery
    /// page unreachable, every download refused) is a failed check, with
    /// the first failure as its reason, so the subscription does not take
    /// it for "nothing new" and wait a month.
    async fn report_subscription(&self, params: &ImportJobParams, rec: &JobRecord, status: &str) {
        let (Some(sid), Some(qi)) = (params.subscription, params.query_index) else {
            return;
        };
        let lib = Arc::clone(&self.lib);
        let (id, total) = (rec.id, rec.total);
        let (new_files, first_failure) = blocking(move || {
            let items = lib.job_items(id, 0, total as usize)?;
            let new_files = items
                .iter()
                .filter(|(_, it)| it.status == JobItemStatus::Done && it.file_id.is_some())
                .count() as u32;
            let first_failure = items
                .iter()
                .find(|(_, it)| it.status == JobItemStatus::Failed)
                .map(|(_, it)| {
                    // Transport errors already name the url; do not repeat it.
                    if it.note.contains(&it.source) {
                        it.note.clone()
                    } else {
                        format!("{}: {}", it.source, it.note)
                    }
                });
            Ok((new_files, first_failure))
        })
        .await
        .unwrap_or((0, None));
        let (status, error) = match status {
            "done" if new_files == 0 && first_failure.is_some() => ("failed", first_failure),
            "failed" => ("failed", rec.error.clone().or(first_failure)),
            other => (other, None),
        };
        let lib = Arc::clone(&self.lib);
        let status = status.to_string();
        if let Err(e) = blocking(move || {
            lib.subscription_run_finished(sid, qi, id, new_files, &status, error.as_deref())
        })
        .await
        {
            tracing::warn!(subscription = sid, error = %e, "could not record subscription run");
        }
    }

    /// What every item of a job is imported with, from the job's parameters.
    async fn context(&self, params: &ImportJobParams) -> Result<Arc<JobContext>> {
        let lib = Arc::clone(&self.lib);
        let p = params.clone();
        // a subscription check on a site that allows each query its own files
        let per_query = {
            let set = self.downloaders.read().expect("downloader lock poisoned");
            p.subscription.is_some()
                && p.gug.as_deref().and_then(|g| set.gug_by_name(g)).and_then(|g| g.generate(p.query.as_deref().unwrap_or_default()).ok()).and_then(|u| hyrust_net::host_of(&u)).is_some_and(|h| query_allowance(&h).is_some())
        };
        Ok(Arc::new(
                blocking(move || {
                    let opts = lib.import_options_from(
                        &p.tags,
                        p.tag_service.as_deref(),
                        p.archived,
                        p.allow_deleted,
                    )?;
                    let parsed_tag_service = match p.parsed_tag_service.as_deref() {
                        Some(s) => lib.resolve_service(s)?.id,
                        None => lib
                            .resolve_service("downloader tags")
                            .map(|s| s.id)
                            .or_else(|_| lib.default_tag_service().map(|s| s.id))?,
                    };
                    let seen = match p.subscription {
                        Some(sid) => Some(
                            lib.subscription_seen_urls(sid)?
                                .into_iter()
                                .collect::<HashSet<String>>(),
                        ),
                        None => None,
                    };
                    let behind = match (p.subscription, p.query_index) {
                        (Some(sid), Some(qi)) => lib.subscription_behind(sid, qi)?,
                        _ => false,
                    };
                    Ok(JobContext {
                        source_tags: lib.source_tags_on()?,
                        behind,
                        again: p.allow_deleted && p.subscription.is_none(),
                        opts,
                        parsed_tag_service,
                        file_limit: p.file_limit,
                        // a site with a per-query allowance has no
                        // subscription-wide budget besides
                        contexts: match p.subscription {
                            Some(s) if !per_query => vec![format!("subscription:{s}")],
                            _ => Vec::new(),
                        },
                        subscription: p.subscription,
                        route: p.route.clone().filter(|r| !r.trim().is_empty()),
                        seen,
                    })
                })
                .await?,
        ))
    }

    /// Files in "my files" without any `source:` tag, by the one site each
    /// came from. A file is from a site when one of its urls is a post page
    /// a downloader knows, or any address (a post, or the file itself on
    /// the site's file host) of a site a downloader reads posts from; urls
    /// on a host no downloader knows say nothing. With urls on several
    /// sites the file is a booru's when a booru is among them (the rest are
    /// the sources the booru names), and otherwise the site most of its
    /// urls are on.
    fn source_tags_missing_sync(lib: &Library, downloaders: &RwLock<DownloaderSet>) -> hyrust_library::Result<Vec<(String, Vec<u32>)>> {
        use hyrust_library::tagging::collects_from_elsewhere;
        let set = downloaders.read().expect("downloader lock poisoned");
        let mut by_domain: HashMap<String, Vec<&hyrust_downloader::UrlClass>> = HashMap::new();
        let mut by_site: HashMap<String, Vec<u32>> = HashMap::new();
        let post_sites: HashSet<String> =
            set.url_classes.iter().filter(|c| c.is_post()).flat_map(|c| c.domain_mask.raw_domains.iter()).filter_map(|d| site_name(d)).collect();
        let files = lib.search_bitmap(&["system:everything".to_string()], None, None)?;
        // A file that says where it is from, in whatever words, is left alone.
        let sourced = lib.search_bitmap(&["source:*".to_string()], None, None)?;
        let read = lib.store.read().map_err(LibraryError::from)?;
        for id in files.iter().filter(|id| !sourced.contains(*id)) {
            // (site, how many of the file's urls are on it)
            let mut sites: Vec<(String, u32)> = Vec::new();
            for url in read.file_urls(FileId::new(id)).map_err(LibraryError::from)? {
                let Some(site) = site_name(&url) else { continue };
                if let Some(seen) = sites.iter_mut().find(|(s, _)| *s == site) {
                    seen.1 += 1;
                    continue;
                }
                let from = post_sites.contains(&site) || {
                    let Ok(domain) = hyrust_downloader::urls::domain_of(&url) else { continue };
                    let classes = by_domain.entry(domain).or_insert_with_key(|d| set.classes_for_domain(d));
                    classes.iter().find(|c| c.matches(&url)).is_some_and(|c| c.is_post())
                };
                if from {
                    sites.push((site, 1));
                }
            }
            if sites.iter().any(|(s, _)| collects_from_elsewhere(s)) {
                sites.retain(|(s, _)| collects_from_elsewhere(s));
            }
            sites.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            if let Some((site, _)) = sites.into_iter().next() {
                by_site.entry(site).or_default().push(id);
            }
        }
        let mut out: Vec<(String, Vec<u32>)> = by_site.into_iter().collect();
        out.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
        Ok(out)
    }

    /// How many files of each site lack its `source:` tag.
    pub async fn source_tags_missing(&self) -> Result<Vec<(String, u64)>> {
        let (lib, set) = (Arc::clone(&self.lib), Arc::clone(&self.downloaders));
        blocking(move || Ok(Self::source_tags_missing_sync(&lib, &set)?.into_iter().map(|(s, ids)| (s, ids.len() as u64)).collect())).await
    }

    /// Give the files of `sites` that lack it their `source:` tag, in the
    /// tag service downloads write to. Returns how many files were tagged.
    pub async fn source_tags_apply(&self, sites: Vec<String>) -> Result<u64> {
        let (lib, set) = (Arc::clone(&self.lib), Arc::clone(&self.downloaders));
        blocking(move || {
            let service = lib.resolve_service("downloader tags").map(|s| s.id).or_else(|_| lib.default_tag_service().map(|s| s.id))?;
            let mut tagged = 0;
            for (site, ids) in Self::source_tags_missing_sync(&lib, &set)? {
                if !sites.contains(&site) {
                    continue;
                }
                let Ok(tag) = hyrust_core::Tag::parse(&format!("source:{site}")) else { continue };
                let ids: Vec<FileId> = ids.into_iter().map(FileId::new).collect();
                lib.edit_tags_many(&ids, service, &hyrust_library::TagEdit { add: vec![tag], remove: Vec::new() })?;
                tagged += ids.len() as u64;
            }
            Ok(tagged)
        })
        .await
    }

    /// The lookup services whose key is in the network settings, in the
    /// order they are asked.
    fn lookups(&self) -> Vec<Lookup> {
        let cfg = self.fetcher.config();
        let mut out = Vec::new();
        if !cfg.e621_iqdb_url.trim().is_empty() {
            out.push(Lookup::E621);
        }
        if self.fetcher.has_header(&cfg.fuzzysearch_url, "x-api-key") {
            out.push(Lookup::FuzzySearch);
        }
        if self.fetcher.has_param(&cfg.saucenao_url, "api_key") {
            out.push(Lookup::SauceNao);
        }
        out
    }

    /// Ask a lookup service which post holds the image at `image`, and
    /// name the first one Hyrust has a downloader for. `Err` says why
    /// there is none, in words for the job's log.
    async fn find_original(&self, by: Lookup, image: &str, site: Option<&str>) -> std::result::Result<String, String> {
        let name = by.name();
        let cfg = self.fetcher.config();
        let question = match by {
            Lookup::E621 => original::e621_question(&cfg.e621_iqdb_url, image),
            Lookup::FuzzySearch => original::fuzzysearch_question(&cfg.fuzzysearch_url, image),
            Lookup::SauceNao => original::saucenao_question(&cfg.saucenao_url, image),
        }
        .ok_or_else(|| format!("{name}'s address in the settings is not a web address"))?;
        if by == Lookup::E621 {
            original::e621_turn(&question).await;
        }
        // The error's own text is not passed on: its url may hold the API key.
        let answer = self.fetcher.get_for(None, &question, &[], &[]).await.map_err(|e| match e {
            hyrust_net::NetError::Status { status: 429, .. } => format!("{name}'s search limit is used up for now"),
            hyrust_net::NetError::Status { status: 401 | 403, .. } => format!("{name} refused the search: check its API key in settings"),
            hyrust_net::NetError::Status { status: 400 | 422, .. } => {
                format!("{name} could not fetch the image itself (it may not read from the site the image is on)")
            }
            hyrust_net::NetError::Status { status, .. } => format!("{name} answered http {status}"),
            hyrust_net::NetError::Bandwidth { wait_secs, .. } => {
                format!("{name} has been asked as often as Hyrust allows; more in about {}", hyrust_net::human_wait(wait_secs))
            }
            hyrust_net::NetError::Challenge { .. } | hyrust_net::NetError::Solver(_) => {
                format!("{name} sits behind a challenge page: it needs FlareSolverr set up in settings")
            }
            _ => format!("{name} could not be reached"),
        })?;
        let found = match by {
            Lookup::E621 => original::e621_candidates(&answer.bytes),
            Lookup::FuzzySearch => original::fuzzysearch_candidates(&answer.bytes),
            Lookup::SauceNao => original::saucenao_candidates(&answer.bytes),
        }?;
        if found.is_empty() {
            return Err(format!("{name} does not know the image"));
        }
        let set = self.downloaders.read().expect("downloader lock poisoned");
        let usable: Vec<&String> = found
            .iter()
            .filter(|u| matches!(set.plan(u), Ok(Plan::Parse { class, .. }) if !class.is_gallery()))
            // the site it was sent from is what could not be had already
            .filter(|u| !site.is_some_and(|s| hyrust_net::host_of(u).is_some_and(|h| hyrust_net::domain_matches(s, &h))))
            .collect();
        // A booru before pixiv and fanbox, which are slow and need a route.
        usable
            .iter()
            .find(|u| japan_only_site(u).is_none())
            .or(usable.first())
            .map(|u| u.to_string())
            .ok_or_else(|| format!("{name} knows the image, but only on sites Hyrust has no downloader for"))
    }

    /// Before a pixiv or fanbox download: the connection must come out in
    /// Japan and a FlareSolverr must be set up. When either is missing the
    /// job fails without a request to the site, its subscription is paused
    /// (so it does not fail again every check), and a notice the app shows
    /// as a setup dialog says what is missing. A lookup that fails does
    /// not stop the job: where it exits is then unknown, not wrong.
    async fn japan_preflight(&self, id: u64, params: &ImportJobParams, site: &str, route: Option<&str>) -> Result<()> {
        let exit = match self.fetcher.exit_of(route).await {
            Ok(e) => Some(e),
            Err(e) => {
                self.log(id, LogLevel::Warn, format!("could not find out where this connection comes out ({e}); carrying on")).await;
                None
            }
        };
        let problems = japan_problems(exit.as_ref().map(|e| (e.country.as_str(), e.ip.as_str())), self.fetcher.has_solver());
        if problems.is_empty() {
            if let Some(e) = &exit {
                self.log(id, LogLevel::Info, format!("{site}: exits in {} ({}), FlareSolverr is set", e.country, e.city)).await;
            }
            return Ok(());
        }
        let mut why = format!("{site} was not contacted: {}.", problems.join("; "));
        let lib = Arc::clone(&self.lib);
        let sub = params.subscription;
        let paused = blocking(move || match sub {
            Some(sid) => Ok(Some(lib.modify_subscription(sid, |s| s.paused = true)?.name)),
            None => Ok(None),
        })
        .await?;
        if let Some(name) = &paused {
            why.push_str(&format!(" The subscription \"{name}\" is paused; resume it once this is fixed."));
        }
        self.log(id, LogLevel::Error, why.clone()).await;
        let lib = Arc::clone(&self.lib);
        let (title, body, key) = (format!("{site} needs a connection in Japan and FlareSolverr"), why.clone(), format!("site-setup:{site}"));
        let _ = blocking(move || {
            lib.add_notice(
                hyrust_api_types::NoticeInfo {
                    kind: hyrust_api_types::NoticeKind::Warn,
                    title,
                    body: Some(body),
                    ttl_ms: Some(0),
                    key: Some(key),
                    ..Default::default()
                },
                None,
            )
        })
        .await;
        Err(JobsError::Params(why))
    }

    /// A subscription check that stopped for bandwidth: counted like a
    /// finished one, but the query tries again once the wait is over.
    async fn report_subscription_deferred(&self, params: &ImportJobParams, rec: &JobRecord, wait_secs: u64, note: &str) {
        let (Some(sid), Some(qi)) = (params.subscription, params.query_index) else {
            return;
        };
        let lib = Arc::clone(&self.lib);
        let (id, total) = (rec.id, rec.total);
        let new_files = blocking(move || {
            Ok(lib
                .job_items(id, 0, total as usize)?
                .iter()
                .filter(|(_, it)| it.status == JobItemStatus::Done && it.file_id.is_some())
                .count() as u32)
        })
        .await
        .unwrap_or(0);
        let lib = Arc::clone(&self.lib);
        let note = note.to_string();
        if let Err(e) = blocking(move || lib.subscription_run_deferred(sid, qi, id, new_files, wait_secs, &note)).await {
            tracing::warn!(subscription = sid, error = %e, "could not record deferred subscription run");
        }
    }

    /// A URL item: direct file, post page or gallery page.
    async fn import_url(
        &self,
        job: u64,
        url: &str,
        ctx: &Arc<JobContext>,
        gallery: &mut GalleryProgress,
    ) -> ItemOutcome {
        let plan = {
            let set = self.downloaders.read().expect("downloader lock poisoned");
            match set.plan(url) {
                Ok(Plan::Unknown) | Ok(Plan::File { .. }) => Planned::Direct(set.normalise(url)),
                Ok(Plan::Parse {
                    class,
                    fetch_url,
                    parser,
                }) => Planned::Page {
                    gallery: class.is_gallery(),
                    class_key: class.key.clone(),
                    normalised: set.normalise(url),
                    fetch_url,
                    parser_key: parser.key.clone(),
                    headers: class.header_overrides.clone(),
                },
                Err(e) => return Err(e.to_string().into()),
            }
        };
        match plan {
            Planned::Direct(normalised) => {
                if let Some(f) = self.known_by_url(&normalised, ctx).await? {
                    return Ok((
                        JobItemStatus::Skipped,
                        format!("already in db (url known, file #{})", f.raw()),
                        Some(f),
                    ));
                }
                let post = PostData {
                    file_urls: vec![url.to_string()],
                    source_urls: vec![normalised],
                    ..Default::default()
                };
                self.import_post(job, post, ctx).await
            }
            Planned::Page {
                gallery: is_gallery,
                class_key,
                normalised,
                fetch_url,
                parser_key,
                headers,
            } => {
                if !is_gallery && let Some(f) = self.known_by_url(&normalised, ctx).await? {
                    return Ok((
                        JobItemStatus::Skipped,
                        format!("already in db (url known, file #{})", f.raw()),
                        Some(f),
                    ));
                }
                let fetched = self
                    .fetcher
                    .get_for(ctx.route.as_deref(), &fetch_url, &headers, &ctx.contexts)
                    .await?;
                let text = String::from_utf8_lossy(&fetched.bytes).into_owned();
                let posts = {
                    let set = self.downloaders.read().expect("downloader lock poisoned");
                    let parser = set.parser_by_key(&parser_key).ok_or("parser vanished")?;
                    match set.parse(parser, &fetch_url, &text) {
                        Ok(p) => p,
                        Err(hyrust_downloader::DownloaderError::Veto(name)) => {
                            return Ok((JobItemStatus::Skipped, format!("vetoed: {name}"), None));
                        }
                        Err(e) => return Err(e.to_string().into()),
                    }
                };
                if is_gallery {
                    gallery.pages += 1;
                    let mut datas: Vec<PostData> = posts
                        .iter()
                        .map(PostData::from_post)
                        .filter(|d| !d.file_urls.is_empty())
                        .map(|d| PostData { site: site_name(&normalised), ..d })
                        .collect();
                    // A gallery parser that put every post page into one
                    // post (an HTML parser without a subsidiary) still
                    // yields one item per page, so limits and dedupe apply.
                    {
                        let set = self.downloaders.read().expect("downloader lock poisoned");
                        datas = datas
                            .into_iter()
                            .flat_map(|d| {
                                let pages = d.file_urls.len() > 1
                                    && d.file_urls.iter().all(|u| matches!(set.plan(u), Ok(Plan::Parse { .. })));
                                if pages {
                                    d.file_urls
                                        .iter()
                                        .map(|u| PostData {
                                            file_urls: vec![u.clone()],
                                            ..d.clone()
                                        })
                                        .collect::<Vec<_>>()
                                } else {
                                    vec![d]
                                }
                            })
                            .collect();
                    }
                    let found = datas.len();
                    // Posts the page lists without a file: a site holding
                    // them back from anyone not signed in (e621 does).
                    let withheld = posts.len().saturating_sub(posts.iter().filter(|p| !PostData::from_post(p).file_urls.is_empty()).count());
                    if let Some(seen) = &ctx.seen {
                        datas.retain(|d| {
                            !d.source_urls
                                .iter()
                                .chain(d.file_urls.iter())
                                .any(|u| seen.contains(u))
                        });
                    }
                    let all_seen = found > 0 && datas.is_empty();
                    let caught_up = all_seen && !ctx.behind;
                    let limit = ctx.file_limit as usize;
                    if limit > 0 {
                        datas.truncate(limit.saturating_sub(gallery.queued));
                    }
                    let n = datas.len();
                    gallery.queued += n;
                    let mut sources: Vec<(String, Option<String>)> = datas
                        .iter()
                        .map(|d| {
                            let source = d
                                .source_urls
                                .first()
                                .cloned()
                                .unwrap_or_else(|| d.file_urls[0].clone());
                            (source, serde_json::to_string(d).ok())
                        })
                        .collect();
                    let next = {
                        let set = self.downloaders.read().expect("downloader lock poisoned");
                        set.url_classes
                            .iter()
                            .find(|c| c.key == class_key)
                            .and_then(|c| set.next_gallery_url(c, &fetch_url, &posts))
                    };
                    let at_limit = limit > 0 && gallery.queued >= limit;
                    let more = (n > 0 || all_seen)
                        && !at_limit
                        && !caught_up
                        && gallery.pages < MAX_GALLERY_PAGES
                        && next.is_some();
                    if more && let Some(next) = next {
                        sources.push((next, None));
                    }
                    let lib = Arc::clone(&self.lib);
                    blocking(move || lib.append_job_items(job, &sources)).await?;
                    let note = if caught_up {
                        format!("gallery page: {found} posts, all seen before; caught up")
                    } else if all_seen && more {
                        format!("gallery page: {found} posts, all seen before; reading on to where the last check stopped")
                    } else if n == 0 {
                        "gallery page: no posts".to_string()
                    } else if more {
                        format!("gallery page: {n} posts queued, next page queued")
                    } else {
                        format!("gallery page: {n} posts queued")
                    };
                    let note = if withheld > 0 {
                        format!("{note}; {withheld} more posts are listed without their file: the site holds them back from anyone not signed in (give it your account on the settings page, in the query parameters card)")
                    } else {
                        note
                    };
                    self.log(job, if withheld > 0 { LogLevel::Warn } else { LogLevel::Info }, format!("{url}: {note}"))
                        .await;
                    return Ok((JobItemStatus::Done, note, None));
                }
                let Some(first) = posts.first() else {
                    return Err("the parser found nothing on this page".into());
                };
                // A post parser may point at further pages that belong to
                // this post (pixiv's pages api lists every image of a manga
                // post). Fetch them and fold their contents into the post.
                let mut first = first.clone();
                let subs: Vec<String> = first
                    .urls(&[URL_SUB_GALLERY], true)
                    .into_iter()
                    .take(MAX_SUB_GALLERIES)
                    .collect();
                for sub in subs {
                    let plan = {
                        let set = self.downloaders.read().expect("downloader lock poisoned");
                        match set.plan(&sub) {
                            Ok(Plan::Parse { fetch_url, parser, class }) => {
                                Some((fetch_url, parser.key.clone(), class.header_overrides.clone()))
                            }
                            _ => None,
                        }
                    };
                    let Some((sub_fetch, sub_parser, sub_headers)) = plan else {
                        self.log(job, LogLevel::Warn, format!("{sub}: no url class or parser for this sub page; skipped"))
                            .await;
                        continue;
                    };
                    let fetched = self
                        .fetcher
                        .get_for(ctx.route.as_deref(), &sub_fetch, &sub_headers, &ctx.contexts)
                        .await?;
                    let text = String::from_utf8_lossy(&fetched.bytes).into_owned();
                    let set = self.downloaders.read().expect("downloader lock poisoned");
                    let parser = set.parser_by_key(&sub_parser).ok_or("parser vanished")?;
                    match set.parse(parser, &sub_fetch, &text) {
                        Ok(more) => {
                            for m in more {
                                first.merge(m);
                            }
                        }
                        Err(e) => return Err(format!("{sub}: {e}").into()),
                    }
                }
                let mut data = PostData::from_post(&first);
                data.site = site_name(&normalised);
                if !data.source_urls.contains(&normalised) {
                    data.source_urls.insert(0, normalised);
                }
                self.import_post(job, data, ctx).await
            }
        }
    }

    /// Download a post's file and import it with its parsed metadata. A
    /// post with several files (a manga post) imports its first here and
    /// queues one item per further file with the same metadata, so every
    /// file counts in the job's progress and gets its own note.
    async fn import_post(&self, job: u64, mut post: PostData, ctx: &Arc<JobContext>) -> ItemOutcome {
        let Some(file_url) = post.file_urls.first().cloned() else {
            return Err("no file url (the post may be hidden or deleted)".into());
        };
        if post.file_urls.len() > 1 {
            let rest: Vec<String> = post.file_urls.drain(1..).collect();
            let extra: Vec<(String, Option<String>)> = rest
                .iter()
                .map(|u| {
                    let mut p = post.clone();
                    p.file_urls = vec![u.clone()];
                    p.shared_source = true;
                    (u.clone(), serde_json::to_string(&p).ok())
                })
                .collect();
            let n = extra.len();
            let lib = Arc::clone(&self.lib);
            blocking(move || lib.append_job_items(job, &extra)).await?;
            self.log(job, LogLevel::Info, format!("{file_url}: post has {} files; {n} more queued", n + 1))
                .await;
        }
        // Dedupe by any known url, then by md5, before downloading. A file
        // split off a multi-file post shares its source urls with its
        // siblings, so only its own url counts.
        let mut candidates: Vec<String> = if post.shared_source {
            Vec::new()
        } else {
            post.source_urls.clone()
        };
        candidates.push(file_url.clone());
        for u in &candidates {
            if let Some(f) = self.known_by_url(u, ctx).await? {
                self.attach(f, &post, ctx).await?;
                return Ok((
                    JobItemStatus::Skipped,
                    format!("already in db (url known, file #{})", f.raw()),
                    Some(f),
                ));
            }
        }
        if let Some(md5) = post
            .md5
            .as_deref()
            .and_then(|h| h.parse::<hyrust_core::Md5>().ok())
        {
            let lib = Arc::clone(&self.lib);
            let again = ctx.again;
            if let Some(f) = blocking(move || Ok(match lib.file_by_md5(&md5)? {
                Some(f) if again && lib.is_deleted_for_good(f)? => None,
                f => f,
            }))
            .await?
            {
                self.attach(f, &post, ctx).await?;
                return Ok((
                    JobItemStatus::Skipped,
                    format!("already in db (md5 known, file #{})", f.raw()),
                    Some(f),
                ));
            }
        }
        // The file's own url class may ask for headers (pximg wants a Referer).
        let mut headers: Vec<(String, String)> = {
            let set = self.downloaders.read().expect("downloader lock poisoned");
            set.url_class_for(&file_url)
                .map(|c| c.header_overrides.clone())
                .unwrap_or_default()
        };
        if let Some(page) = &post.referer
            && !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("referer"))
        {
            headers.push(("Referer".into(), page.clone()));
        }
        let fetched = self
            .fetcher
            .get_for(ctx.route.as_deref(), &file_url, &headers, &ctx.contexts)
            .await?;
        if fetched
            .content_type
            .as_deref()
            .is_some_and(|ct| ct.starts_with("text/html"))
        {
            return Err("server returned a web page instead of a file".into());
        }
        let lib = Arc::clone(&self.lib);
        let opts = ctx.opts.clone();
        let bytes = fetched.bytes;
        let result = blocking(move || lib.import_bytes(bytes, None, &opts)).await?;
        let id = FileId::new(result.id);
        let mut urls = post.source_urls.clone();
        urls.push(file_url.clone());
        if fetched.final_url != file_url {
            urls.push(fetched.final_url);
        }
        self.attach(
            id,
            &PostData {
                source_urls: urls,
                ..post
            },
            ctx,
        )
        .await?;
        Ok(classify(result))
    }

    /// Record urls, parsed tags and notes on a file.
    async fn attach(
        &self,
        file: FileId,
        post: &PostData,
        ctx: &Arc<JobContext>,
    ) -> std::result::Result<(), Boxed> {
        let lib = Arc::clone(&self.lib);
        let post = post.clone();
        let service = ctx.parsed_tag_service;
        // The site the post was read from, as a tag of its own.
        let source = post.site.as_ref().filter(|_| ctx.source_tags).map(|s| format!("source:{s}"));
        blocking(move || {
            let mut urls: Vec<String> = post.source_urls.clone();
            urls.extend(post.file_urls.iter().cloned());
            urls.sort();
            urls.dedup();
            lib.add_file_urls(file, &urls)?;
            if !post.tags.is_empty() || source.is_some() {
                let tags: Vec<hyrust_core::Tag> = post
                    .tags
                    .iter()
                    .chain(source.iter())
                    .filter_map(|t| hyrust_core::Tag::parse(t).ok())
                    .collect();
                lib.edit_tags(
                    file,
                    service,
                    &hyrust_library::TagEdit {
                        add: tags,
                        remove: Vec::new(),
                    },
                )?;
            }
            lib.add_notes(file, &post.notes)?;
            Ok(())
        })
        .await?;
        Ok(())
    }

    async fn known_by_url(&self, url: &str, ctx: &JobContext) -> std::result::Result<Option<FileId>, Boxed> {
        let lib = Arc::clone(&self.lib);
        let (u, again) = (url.to_string(), ctx.again);
        Ok(blocking(move || known_under(&lib, &u, again)).await?)
    }

    async fn import_path(&self, path: &str, ctx: &Arc<JobContext>) -> ItemOutcome {
        let lib = Arc::clone(&self.lib);
        let opts = ctx.opts.clone();
        let p = PathBuf::from(path);
        match blocking(move || lib.import_path(&p, &opts)).await {
            Ok(result) => Ok(classify(result)),
            // not a failure: a folder of pictures has other files in it too
            Err(JobsError::Library(LibraryError::NotMedia(why))) => Ok((JobItemStatus::Skipped, why, None)),
            Err(e) => Err(e.into()),
        }
    }

    /// Download a lost file again. Its urls are tried in turn, a file's own
    /// address before a post page (whose parser names the file); the first
    /// download whose SHA-256 is the file's own is written back. A site
    /// that now serves other bytes under the url is passed over, so the
    /// library never gains a near copy in place of the file it had.
    async fn recover_file(&self, source: &str, ctx: &Arc<JobContext>) -> ItemOutcome {
        // `again:` a file deleted for good, put back in my files as well
        let (again, id) = match source.split_once(':') {
            Some((kind @ ("file" | "again"), n)) => (kind == "again", n.parse::<u32>().ok().map(FileId::new)),
            _ => (false, None),
        };
        let id = id.ok_or("not a file to recover")?;
        let lib = Arc::clone(&self.lib);
        let Some((hash, mime, there, urls)) = blocking(move || lib.recover_target(id)).await? else {
            return Ok((JobItemStatus::Skipped, "no longer in the library".into(), None));
        };
        if there {
            let lib = Arc::clone(&self.lib);
            if again && blocking(move || lib.bring_back(id)).await? {
                return Ok((JobItemStatus::Done, "restored".into(), Some(id)));
            }
            return Ok((JobItemStatus::Skipped, "the file is there".into(), Some(id)));
        }
        if urls.is_empty() {
            return Err("no url is recorded for this file".into());
        }
        // Each url as the addresses to download, a file's own first.
        enum Try {
            File(String),
            Page { fetch_url: String, parser_key: String, headers: Vec<(String, String)> },
        }
        let mut tries: Vec<Try> = Vec::new();
        {
            let set = self.downloaders.read().expect("downloader lock poisoned");
            for u in &urls {
                match set.plan(u) {
                    Ok(Plan::Parse { class, fetch_url, parser }) if !class.is_gallery() => tries.push(Try::Page {
                        fetch_url,
                        parser_key: parser.key.clone(),
                        headers: class.header_overrides.clone(),
                    }),
                    Ok(Plan::Parse { .. }) | Err(_) => {}
                    Ok(_) => tries.insert(0, Try::File(u.clone())),
                }
            }
        }
        let mut tried = 0usize;
        let mut last_error: Option<String> = None;
        for t in tries {
            let file_urls: Vec<String> = match t {
                Try::File(u) => vec![u],
                Try::Page { fetch_url, parser_key, headers } => {
                    let fetched = match self.fetcher.get_for(ctx.route.as_deref(), &fetch_url, &headers, &ctx.contexts).await {
                        Ok(f) => f,
                        Err(e) if matches!(e, hyrust_net::NetError::Bandwidth { .. }) => return Err(Box::new(e)),
                        Err(e) => {
                            last_error = Some(e.to_string());
                            continue;
                        }
                    };
                    let text = String::from_utf8_lossy(&fetched.bytes).into_owned();
                    let set = self.downloaders.read().expect("downloader lock poisoned");
                    match set.parser_by_key(&parser_key).map(|p| set.parse(p, &fetch_url, &text)) {
                        Some(Ok(posts)) => posts.iter().flat_map(|p| PostData::from_post(p).file_urls).collect(),
                        _ => Vec::new(),
                    }
                }
            };
            for file_url in file_urls {
                let headers: Vec<(String, String)> = {
                    let set = self.downloaders.read().expect("downloader lock poisoned");
                    set.url_class_for(&file_url).map(|c| c.header_overrides.clone()).unwrap_or_default()
                };
                tried += 1;
                let fetched = match self.fetcher.get_for(ctx.route.as_deref(), &file_url, &headers, &ctx.contexts).await {
                    Ok(f) => f,
                    Err(e) if matches!(e, hyrust_net::NetError::Bandwidth { .. }) => return Err(Box::new(e)),
                    Err(e) => {
                        last_error = Some(e.to_string());
                        continue;
                    }
                };
                let lib = Arc::clone(&self.lib);
                let bytes = fetched.bytes;
                if blocking(move || Ok(lib.put_back(&hash, mime, &bytes)? && (!again || lib.bring_back(id)?))).await? {
                    return Ok((JobItemStatus::Done, if again { "downloaded again" } else { "recovered" }.into(), Some(id)));
                }
            }
        }
        Err(match last_error {
            Some(e) if tried <= 1 => e,
            _ => format!("none of its {} urls serves this file any more", urls.len()),
        }
        .into())
    }

    async fn log(&self, id: u64, level: LogLevel, text: String) {
        let lib = Arc::clone(&self.lib);
        if let Err(e) = blocking(move || lib.log_job(id, level, text)).await {
            tracing::warn!(job = id, error = %e, "could not write job log");
        }
    }
}

struct JobContext {
    /// Tag each download with the site it came from (`source:e621`).
    source_tags: bool,
    opts: ImportOptions,
    /// Files deleted for good are downloaded and imported again. Not in a
    /// subscription's job, whatever its import options say.
    again: bool,
    parsed_tag_service: ServiceId,
    file_limit: u32,
    subscription: Option<u64>,
    /// Bandwidth contexts every request counts against besides the global
    /// and domain ones: a subscription's daily budget.
    contexts: Vec<String>,
    /// Network route every request of the job leaves through (None: by domain).
    route: Option<String>,
    /// Post urls a subscription has already handled; a page made only of
    /// these ends the walk.
    seen: Option<HashSet<String>>,
    /// The subscription's last check stopped for bandwidth with posts left:
    /// a page of seen posts is then not the end, and the walk reads on to
    /// where it stopped.
    behind: bool,
}

#[derive(Default)]
struct GalleryProgress {
    pages: u32,
    queued: usize,
}

enum Planned {
    Direct(String),
    Page {
        gallery: bool,
        class_key: String,
        normalised: String,
        fetch_url: String,
        parser_key: String,
        /// Headers the url class asks for (a Referer, say).
        headers: Vec<(String, String)>,
    },
}

/// The file a url is known under, if that is reason not to download it.
/// With `again`, a url one of whose files was deleted for good is not
/// known: the download itself then says which file it is.
fn known_under(lib: &Library, url: &str, again: bool) -> hyrust_library::Result<Option<FileId>> {
    let files = lib.files_with_url(url)?;
    if again {
        for f in &files {
            if lib.is_deleted_for_good(*f)? {
                return Ok(None);
            }
        }
    }
    Ok(files.first().copied())
}

fn classify(r: hyrust_api_types::ImportResult) -> (JobItemStatus, String, Option<FileId>) {
    use hyrust_api_types::ImportStatus as S;
    let id = FileId::new(r.id);
    match r.status {
        S::Added => (JobItemStatus::Done, "added".into(), Some(id)),
        S::Restored => (JobItemStatus::Done, "restored".into(), Some(id)),
        S::AlreadyPresent => (JobItemStatus::Skipped, "already in db".into(), Some(id)),
        S::SkippedDeleted => (
            JobItemStatus::Skipped,
            "previously deleted".into(),
            Some(id),
        ),
    }
}

async fn blocking<T, F>(f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> hyrust_library::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| JobsError::Join(e.to_string()))?
        .map_err(JobsError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_post_on_x_names_its_creator_in_its_address() {
        assert_eq!(creator_of("https://x.com/Some_One/status/123/photo/1").as_deref(), Some("creator:some_one"));
        assert_eq!(creator_of("https://mobile.twitter.com/jack/status/20?s=20").as_deref(), Some("creator:jack"));
        for url in ["https://x.com/i/status/123", "https://x.com/home", "https://x.com/jack", "https://x.com/jack/status/abc", "https://pbs.twimg.com/media/Abc?format=jpg", "https://example.com/jack/status/20"] {
            assert_eq!(creator_of(url), None, "{url}");
        }
    }
    use axum::{Router, routing::get};
    use hyrust_net::NetConfig;

    fn png(seed: u8) -> Vec<u8> {
        let mut img = image::RgbImage::new(8, 8);
        img.put_pixel(1, 1, image::Rgb([seed, 255, 0]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{addr}")
    }

    async fn wait_final(lib: &Arc<Library>, id: u64) -> JobRecord {
        for _ in 0..400 {
            let l = Arc::clone(lib);
            let j = blocking(move || l.job(id)).await.unwrap();
            if j.state.is_final() {
                return j;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("job {id} did not finish");
    }

    fn fetcher() -> Arc<Fetcher> {
        Arc::new(
            Fetcher::new(NetConfig {
                per_domain_min_delay_ms: 0,
                retries: 0,
                ..Default::default()
            })
            .unwrap(),
        )
    }

    /// A fake booru speaking the e621 API shape: two pages of posts.
    async fn fake_booru() -> String {
        serve(
            Router::new()
                .route(
                    "/posts.json",
                    get(
                        |q: axum::extract::Query<HashMap<String, String>>| async move {
                            let page: u32 = q.get("page").and_then(|p| p.parse().ok()).unwrap_or(1);
                            let host = q.get("host").cloned().unwrap_or_default();
                            let posts: Vec<serde_json::Value> = match page {
                                1 => (1..=2).map(|i| post_json(&host, i)).collect(),
                                2 => vec![post_json(&host, 3)],
                                _ => Vec::new(),
                            };
                            axum::Json(posts)
                        },
                    ),
                )
                .route(
                    "/posts/{file}",
                    get(
                        |axum::extract::Path(file): axum::extract::Path<String>,
                         q: axum::extract::Query<HashMap<String, String>>| async move {
                            let n: u32 = file.trim_end_matches(".json").parse().unwrap();
                            axum::Json(post_json(
                                q.get("host").cloned().unwrap_or_default().as_str(),
                                n,
                            ))
                        },
                    ),
                )
                .route(
                    "/data/{name}",
                    get(
                        |axum::extract::Path(name): axum::extract::Path<String>| async move {
                            let seed: u8 = name.trim_end_matches(".png").parse().unwrap();
                            ([("content-type", "image/png")], png(seed))
                        },
                    ),
                ),
        )
        .await
    }

    #[tokio::test]
    async fn a_browser_send_uses_a_downloader_when_there_is_one_and_the_image_urls_otherwise() {
        use hyrust_api_types::WebSendBody;
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = fake_booru().await;
        let host = base.trim_start_matches("http://").to_string();
        let runner = Runner::with_downloaders(Arc::clone(&lib), fetcher(), 1, local_set(&host));
        let _loop = runner.start();
        let p = ImportJobParams { tags: vec!["from the browser".into()], ..Default::default() };

        // A page no downloader knows: its images, each with the page as source.
        let page = "https://social.example/status/1".to_string();
        let send = WebSendBody {
            page: Some(page.clone()),
            images: vec![format!("{base}/data/7.png"), format!("{base}/data/8.png"), format!("{base}/data/7.png"), "blob:nothing".into()],
            whole_page: true,
            title: Some("  a post with two pictures ".into()),
            ..Default::default()
        };
        let (job, mode, known) = runner.create_web(&send, &p).await.unwrap();
        assert_eq!((mode, job.total, job.name.as_str(), known), ("images", 2, "a post with two pictures", 0));
        let done = wait_final(&lib, job.id).await;
        assert_eq!((done.state, done.files), (JobState::Done, 2), "{done:?}");
        let found = lib.search_bitmap(&[format!("system:job={}", job.id)], None, None).unwrap();
        assert_eq!(found.len(), 2, "the second image is not taken for the first because they share a page");
        for id in found.iter() {
            let urls = lib.store.read().unwrap().file_urls(FileId::new(id)).unwrap();
            assert!(urls.contains(&page), "{urls:?}");
        }
        // Sent again: both known by their own urls.
        let (again, _, known) = runner.create_web(&send, &p).await.unwrap();
        assert_eq!(known, 2, "known at once, before anything is downloaded");
        let again = wait_final(&lib, again.id).await;
        assert_eq!((again.files, again.skipped), (0, 2), "{again:?}");

        // One image inside a link to a post a downloader knows: the post.
        let one = WebSendBody {
            page: Some("https://fake.test/posts?tags=painter".into()),
            link: Some("https://fake.test/posts/1".into()),
            images: vec![format!("{base}/data/9.png")],
            ..Default::default()
        };
        let (job, mode, _) = runner.create_web(&one, &p).await.unwrap();
        assert_eq!(mode, "post");
        assert_eq!(lib.job_item(job.id, 0).unwrap().unwrap().source, "https://fake.test/posts/1");
        // One image on a listing, in no link: only that image, never the listing.
        let (_, mode, _) = runner.create_web(&WebSendBody { link: None, ..one.clone() }, &p).await.unwrap();
        assert_eq!(mode, "images");
        // The listing itself, sent whole: the downloader walks it.
        let (_, mode, _) = runner.create_web(&WebSendBody { link: None, images: Vec::new(), whole_page: true, ..one }, &p).await.unwrap();
        assert_eq!(mode, "gallery");
        // A post its downloader cannot get (this one's file answers an
        // error): the image the browser showed is taken, with the post
        // page as its source.
        let hidden = WebSendBody {
            page: Some("https://fake.test/posts/999".into()),
            images: vec![format!("{base}/data/21.png")],
            title: Some("a post only a signed-in browser sees".into()),
            ..Default::default()
        };
        let (job, mode, _) = runner.create_web(&hidden, &p).await.unwrap();
        assert_eq!(mode, "post");
        let done = wait_final(&lib, job.id).await;
        assert_eq!((done.state, done.total, done.files, done.failed), (JobState::Done, 2, 1, 0), "{done:?}");
        assert!(lib.job_item(job.id, 0).unwrap().unwrap().note.ends_with(SEEN_INSTEAD));
        let taken = FileId::new(lib.job_item(job.id, 1).unwrap().unwrap().file_id.unwrap());
        let urls = lib.store.read().unwrap().file_urls(taken).unwrap();
        assert!(urls.contains(&"https://fake.test/posts/999".to_string()), "{urls:?}");

        // Nothing a download could start from.
        let none = WebSendBody { page: Some(page), whole_page: true, ..Default::default() };
        assert!(runner.create_web(&none, &p).await.unwrap_err().to_string().contains("no images were found"));
    }

    #[tokio::test]
    async fn e621s_own_image_search_is_asked_first_and_needs_no_key() {
        use hyrust_api_types::WebSendBody;
        use std::sync::atomic::AtomicU32;
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = fake_booru().await;
        let host = base.trim_start_matches("http://").to_string();
        // e621 knows picture 61 as its post 2 (and as a deleted post, more
        // alike still), and will not read picture 62's site.
        static ASKED: AtomicU32 = AtomicU32::new(0);
        let e621 = serve(Router::new().route(
            "/iqdb_queries.json",
            get(|q: axum::extract::Query<HashMap<String, String>>| async move {
                ASKED.fetch_add(1, Ordering::SeqCst);
                let image = q.get("url").cloned().unwrap_or_default();
                if image.ends_with("/data/61.png") {
                    let found = serde_json::json!([
                        { "post_id": 3, "score": 99.0, "post": { "id": 3, "flags": { "deleted": true } } },
                        { "post_id": 2, "score": 93.0, "post": { "id": 2, "flags": { "deleted": false } } },
                    ]);
                    (axum::http::StatusCode::OK, axum::Json(found))
                } else {
                    let refused = serde_json::json!({ "success": false, "message": "Not allowed to request content from this URL", "code": null });
                    (axum::http::StatusCode::BAD_REQUEST, axum::Json(refused))
                }
            }),
        ))
        .await;
        let fetcher = Arc::new(
            Fetcher::new(NetConfig { per_domain_min_delay_ms: 0, retries: 0, e621_iqdb_url: format!("{e621}/iqdb_queries.json"), ..Default::default() })
                .unwrap(),
        );
        let runner = Runner::with_downloaders(Arc::clone(&lib), fetcher, 1, local_set_for("e621.net", &host));
        let _loop = runner.start();
        let p = ImportJobParams::default();
        let send = |n: u32| WebSendBody {
            page: Some(format!("https://social.example/status/{n}")),
            images: vec![format!("{base}/data/{n}.png")],
            find_original: true,
            ..Default::default()
        };
        let note = |job: u64| lib.job_item(job, 0).unwrap().unwrap().note;

        let (job, _, _) = runner.create_web(&send(61), &p).await.unwrap();
        assert_eq!(wait_final(&lib, job.id).await.files, 1);
        assert!(note(job.id).ends_with(&format!("{FOUND_BY} e621: https://e621.net/posts/2")), "{}", note(job.id));
        assert_eq!(lib.search_bitmap(&["hat".to_string()], None, None).unwrap().len(), 1);

        let (job, _, _) = runner.create_web(&send(62), &p).await.unwrap();
        assert_eq!(wait_final(&lib, job.id).await.files, 1);
        assert!(note(job.id).contains(&format!("{NO_ORIGINAL} e621 could not fetch the image itself")), "{}", note(job.id));
        assert_eq!(lib.search_bitmap(&["source:social".to_string()], None, None).unwrap().len(), 1);
        assert_eq!(ASKED.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn every_lookup_with_a_key_is_asked_in_turn_and_none_without() {
        use hyrust_api_types::{DomainHeader, DomainParam, NetworkSettings, WebSendBody};
        use std::sync::atomic::AtomicU32;
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = fake_booru().await;
        let host = base.trim_start_matches("http://").to_string();
        // FuzzySearch knows picture 51 as e621 post 2 and picture 52 only
        // on a site with no downloader; SauceNAO knows 52 as e621 post 3.
        static FUZZY: AtomicU32 = AtomicU32::new(0);
        static SAUCE: AtomicU32 = AtomicU32::new(0);
        let services = serve(
            Router::new()
                .route(
                    "/v1/url",
                    get(|headers: axum::http::HeaderMap, q: axum::extract::Query<HashMap<String, String>>| async move {
                        FUZZY.fetch_add(1, Ordering::SeqCst);
                        if headers.get("x-api-key").and_then(|v| v.to_str().ok()) != Some("fz") {
                            return (axum::http::StatusCode::UNAUTHORIZED, axum::Json(serde_json::json!(null)));
                        }
                        let image = q.get("url").cloned().unwrap_or_default();
                        let found = if image.ends_with("/data/51.png") {
                            serde_json::json!([{ "site": "e621", "site_id": 2, "site_id_str": "2", "distance": 1 }])
                        } else if image.ends_with("/data/52.png") {
                            serde_json::json!([{ "site": "FurAffinity", "site_id": 8, "site_id_str": "8", "distance": 0 }])
                        } else {
                            serde_json::json!([])
                        };
                        (axum::http::StatusCode::OK, axum::Json(found))
                    }),
                )
                .route(
                    "/search.php",
                    get(|q: axum::extract::Query<HashMap<String, String>>| async move {
                        SAUCE.fetch_add(1, Ordering::SeqCst);
                        let image = q.get("url").cloned().unwrap_or_default();
                        axum::Json(if image.ends_with("/data/52.png") {
                            serde_json::json!({ "header": { "status": 0 }, "results": [{ "header": { "similarity": "91" }, "data": { "e621_id": 3 } }] })
                        } else {
                            serde_json::json!({ "header": { "status": 0 }, "results": [] })
                        })
                    }),
                ),
        )
        .await;
        let fetcher = Arc::new(
            Fetcher::new(NetConfig {
                per_domain_min_delay_ms: 0,
                retries: 0,
                saucenao_url: format!("{services}/search.php"),
                fuzzysearch_url: format!("{services}/v1/url"),
                e621_iqdb_url: String::new(),
                ..Default::default()
            })
            .unwrap(),
        );
        let runner = Runner::with_downloaders(Arc::clone(&lib), Arc::clone(&fetcher), 1, local_set_for("e621.net", &host));
        let _loop = runner.start();
        let p = ImportJobParams::default();
        let send = |n: u32| WebSendBody {
            page: Some(format!("https://social.example/status/{n}")),
            images: vec![format!("{base}/data/{n}.png")],
            find_original: true,
            ..Default::default()
        };
        let note = |job: u64| lib.job_item(job, 0).unwrap().unwrap().note;
        let asked = || (FUZZY.load(Ordering::SeqCst), SAUCE.load(Ordering::SeqCst));

        // No key at all: nothing is asked, and the note says what to set up.
        let (job, _, _) = runner.create_web(&send(50), &p).await.unwrap();
        assert_eq!(wait_final(&lib, job.id).await.files, 1);
        assert!(note(job.id).contains(&format!("{NO_ORIGINAL} no image lookup is on")), "{}", note(job.id));
        assert_eq!(asked(), (0, 0));

        let settings = NetworkSettings {
            headers: vec![DomainHeader { domain: "127.0.0.1".into(), name: "x-api-key".into(), value: "fz".into() }],
            params: vec![DomainParam { domain: "127.0.0.1".into(), name: "api_key".into(), value: "k".into() }],
            ..Default::default()
        };
        fetcher.apply(&settings, &[]).unwrap();

        // FuzzySearch finds it: SauceNAO is not asked.
        let (job, _, _) = runner.create_web(&send(51), &p).await.unwrap();
        assert_eq!(wait_final(&lib, job.id).await.files, 1);
        assert!(note(job.id).ends_with(&format!("{FOUND_BY} FuzzySearch: https://e621.net/posts/2")), "{}", note(job.id));
        assert_eq!(asked(), (1, 0));

        // FuzzySearch's only match cannot be downloaded: SauceNAO's is taken.
        let (job, _, _) = runner.create_web(&send(52), &p).await.unwrap();
        assert_eq!(wait_final(&lib, job.id).await.files, 1);
        assert!(note(job.id).ends_with(&format!("{FOUND_BY} SauceNAO: https://e621.net/posts/3")), "{}", note(job.id));
        assert_eq!(asked(), (2, 1));

        // Neither knows it: both reasons are told, and the image is tagged.
        let (job, _, _) = runner.create_web(&send(53), &p).await.unwrap();
        assert_eq!(wait_final(&lib, job.id).await.files, 1);
        assert!(
            note(job.id).ends_with(&format!("{NO_ORIGINAL} FuzzySearch does not know the image; SauceNAO does not know the image")),
            "{}",
            note(job.id)
        );
        assert_eq!(lib.search_bitmap(&["source:social".to_string()], None, None).unwrap().len(), 2);
        assert_eq!(asked(), (3, 2));
    }

    /// Which of the addresses `original::candidates` builds the built-in
    /// downloaders take as a post. Printed, not asserted: a user's own
    /// downloaders add to these.
    #[test]
    fn the_built_in_downloaders_take_the_post_addresses_saucenao_leads_to() {
        let set = hyrust_downloader::builtin::builtin();
        let post = |u: &str| matches!(set.plan(u), Ok(Plan::Parse { class, .. }) if !class.is_gallery());
        for u in [
            "https://e621.net/posts/1234",
            "https://danbooru.donmai.us/posts/5",
            "https://gelbooru.com/index.php?page=post&s=view&id=7",
            "https://www.pixiv.net/artworks/77",
            "https://e621.net/post/show/1234",
        ] {
            println!("{} {u}", if post(u) { "post " } else { "-    " });
        }
        assert!(post("https://e621.net/posts/1234"));
    }

    #[tokio::test]
    async fn a_browser_send_takes_the_original_saucenao_finds_or_tags_where_it_came_from() {
        use hyrust_api_types::WebSendBody;
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = fake_booru().await;
        let host = base.trim_start_matches("http://").to_string();
        // SauceNAO: knows picture 31 as post 2 of the booru (and, better
        // still, on the site it was sent from and on one with no
        // downloader), does not know 32, and refuses 33.
        use std::sync::atomic::AtomicU32;
        static ASKED: AtomicU32 = AtomicU32::new(0);
        let sauce = serve(Router::new().route(
            "/search.php",
            get(|q: axum::extract::Query<HashMap<String, String>>| async move {
                ASKED.fetch_add(1, Ordering::SeqCst);
                assert_eq!(q.get("output_type").map(String::as_str), Some("2"));
                let image = q.get("url").cloned().unwrap_or_default();
                axum::Json(if image.ends_with("/data/31.png") {
                    serde_json::json!({ "header": { "status": 0, "minimum_similarity": 55 }, "results": [
                        { "header": { "similarity": "97.0" }, "data": { "ext_urls": ["https://social.example/status/9", "https://nowhere.example/art/9"] } },
                        { "header": { "similarity": "94.5" }, "data": { "ext_urls": ["https://fake.test/posts/2"] } },
                        { "header": { "similarity": "40.1" }, "data": { "ext_urls": ["https://fake.test/posts/3"] } },
                    ]})
                } else if image.ends_with("/data/32.png") {
                    serde_json::json!({ "header": { "status": 0 }, "results": [
                        { "header": { "similarity": "38.0" }, "data": { "ext_urls": ["https://fake.test/posts/3"] } },
                    ]})
                } else {
                    serde_json::json!({ "header": { "status": -1, "message": "The anonymous account type does not permit API usage." } })
                })
            }),
        ))
        .await;
        let fetcher = Arc::new(
            Fetcher::new(NetConfig {
                per_domain_min_delay_ms: 0,
                retries: 0,
                saucenao_url: format!("{sauce}/search.php"),
                e621_iqdb_url: String::new(),
                ..Default::default()
            })
            .unwrap(),
        );
        // Its key is in the settings, so it is asked; FuzzySearch's is not.
        let key = hyrust_api_types::DomainParam { domain: "127.0.0.1".into(), name: "api_key".into(), value: "k".into() };
        fetcher.apply(&hyrust_api_types::NetworkSettings { params: vec![key], ..Default::default() }, &[]).unwrap();
        let runner = Runner::with_downloaders(Arc::clone(&lib), fetcher, 1, local_set(&host));
        let _loop = runner.start();
        let p = ImportJobParams::default();
        let send = |n: u32| WebSendBody {
            page: Some(format!("https://www.social.example/status/{n}")),
            images: vec![format!("{base}/data/{n}.png")],
            find_original: true,
            ..Default::default()
        };
        let tagged = |tag: &str| lib.search_bitmap(&[tag.to_string()], None, None).unwrap();

        // Found: the booru's post is taken, with its tags, not the repost.
        let (job, mode, _) = runner.create_web(&send(31), &p).await.unwrap();
        assert_eq!(mode, "images");
        let done = wait_final(&lib, job.id).await;
        assert_eq!((done.state, done.total, done.files), (JobState::Done, 1, 1), "{done:?}");
        let item = lib.job_item(job.id, 0).unwrap().unwrap();
        assert!(item.note.ends_with(&format!("{FOUND_BY} SauceNAO: https://fake.test/posts/2")), "{}", item.note);
        let file = FileId::new(item.file_id.unwrap());
        assert!(tagged("hat").contains(file.raw()) && tagged("creator:painter").contains(file.raw()));
        let urls = lib.store.read().unwrap().file_urls(file).unwrap();
        assert!(urls.iter().any(|u| u.ends_with("/data/2.png")) && !urls.iter().any(|u| u.ends_with("/data/31.png")), "{urls:?}");
        assert!(tagged("source:social").is_empty());
        let after: ImportJobParams = serde_json::from_str(&done.params).unwrap();
        assert_eq!((after.find_original, after.tags.len()), (None, 0));

        // Not found, and refused: what was sent is taken, and says where from.
        for n in [32, 33] {
            let (job, _, _) = runner.create_web(&send(n), &p).await.unwrap();
            let done = wait_final(&lib, job.id).await;
            assert_eq!((done.state, done.total, done.files), (JobState::Done, 1, 1), "{done:?}");
            let file = lib.job_item(job.id, 0).unwrap().unwrap().file_id.unwrap();
            assert!(tagged("source:social").contains(file), "picture {n}");
            let note = lib.job_item(job.id, 0).unwrap().unwrap().note;
            assert!(note.contains(NO_ORIGINAL), "{note}");
            assert!(note.ends_with(if n == 32 { "SauceNAO does not know the image" } else { "(saucenao.com, api_key)" }), "{note}");
            assert!(!tagged("hat").contains(file));
            let urls = lib.store.read().unwrap().file_urls(FileId::new(file)).unwrap();
            assert!(urls.iter().any(|u| u.ends_with(&format!("/data/{n}.png"))), "{urls:?}");
            let after: ImportJobParams = serde_json::from_str(&done.params).unwrap();
            assert_eq!((after.find_original, after.tags), (None, vec!["source:social".to_string()]));
        }
        assert_eq!(ASKED.load(Ordering::SeqCst), 3);

        // Sent again, or sent whole, or not asked for: SauceNAO is left alone.
        let (job, _, known) = runner.create_web(&send(32), &p).await.unwrap();
        assert_eq!(known, 1);
        wait_final(&lib, job.id).await;
        let (job, _, _) = runner.create_web(&WebSendBody { whole_page: true, ..send(34) }, &p).await.unwrap();
        wait_final(&lib, job.id).await;
        let (job, _, _) = runner.create_web(&WebSendBody { find_original: false, ..send(35) }, &p).await.unwrap();
        wait_final(&lib, job.id).await;
        assert_eq!(ASKED.load(Ordering::SeqCst), 3);
        // Whatever is taken as it was sent says where it was seen.
        assert_eq!(tagged("source:social").len(), 4);
    }

    #[tokio::test]
    async fn downloads_import_and_dedupe_by_url() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = serve(
            Router::new()
                .route(
                    "/a.png",
                    get(|| async { ([("content-type", "image/png")], png(1)) }),
                )
                .route(
                    "/page",
                    get(|| async { ([("content-type", "text/html")], "<html></html>") }),
                )
                .route(
                    "/missing",
                    get(|| async { axum::http::StatusCode::NOT_FOUND }),
                ),
        )
        .await;
        let runner = Runner::new(Arc::clone(&lib), fetcher(), 2);
        let _loop = runner.start();
        let params = ImportJobParams {
            tags: vec!["creator:test".into()],
            ..Default::default()
        };
        let job = runner
            .create(
                JobKind::ImportUrls,
                "t",
                &params,
                vec![
                    format!("{base}/a.png"),
                    format!("{base}/a.png"),
                    format!("{base}/page"),
                    format!("{base}/missing"),
                ],
            )
            .await
            .unwrap();
        let done = wait_final(&lib, job.id).await;
        assert_eq!(done.state, JobState::Done, "{done:?}");
        // The daemon kept a notice about it, naming the job.
        let notices = lib.notices().unwrap();
        let n = notices.iter().find(|n| n.job == Some(job.id)).expect("a notice for the job");
        assert!(n.title.contains("<tag>t</tag> download") && n.title.contains("completed"), "{}", n.title);
        assert!(n.body.as_deref().unwrap_or("").contains("new"), "{:?}", n.body);
        assert_eq!((done.done, done.skipped, done.failed), (1, 1, 2));
        let items = lib.job_items(job.id, 0, 10).unwrap();
        assert_eq!(items[0].1.status, JobItemStatus::Done);
        assert_eq!(items[1].1.status, JobItemStatus::Skipped);
        assert!(items[1].1.note.contains("url known"));
        assert_eq!(items[2].1.status, JobItemStatus::Failed);
        assert!(items[2].1.note.contains("web page"), "{}", items[2].1.note);
        assert_eq!(items[3].1.status, JobItemStatus::Failed);
        let file = FileId::new(items[0].1.file_id.unwrap());
        let detail = lib.detail(file).unwrap().unwrap();
        assert_eq!(detail.urls, vec![format!("{base}/a.png")]);
        assert_eq!(detail.tags[0].tags, vec!["creator:test".to_string()]);
    }

    /// Two downloads queued together take turns, whole: every file of the
    /// first before any of the second, though two jobs may run at once (an
    /// import from disk still runs beside them).
    #[tokio::test]
    async fn files_deleted_for_good_come_back_only_when_let_in() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = fake_booru().await;
        let runner = Runner::with_downloaders(Arc::clone(&lib), fetcher(), 1, local_set(base.trim_start_matches("http://")));
        let _loop = runner.start();
        let none = ImportJobParams::default();
        let urls = vec![format!("{base}/data/7.png"), format!("{base}/data/8.png")];
        let run = async |params: &ImportJobParams| {
            let job = runner.create(JobKind::ImportUrls, "urls", params, urls.clone()).await.unwrap();
            let done = wait_final(&lib, job.id).await;
            assert_eq!(done.state, JobState::Done, "{done:?}");
            let items = lib.job_items(job.id, 0, 10).unwrap();
            items.into_iter().map(|(_, i)| i.status).collect::<Vec<_>>()
        };
        use JobItemStatus::{Done, Skipped};
        assert_eq!(run(&none).await, [Done, Done]);
        let ids = lib.search_bitmap(&[], None, None).unwrap().iter().map(FileId::new).collect::<Vec<_>>();
        let gone = ids[0];
        lib.trash(&[gone], None).unwrap();
        lib.purge(&[gone]).unwrap();

        // off: the one deleted stays out. On: it alone is downloaded again.
        assert_eq!(run(&none).await, [Skipped, Skipped]);
        lib.set_deleted_let_in(true).unwrap();
        let mut back = run(&none).await;
        back.sort_by_key(|s| *s == Skipped);
        assert_eq!(back, [Done, Skipped]);
        assert!(!lib.is_deleted_for_good(gone).unwrap());
        assert_eq!(lib.search_bitmap(&[], None, None).unwrap().len(), 2, "the same file, not a copy");
        lib.set_deleted_let_in(false).unwrap();

        // the tick of one import does the same without the switch
        lib.trash(&[gone], None).unwrap();
        // (in the trash it is not deleted for good, and is left there)
        let ticked = ImportJobParams { allow_deleted: true, ..Default::default() };
        assert_eq!(run(&ticked).await, [Skipped, Skipped]);
        lib.purge(&[gone]).unwrap();
        assert!(run(&ticked).await.contains(&Done));

        // "download again": by its kept urls, byte for byte the same
        lib.trash(&[gone], None).unwrap();
        lib.purge(&[gone]).unwrap();
        let job = runner.create(JobKind::RecoverFiles, "again", &none, vec![format!("again:{}", gone.raw())]).await.unwrap();
        let done = wait_final(&lib, job.id).await;
        assert_eq!((done.state, done.done), (JobState::Done, 1), "{done:?}");
        assert!(!lib.is_deleted_for_good(gone).unwrap());
        assert!(lib.recover_target(gone).unwrap().unwrap().2);

        // a lost file's recovery never undoes a deletion
        lib.trash(&[gone], None).unwrap();
        lib.purge(&[gone]).unwrap();
        let job = runner.create(JobKind::RecoverFiles, "lost", &none, vec![format!("file:{}", gone.raw())]).await.unwrap();
        wait_final(&lib, job.id).await;
        assert!(lib.is_deleted_for_good(gone).unwrap());

        // nor does a subscription, switch or no switch
        lib.set_deleted_let_in(true).unwrap();
        let mut sub = ImportJobParams { subscription: Some(1), ..Default::default() };
        runner.let_deleted_in(&mut sub).await.unwrap();
        assert!(!sub.allow_deleted);
    }

    #[tokio::test]
    async fn downloads_take_turns_and_are_not_interlaced() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let order: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let seen = Arc::clone(&order);
        let base = serve(Router::new().route(
            "/{q}/{n}",
            get(move |axum::extract::Path((q, n)): axum::extract::Path<(String, u8)>| {
                let seen = Arc::clone(&seen);
                async move {
                    seen.lock().unwrap().push(format!("{q}{n}"));
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    ([("content-type", "image/png")], png(if q == "a" { n } else { 100 + n }))
                }
            }),
        ))
        .await;
        let runner = Runner::new(Arc::clone(&lib), fetcher(), 2);
        let urls = |q: &str| (1..=4).map(|n| format!("{base}/{q}/{n}")).collect::<Vec<_>>();
        let a = runner.create(JobKind::ImportUrls, "a", &ImportJobParams::default(), urls("a")).await.unwrap();
        let b = runner.create(JobKind::ImportUrls, "b", &ImportJobParams::default(), urls("b")).await.unwrap();
        let _loop = runner.start();
        assert_eq!(wait_final(&lib, a.id).await.files, 4);
        assert_eq!(wait_final(&lib, b.id).await.files, 4);
        assert_eq!(*order.lock().unwrap(), ["a1", "a2", "a3", "a4", "b1", "b2", "b3", "b4"]);
    }

    /// An e621 query takes 300 files on its first check, then 100 a day:
    /// counted per query, not per subscription.
    #[tokio::test]
    async fn an_e621_query_takes_300_first_then_100_a_day() {
        use hyrust_api_types::SubscriptionBody;
        assert_eq!(query_allowance("e621.net"), Some((300, 100)));
        assert_eq!(query_allowance("static1.e621.net"), Some((300, 100)));
        assert_eq!(query_allowance("example.org"), None);
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = fake_booru().await;
        let host = base.trim_start_matches("http://").to_string();
        // not started: the scheduler's passes are made by hand
        let runner = Runner::with_downloaders(Arc::clone(&lib), fetcher(), 1, local_set_for("e621.net", &host));
        let query = |t: &str| hyrust_api_types::QueryBody { text: t.into(), ..Default::default() };
        let sub = lib
            .create_subscription(&SubscriptionBody {
                name: "artists".into(),
                gug: "e621.net tag search".into(),
                queries: vec![query("painter"), query("sculptor")],
                check_period_secs: 3600,
                initial_file_limit: 0,
                periodic_file_limit: 0,
                paused: false,
                params: ImportJobParams::default(),
            })
            .unwrap();
        let limit_of = |j: &JobRecord| serde_json::from_str::<ImportJobParams>(&j.params).unwrap().file_limit;
        let check = |qi: u32| {
            let lib = Arc::clone(&lib);
            move || {
                let info = lib.subscription(sub.id).unwrap();
                let jid = info.queries[qi as usize].last_job_id.unwrap();
                lib.job(jid).unwrap()
            }
        };
        runner.check_subscriptions().await.unwrap();
        let (first, other) = (check(0)(), check(1)());
        assert_eq!((limit_of(&first), limit_of(&other)), (300, 300), "a first check takes 300");
        // the first query took its 100 today; the second only 40
        lib.update_job(first.id, |r| { r.state = JobState::Done; r.files = 100; }).unwrap();
        lib.update_job(other.id, |r| { r.state = JobState::Done; r.files = 40; }).unwrap();
        for qi in 0..2 {
            lib.subscription_query_later(sub.id, qi, now_ms() - 1).unwrap();
        }
        runner.check_subscriptions().await.unwrap();
        let info = lib.subscription(sub.id).unwrap();
        assert_eq!(info.queries[0].last_job_id, Some(first.id), "no check while its day's files are taken");
        assert!(info.queries[0].next_check_ms.unwrap() > now_ms() + 23 * 3600 * 1000, "tried again when the day is over");
        let next = check(1)();
        assert_ne!(next.id, other.id);
        assert_eq!(limit_of(&next), 60, "the second query has 60 left today");
    }

    /// A send made by hand goes before a subscription check that is
    /// downloading: the check steps aside, then carries on to the end.
    #[tokio::test]
    async fn a_send_goes_first_and_the_check_carries_on() {
        use hyrust_api_types::SubscriptionBody;
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = fake_booru().await;
        let host = base.trim_start_matches("http://").to_string();
        // a pace, so the check is still going when the send arrives
        let slow = Arc::new(Fetcher::new(NetConfig { per_domain_min_delay_ms: 250, retries: 0, ..Default::default() }).unwrap());
        let runner = Runner::with_downloaders(Arc::clone(&lib), slow, 2, local_set(&host));
        let sub = lib
            .create_subscription(&SubscriptionBody {
                name: "painter".into(),
                gug: "local tag search".into(),
                queries: vec![hyrust_api_types::QueryBody { text: "painter".into(), ..Default::default() }],
                check_period_secs: 3600,
                initial_file_limit: 0,
                periodic_file_limit: 0,
                paused: false,
                params: ImportJobParams::default(),
            })
            .unwrap();
        let _loop = runner.start();
        let mut check = None;
        for _ in 0..200 {
            if let Some(j) = lib.subscription(sub.id).unwrap().queries[0].last_job_id
                && lib.job(j).unwrap().done >= 2
            {
                check = Some(j);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let check = check.unwrap_or_else(|| {
            let info = lib.subscription(sub.id).unwrap();
            let j = info.queries[0].last_job_id.map(|j| lib.job(j).unwrap());
            let log = j.as_ref().map(|j| lib.job_log(j.id, 0, 50).unwrap().into_iter().map(|(_, l)| l.text).collect::<Vec<_>>());
            panic!("the check did not get going: {:?} {j:?} {log:?}", info.queries[0])
        });
        let other = serve(Router::new().route("/sent.png", get(|| async { ([("content-type", "image/png")], png(77)) }))).await;
        let send = runner.create(JobKind::ImportUrls, "sent", &ImportJobParams::default(), vec![format!("{other}/sent.png")]).await.unwrap();
        let sent = wait_final(&lib, send.id).await;
        assert_eq!(sent.files, 1);
        assert!(!lib.job(check).unwrap().state.is_final(), "the send did not wait for the whole check");
        let done = wait_final(&lib, check).await;
        assert_eq!((done.state, done.files), (JobState::Done, 3), "{done:?}");
        let log: Vec<String> = lib.job_log(check, 0, 200).unwrap().into_iter().map(|(_, l)| l.text).collect();
        assert!(log.iter().any(|l| l.contains("stepping aside")), "{log:?}");
    }

    /// Pausing a subscription pauses its check that is downloading, and
    /// resuming it carries the check on to the end.
    #[tokio::test]
    async fn a_paused_subscription_pauses_its_running_check() {
        use hyrust_api_types::SubscriptionBody;
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = fake_booru().await;
        let host = base.trim_start_matches("http://").to_string();
        let slow = Arc::new(Fetcher::new(NetConfig { per_domain_min_delay_ms: 250, retries: 0, ..Default::default() }).unwrap());
        let runner = Runner::with_downloaders(Arc::clone(&lib), slow, 1, local_set(&host));
        let sub = lib
            .create_subscription(&SubscriptionBody {
                name: "painter".into(),
                gug: "local tag search".into(),
                queries: vec![hyrust_api_types::QueryBody { text: "painter".into(), ..Default::default() }],
                check_period_secs: 3600,
                initial_file_limit: 0,
                periodic_file_limit: 0,
                paused: false,
                params: ImportJobParams::default(),
            })
            .unwrap();
        let _loop = runner.start();
        let mut check = None;
        for _ in 0..200 {
            if let Some(j) = lib.subscription(sub.id).unwrap().queries[0].last_job_id
                && lib.job(j).unwrap().done >= 1
            {
                check = Some(j);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let check = check.expect("the check got going");
        lib.set_subscription_paused(sub.id, true).unwrap();
        runner.wake();
        let mut paused = None;
        for _ in 0..200 {
            let j = lib.job(check).unwrap();
            if j.state == JobState::Paused {
                paused = Some(j);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let paused = paused.expect("the check paused with its subscription");
        assert_eq!(paused.error.as_deref(), Some(PAUSED_WITH_SUBSCRIPTION));
        assert!(paused.done < 6, "it stopped before the end: {paused:?}");
        lib.set_subscription_paused(sub.id, false).unwrap();
        runner.wake();
        let done = wait_final(&lib, check).await;
        assert_eq!((done.state, done.files), (JobState::Done, 3), "{done:?}");
    }

    /// An item that ends the server is not tried at every start for ever.
    #[tokio::test]
    async fn an_item_the_server_keeps_stopping_at_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let src = tempfile::tempdir().unwrap();
        let path = |n: &str| src.path().join(n).to_string_lossy().into_owned();
        std::fs::write(path("one.png"), png(2)).unwrap();
        std::fs::write(path("two.png"), png(3)).unwrap();
        std::fs::write(path("words.txt"), "not media").unwrap();
        let runner = Runner::new(Arc::clone(&lib), fetcher(), 1);
        let job = runner.create(JobKind::ImportPaths, "paths", &ImportJobParams::default(), vec![path("one.png"), path("two.png"), path("words.txt")]).await.unwrap();
        // as a crash leaves it: the job running, its first item under way
        let cut_off = |attempts: u32| {
            lib.update_job(job.id, |r| r.state = JobState::Running).unwrap();
            let mut item = lib.job_item(job.id, 0).unwrap().unwrap();
            (item.status, item.attempts) = (JobItemStatus::Working, attempts);
            lib.put_job_item(job.id, 0, &item).unwrap();
        };
        // once may be the power: it is tried again
        cut_off(1);
        runner.recover().await.unwrap();
        assert_eq!(lib.job_item(job.id, 0).unwrap().unwrap().status, JobItemStatus::Working);
        cut_off(2);
        let _loop = runner.start();
        let done = wait_final(&lib, job.id).await;
        assert_eq!((done.done, done.failed, done.skipped), (1, 1, 1), "{done:?}");
        let at = |i: u32| lib.job_item(job.id, i).unwrap().unwrap();
        assert!(at(0).note.contains("stopped 2 times"), "{}", at(0).note);
        assert!(at(2).note.contains("not a picture"), "{}", at(2).note);
    }

    #[tokio::test]
    async fn pause_cancel_and_path_imports() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let src = tempfile::tempdir().unwrap();
        std::fs::write(src.path().join("one.png"), png(2)).unwrap();
        let runner = Runner::new(Arc::clone(&lib), fetcher(), 1);
        let a = runner
            .create(
                JobKind::ImportPaths,
                "paths",
                &ImportJobParams::default(),
                vec![src.path().join("one.png").to_string_lossy().into_owned()],
            )
            .await
            .unwrap();
        let b = runner
            .create(
                JobKind::ImportPaths,
                "later",
                &ImportJobParams::default(),
                vec!["/nope".into()],
            )
            .await
            .unwrap();
        runner.pause(b.id).await.unwrap();
        let _loop = runner.start();
        let a_done = wait_final(&lib, a.id).await;
        assert_eq!((a_done.state, a_done.done), (JobState::Done, 1));
        assert_eq!(lib.job(b.id).unwrap().state, JobState::Paused);
        runner.cancel(b.id).await.unwrap();
        assert_eq!(lib.job(b.id).unwrap().state, JobState::Cancelled);
        assert!(runner.delete(b.id).await.unwrap());
        assert!(matches!(
            runner.cancel(a.id).await,
            Err(JobsError::WrongState(..))
        ));
    }

    #[tokio::test]
    async fn downloads_are_not_tagged_with_their_site_when_that_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        assert!(lib.source_tags_on().unwrap(), "on unless turned off");
        lib.set_source_tags_on(false).unwrap();
        let base = fake_booru().await;
        let host = base.trim_start_matches("http://").to_string();
        let runner = Runner::with_downloaders(Arc::clone(&lib), fetcher(), 1, local_set(&host));
        let _loop = runner.start();
        let params = ImportJobParams { gug: Some("local tag search".into()), query: Some("rating:safe".into()), ..Default::default() };
        let job = runner.create(JobKind::Gallery, "g", &params, Vec::new()).await.unwrap();
        let done = wait_final(&lib, job.id).await;
        assert_eq!((done.state, done.files), (JobState::Done, 3), "{done:?}");
        assert!(lib.search_bitmap(&["source:127.0.0.1".to_string()], None, None).unwrap().is_empty());
        // The pass over files already here still knows where they came
        // from: each counts once, for the site most of its urls are on,
        // not for the site its post names as a source too.
        assert_eq!(runner.source_tags_missing().await.unwrap(), vec![("127.0.0.1".to_string(), 3)]);
    }

    #[tokio::test]
    async fn gallery_walks_pages_and_posts_carry_tags() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = fake_booru().await;
        let host = base.trim_start_matches("http://").to_string();
        let runner = Runner::with_downloaders(Arc::clone(&lib), fetcher(), 1, local_set(&host));
        let _loop = runner.start();
        let params = ImportJobParams {
            gug: Some("local tag search".into()),
            query: Some("rating:safe".into()),
            ..Default::default()
        };
        let job = runner
            .create(JobKind::Gallery, "g", &params, Vec::new())
            .await
            .unwrap();
        let done = wait_final(&lib, job.id).await;
        assert_eq!(done.state, JobState::Done, "{done:?}");
        // Three gallery pages (the last empty) plus three posts.
        assert_eq!(done.total, 6, "{done:?}");
        assert_eq!(
            (done.done, done.skipped, done.failed),
            (6, 0, 0),
            "{done:?}"
        );
        let items = lib.job_items(job.id, 0, 20).unwrap();
        let files: Vec<FileId> = items
            .iter()
            .filter_map(|(_, it)| it.file_id.map(FileId::new))
            .collect();
        assert_eq!(files.len(), 3);
        let d = lib.detail(files[0]).unwrap().unwrap();
        let tags: Vec<String> = d.tags.iter().flat_map(|s| s.tags.clone()).collect();
        assert!(tags.contains(&"creator:painter".to_string()), "{tags:?}");
        assert!(tags.contains(&"rating:safe".to_string()), "{tags:?}");
        assert!(tags.contains(&"hat".to_string()), "{tags:?}");
        assert!(d.urls.iter().any(|u| u.contains("/posts/")), "{:?}", d.urls);
        assert!(
            d.notes.iter().any(|n| n.text == "a description"),
            "{:?}",
            d.notes
        );
        assert_eq!(d.tags[0].service_name, "downloader tags");

        // Every post says which site it came from, so the pass over the
        // files already here finds nothing to do.
        let sourced = || lib.search_bitmap(&["source:127.0.0.1".to_string()], None, None).unwrap().len();
        assert_eq!(sourced(), 3);
        let missing = || async { runner.source_tags_missing().await.unwrap() };
        assert!(missing().await.is_empty());
        // The tag taken off: the pass names the site, and puts the tag
        // back on the sites asked for and no other.
        let service = lib.resolve_service("downloader tags").unwrap().id;
        let tag = hyrust_core::Tag::parse("source:127.0.0.1").unwrap();
        lib.edit_tags_many(&files, service, &hyrust_library::TagEdit { add: Vec::new(), remove: vec![tag] }).unwrap();
        assert_eq!(sourced(), 0);
        assert_eq!(missing().await, vec![("127.0.0.1".to_string(), 3)]);
        // A file that already says where it is from, in other words, is left alone.
        let other = hyrust_core::Tag::parse("source:a scan").unwrap();
        lib.edit_tags_many(&files[..1], service, &hyrust_library::TagEdit { add: vec![other.clone()], remove: Vec::new() }).unwrap();
        assert_eq!(missing().await, vec![("127.0.0.1".to_string(), 2)]);
        lib.edit_tags_many(&files[..1], service, &hyrust_library::TagEdit { add: Vec::new(), remove: vec![other] }).unwrap();
        assert_eq!(runner.source_tags_apply(vec!["elsewhere".into()]).await.unwrap(), 0);
        assert_eq!(runner.source_tags_apply(vec!["127.0.0.1".into()]).await.unwrap(), 3);
        assert_eq!(sourced(), 3);
        assert!(missing().await.is_empty());
        // The site the posts name as their source was not asked for.
        assert!(lib.search_bitmap(&["source:fake".to_string()], None, None).unwrap().is_empty());

        // The same gallery again: everything is known by url.
        let job2 = runner
            .create(JobKind::Gallery, "g2", &params, Vec::new())
            .await
            .unwrap();
        let done2 = wait_final(&lib, job2.id).await;
        assert_eq!(
            (done2.done, done2.skipped, done2.failed),
            (3, 3, 0),
            "{done2:?}"
        );

        // A single post url goes through the post api parser.
        let job3 = runner
            .create(
                JobKind::ImportUrls,
                "p",
                &ImportJobParams::default(),
                vec!["https://fake.test/posts/9".to_string()],
            )
            .await
            .unwrap();
        let done3 = wait_final(&lib, job3.id).await;
        assert_eq!((done3.done, done3.failed), (1, 0), "{done3:?}");

        // A file limit stops after enough posts are queued.
        let dir2 = tempfile::tempdir().unwrap();
        let lib2 = Arc::new(Library::init(dir2.path()).unwrap());
        let runner2 = Runner::with_downloaders(Arc::clone(&lib2), fetcher(), 1, local_set(&host));
        let _loop2 = runner2.start();
        let limited = ImportJobParams {
            file_limit: 1,
            ..params.clone()
        };
        let job4 = runner2
            .create(JobKind::Gallery, "g4", &limited, Vec::new())
            .await
            .unwrap();
        let done4 = wait_final(&lib2, job4.id).await;
        let items4 = lib2.job_items(job4.id, 0, 20).unwrap();
        assert_eq!((done4.total, done4.done), (2, 2), "{done4:?}\n{items4:?}");
    }

    #[tokio::test]
    async fn subscriptions_check_and_catch_up() {
        use hyrust_api_types::SubscriptionBody;
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = fake_booru().await;
        let host = base.trim_start_matches("http://").to_string();
        let runner = Runner::with_downloaders(Arc::clone(&lib), fetcher(), 1, local_set(&host));
        let sub = lib
            .create_subscription(&SubscriptionBody {
                name: "painter".into(),
                gug: "local tag search".into(),
                queries: vec![
                    hyrust_api_types::QueryBody { text: "painter".into(), ..Default::default() },
                    hyrust_api_types::QueryBody { text: "".into(), ..Default::default() },
                ],
                check_period_secs: 3600,
                initial_file_limit: 0,
                periodic_file_limit: 0,
                paused: false,
                params: ImportJobParams {
                    tags: vec!["from sub".into()],
                    ..Default::default()
                },
            })
            .unwrap();
        assert_eq!(sub.queries.len(), 1);
        let _loop = runner.start();
        // The scheduler picks the due query up on its first pass.
        let mut job_id = None;
        for _ in 0..100 {
            if let Some(j) = lib.subscription(sub.id).unwrap().queries[0].last_job_id {
                job_id = Some(j);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let job_id = job_id.expect("scheduler queued a check");
        let done = wait_final(&lib, job_id).await;
        assert_eq!(done.kind, JobKind::Subscription);
        assert_eq!((done.state, done.done), (JobState::Done, 6), "{done:?}");
        // The job is marked done before the subscription's run record is
        // written; wait for that too.
        let mut info = lib.subscription(sub.id).unwrap();
        for _ in 0..100 {
            if info.queries[0].last_status != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            info = lib.subscription(sub.id).unwrap();
        }
        assert_eq!(info.queries[0].last_new_files, 3, "{info:?}");
        assert_eq!(info.queries[0].last_status, "done");
        assert_eq!(info.queries[0].seen, 3);
        assert!(info.queries[0].next_check_ms.unwrap() > now_ms() + 3_000_000);
        assert_eq!(info.history.len(), 1);
        assert_eq!(info.history[0].new_files, 3);
        // The search predicate finds the run's files.
        let found = lib
            .search_bitmap(&[format!("system:job={job_id}")], None, None)
            .unwrap();
        assert_eq!(found.len(), 3);
        let detail = lib
            .detail(FileId::new(found.iter().next().unwrap()))
            .unwrap()
            .unwrap();
        let tags: Vec<String> = detail.tags.iter().flat_map(|s| s.tags.clone()).collect();
        assert!(tags.contains(&"from sub".to_string()), "{tags:?}");

        // A tagging rule naming the subscription keeps its files, and only
        // those, from being tagged; a subscription that is gone is dropped.
        {
            use hyrust_api_types::{RuleScope, TaggingRule, TaggingRules};
            let other = FileId::new(lib.import_bytes(b"not from the subscription".to_vec(), None, &Default::default()).unwrap().id);
            let saved = lib
                .set_tagging_rules(TaggingRules {
                    rules: vec![TaggingRule {
                        id: 0,
                        name: "leave the subscription alone".into(),
                        sites: Vec::new(),
                        tags: Vec::new(),
                        subscriptions: vec![sub.id, 9999],
                        scope: RuleScope::Users,
                    }],
                })
                .unwrap();
            assert_eq!(saved.rules[0].subscriptions, vec![sub.id]);
            let mut ids: Vec<FileId> = found.iter().map(FileId::new).collect();
            ids.push(other);
            let may = lib.taggable(&ids, hyrust_core::Role::User, None).unwrap();
            assert_eq!((may.allowed.clone(), may.skipped), (vec![other], 3), "{may:?}");
            assert_eq!(lib.taggable(&ids, hyrust_core::Role::Admin, None).unwrap().skipped, 0);
            let would = lib.clear_ai_tags(&[], &[], &[sub.id], Some("my tags"), true);
            assert!(would.is_ok(), "{would:?}");
            lib.set_tagging_rules(TaggingRules::default()).unwrap();
        }

        // Run again now: everything is seen, so page one ends the walk.
        runner.run_subscription_now(sub.id, None).await.unwrap();
        let mut second = None;
        for _ in 0..100 {
            let q = &lib.subscription(sub.id).unwrap().queries[0];
            if q.last_job_id != Some(job_id) {
                second = q.last_job_id;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let second = second.expect("second check queued");
        let done2 = wait_final(&lib, second).await;
        assert_eq!(done2.total, 1, "{done2:?}");
        let items = lib.job_items(second, 0, 5).unwrap();
        assert!(items[0].1.note.contains("caught up"), "{}", items[0].1.note);
        assert_eq!(
            lib.subscription(sub.id).unwrap().queries[0].last_new_files,
            0
        );

        // A check that stopped for bandwidth left posts behind: the next
        // one reads on past the pages it has seen instead of stopping.
        for _ in 0..100 {
            if lib.subscription(sub.id).unwrap().queries[0].last_status != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!lib.subscription_behind(sub.id, 0).unwrap());
        lib.subscription_run_deferred(sub.id, 0, second, 0, 600, "short on bandwidth").unwrap();
        assert!(lib.subscription_behind(sub.id, 0).unwrap());
        runner.run_subscription_now(sub.id, None).await.unwrap();
        let mut third = None;
        for _ in 0..100 {
            let q = &lib.subscription(sub.id).unwrap().queries[0];
            if q.last_job_id != Some(second) {
                third = q.last_job_id;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let third = third.expect("third check queued");
        let done3 = wait_final(&lib, third).await;
        let items = lib.job_items(third, 0, 5).unwrap();
        assert!(items[0].1.note.contains("reading on"), "{}", items[0].1.note);
        assert!(done3.total > 1, "{done3:?}");
        for _ in 0..100 {
            if lib.subscription(sub.id).unwrap().queries[0].last_status != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!lib.subscription_behind(sub.id, 0).unwrap(), "it got to the end: caught up again");

        // A failed check can be cleared from "needs attention": one, or all.
        let failed = lib.subscription_check_not_started(sub.id, 0, "no such downloader").unwrap();
        let at = failed.history[0].started_ms;
        assert!(failed.history[0].status == "failed" && !failed.history[0].cleared);
        assert!(!lib.clear_subscription_failures(sub.id, Some(at + 1)).unwrap().history[0].cleared, "another time: another check");
        let cleared = lib.clear_subscription_failures(sub.id, None).unwrap();
        assert!(cleared.history[0].cleared);
        assert!(cleared.history.iter().all(|r| r.status == "failed" || !r.cleared), "only failed checks are cleared");

        // Deleting the subscription clears its seen set.
        assert!(lib.delete_subscription(sub.id).unwrap());
        assert!(lib.subscription_seen_urls(sub.id).unwrap().is_empty());
    }

    /// A check whose gallery page cannot be fetched is a failed check with
    /// the reason on the run, not "done, nothing new": the query keeps its
    /// provisional next check (a day) instead of waiting a month.
    #[test]
    fn pixiv_and_fanbox_are_the_sites_that_need_japan() {
        assert_eq!(japan_only_site("https://api.fanbox.cc/post.listCreator?creatorId=x"), Some("fanbox"));
        assert_eq!(japan_only_site("https://www.pixiv.net/ajax/illust/1"), Some("pixiv"));
        assert_eq!(japan_only_site("https://i.pximg.net/img-original/a.png"), Some("pixiv"));
        assert_eq!(japan_only_site("https://e621.net/posts.json"), None);
        assert_eq!(japan_only_site("https://notpixiv.net/"), None);
        assert!(japan_problems(Some(("JP", "1.1.1.1")), true).is_empty());
        assert!(japan_problems(None, true).is_empty(), "an exit that could not be found out is not a wrong one");
        assert_eq!(japan_problems(Some(("us", "1.2.3.4")), false).len(), 2);
        assert!(!japan_problems(Some(("us", "1.2.3.4")), true)[0].contains("1.2.3.4"), "the home address is never shown");
    }

    #[tokio::test]
    async fn fanbox_outside_japan_pauses_the_subscription_and_says_what_to_set_up() {
        use hyrust_api_types::SubscriptionBody;
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let geo = serve(Router::new().route("/geo", get(|| async { r#"{"ip":"203.0.113.9","country":"US","city":"Boston"}"# }))).await;
        let f = Arc::new(
            Fetcher::new(NetConfig { per_domain_min_delay_ms: 0, retries: 0, geo_lookup_url: format!("{geo}/geo"), ..Default::default() }).unwrap(),
        );
        let runner = Runner::with_downloaders(Arc::clone(&lib), f, 1, local_set("127.0.0.1:9"));
        let sub = lib
            .create_subscription(&SubscriptionBody {
                name: "an artist".into(),
                gug: "local tag search".into(),
                queries: vec![hyrust_api_types::QueryBody { text: "painter".into(), ..Default::default() }],
                ..Default::default()
            })
            .unwrap();
        let params = ImportJobParams { subscription: Some(sub.id), query_index: Some(0), ..Default::default() };
        let job = lib.create_job(JobKind::Subscription, "an artist: painter", &serde_json::to_string(&params).unwrap(), &[]).unwrap();
        let err = runner.japan_preflight(job.id, &params, "fanbox", None).await.unwrap_err().to_string();
        assert!(err.contains("comes out in US (203.x.x.x), not Japan") && !err.contains("113.9") && err.contains("FlareSolverr is not set up"), "{err}");
        assert!(lib.subscription(sub.id).unwrap().paused);
        let notices = lib.notices().unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].key.as_deref(), Some("site-setup:fanbox"));
        // A second failure replaces the notice instead of stacking another.
        let _ = runner.japan_preflight(job.id, &params, "fanbox", None).await;
        assert_eq!(lib.notices().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_check_that_cannot_start_says_why() {
        use hyrust_api_types::SubscriptionBody;
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let runner = Runner::with_downloaders(Arc::clone(&lib), fetcher(), 1, local_set("127.0.0.1:9"));
        // A subscription whose downloader is not there, as one moved over
        // from another program can be.
        let sub = lib
            .create_subscription(&SubscriptionBody {
                name: "orphan".into(),
                gug: "a downloader nobody has".into(),
                queries: vec![hyrust_api_types::QueryBody { text: "painter".into(), ..Default::default() }],
                check_period_secs: 0,
                initial_file_limit: 0,
                periodic_file_limit: 0,
                paused: false,
                ..Default::default()
            })
            .unwrap();
        runner.check_subscriptions().await.unwrap();
        let info = lib.subscription(sub.id).unwrap();
        let q = &info.queries[0];
        assert_eq!(q.last_status, "failed");
        assert!(q.last_check_ms.is_some() && q.next_check_ms.unwrap() > now_ms() + 3_000_000, "tried again in an hour, not every pass");
        assert!(info.history[0].error.as_deref().unwrap().contains("a downloader nobody has"), "{:?}", info.history[0]);
        assert_eq!(lib.notices().unwrap().len(), 1);
        // The next pass leaves it alone.
        runner.check_subscriptions().await.unwrap();
        assert_eq!(lib.subscription(sub.id).unwrap().history.len(), 1);
    }

    #[tokio::test]
    async fn an_unreachable_gallery_page_is_a_failed_check() {
        use hyrust_api_types::SubscriptionBody;
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = serve(Router::new().route(
            "/posts.json",
            get(|| async { (axum::http::StatusCode::BAD_GATEWAY, "upstream down") }),
        ))
        .await;
        let host = base.trim_start_matches("http://").to_string();
        let runner = Runner::with_downloaders(Arc::clone(&lib), fetcher(), 1, local_set(&host));
        let sub = lib
            .create_subscription(&SubscriptionBody {
                name: "down".into(),
                gug: "local tag search".into(),
                queries: vec![hyrust_api_types::QueryBody { text: "painter".into(), ..Default::default() }],
                check_period_secs: 0,
                initial_file_limit: 0,
                periodic_file_limit: 0,
                paused: false,
                params: ImportJobParams::default(),
            })
            .unwrap();
        let _loop = runner.start();
        runner.run_subscription_now(sub.id, None).await.unwrap();
        let mut job_id = None;
        for _ in 0..100 {
            if let Some(j) = lib.subscription(sub.id).unwrap().queries[0].last_job_id {
                job_id = Some(j);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let job_id = job_id.expect("check queued");
        let done = wait_final(&lib, job_id).await;
        assert_eq!((done.state, done.failed), (JobState::Done, 1), "{done:?}");
        let mut info = lib.subscription(sub.id).unwrap();
        for _ in 0..100 {
            if info.queries[0].last_status != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            info = lib.subscription(sub.id).unwrap();
        }
        let q = &info.queries[0];
        assert_eq!(q.last_status, "failed", "{info:?}");
        assert_eq!(info.history[0].status, "failed");
        let reason = info.history[0].error.clone().expect("the run carries the reason");
        assert!(reason.contains("502"), "{reason}");
        // Provisional timing, not the month an empty "done" would earn.
        let next = q.next_check_ms.unwrap();
        assert!(next <= now_ms() + 86_400_000 + 1000, "{info:?}");
        assert!(!q.dead);
    }

    fn post_json(host: &str, n: u32) -> serde_json::Value {
        serde_json::json!({
            "id": n,
            "created_at": "2024-01-02T03:04:05.000-04:00",
            "files": {"meta": {"md5": format!("{:032x}", n)}, "original": {"url": format!("http://{host}/data/{n}.png")}},
            "tags": {"general": ["hat"], "artist": ["painter"], "species": ["cat"]},
            "rating": "s",
            "sources": [format!("http://example.org/src/{n}")],
            "description": "a description",
            "flags": {"deleted": false}
        })
    }

    /// A fake pixiv: a profile with three artworks (a single image, an
    /// ugoira, a two-page manga) whose images refuse requests without the
    /// pixiv Referer.
    async fn fake_pixiv() -> String {
        use axum::extract::Path;
        use axum::http::HeaderMap;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let img = {
            let base = base.clone();
            move |id: u32, page: u32| format!("{base}/img-original/img/2024/01/02/03/04/05/{id}_p{page}.png")
        };
        let router = Router::new()
            .route(
                "/ajax/user/{id}/profile/all",
                get(|| async {
                    axum::Json(serde_json::json!({"error": false, "body": {"illusts": {"1": null, "2": null}, "manga": {"3": null}, "novels": []}}))
                }),
            )
            .route("/ajax/illust/{id}", {
                let img = img.clone();
                get(move |Path(id): Path<u32>| async move {
                    let (kind, pages) = match id {
                        2 => (2, 1),
                        3 => (1, 2),
                        _ => (0, 1),
                    };
                    axum::Json(serde_json::json!({"error": false, "body": {
                        "illustId": id.to_string(), "illustTitle": format!("work {id}"), "illustType": kind,
                        "createDate": "2024-01-02T03:04:05+09:00",
                        "urls": {"original": img(id, 0)},
                        "tags": {"tags": [{"tag": "風景", "translation": {"en": "landscape"}}]},
                        "userId": "11", "userName": "artist", "pageCount": pages,
                        "description": "", "xRestrict": 0, "aiType": 1
                    }}))
                })
            })
            .route("/ajax/illust/{id}/pages", {
                let img = img.clone();
                get(move |Path(id): Path<u32>| async move {
                    let n = if id == 3 { 2 } else { 1 };
                    let body: Vec<serde_json::Value> = (0..n).map(|p| serde_json::json!({"urls": {"original": img(id, p)}})).collect();
                    axum::Json(serde_json::json!({"error": false, "body": body}))
                })
            })
            .route(
                "/img-original/img/2024/01/02/03/04/05/{name}",
                get(|Path(name): Path<String>, headers: HeaderMap| async move {
                    if headers.get("referer").and_then(|v| v.to_str().ok()) != Some("https://www.pixiv.net/") {
                        return Err(axum::http::StatusCode::FORBIDDEN);
                    }
                    let stem = name.trim_end_matches(".png");
                    let (id, page) = stem.split_once("_p").unwrap();
                    let seed = id.parse::<u8>().unwrap() * 10 + page.parse::<u8>().unwrap();
                    Ok(([("content-type", "image/png")], png(seed)))
                }),
            );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        base
    }

    #[tokio::test]
    async fn pixiv_artist_lookup_imports_every_page_with_the_referer() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Arc::new(Library::init(dir.path()).unwrap());
        let base = fake_pixiv().await;
        let host = base.trim_start_matches("http://").to_string();
        let set = hyrust_downloader::pixiv::pixiv_at(&hyrust_downloader::pixiv::Site::local(&host));
        let runner = Runner::with_downloaders(Arc::clone(&lib), fetcher(), 1, set);
        let _loop = runner.start();
        let params = ImportJobParams {
            gug: Some("pixiv artist lookup".into()),
            query: Some("11".into()),
            ..Default::default()
        };
        let job = runner
            .create(JobKind::Gallery, "pixiv 11", &params, Vec::new())
            .await
            .unwrap();
        let done = wait_final(&lib, job.id).await;
        assert_eq!(done.state, JobState::Done, "{done:?}");
        let items = lib.job_items(job.id, 0, 20).unwrap();
        let notes: Vec<String> = items.iter().map(|(_, it)| format!("{} {:?} {}", it.source, it.status, it.note)).collect();
        // Gallery page, then artworks newest first (2, 1, then manga 3), then
        // the manga's second page queued by the post itself.
        assert_eq!(items.len(), 5, "{notes:#?}");
        assert!(items[1].1.source.ends_with("/artworks/2") && items[1].1.status == JobItemStatus::Skipped, "{notes:#?}");
        assert!(items[1].1.note.contains("ugoira"), "{notes:#?}");
        assert!(items[2].1.source.ends_with("/artworks/1") && items[2].1.status == JobItemStatus::Done, "{notes:#?}");
        assert!(items[3].1.source.ends_with("/artworks/3") && items[3].1.status == JobItemStatus::Done, "{notes:#?}");
        assert!(items[4].1.source.ends_with("/3_p1.png") && items[4].1.status == JobItemStatus::Done, "{notes:#?}");
        assert_eq!((done.done, done.skipped, done.failed), (4, 1, 0), "{notes:#?}");
        // The second page carries the post's tags and urls like the first.
        let second = FileId::new(items[4].1.file_id.unwrap());
        let detail = lib.detail(second).unwrap().unwrap();
        assert!(detail.urls.iter().any(|u| u.ends_with("/artworks/3")), "{:?}", detail.urls);
        assert!(detail.urls.iter().any(|u| u.ends_with("/3_p1.png")), "{:?}", detail.urls);
        let tags: Vec<String> = detail.tags.iter().flat_map(|t| t.tags.clone()).collect();
        for t in ["creator:artist", "pixiv id:3", "title:work 3", "landscape", "風景"] {
            assert!(tags.contains(&t.to_string()), "{t} missing from {tags:?}");
        }
        assert_eq!(lib.stats().unwrap().files, 3);
    }

    /// The e6 family definitions for a fake domain, with the API forms and
    /// the gallery generator pointed at the local server.
    fn local_set(host: &str) -> DownloaderSet {
        local_set_for("fake.test", host)
    }

    /// The e621 family's downloaders for `domain`, answered by the fake booru at `host`.
    fn local_set_for(domain: &str, host: &str) -> DownloaderSet {
        use hyrust_downloader::strings::{Conversion, StringMatch, StringProcessor};
        use hyrust_downloader::url_class::{DomainMask, Parameter};
        let mut set = hyrust_downloader::builtin::e6_family(domain);
        let mut extra = Vec::new();
        for c in &mut set.url_classes {
            for conv in &mut c.api_lookup_converter.conversions {
                if let Conversion::RegexSub { pattern, repl } = conv {
                    if pattern == r"^(https://[^/]+/posts/\d+).*$" {
                        *pattern = r"^https://[^/]+/posts/(\d+).*$".into();
                        *repl = format!("http://{host}/posts/\\1.json?mode=extended&host={host}");
                    }
                    if pattern == r"^(https://[^/]+/posts)\?(.*)$" {
                        *pattern = r"^https://[^/]+/posts\?(.*)$".into();
                        *repl = format!(
                            "http://{host}/posts.json?\\1&limit=320&mode=extended&host={host}"
                        );
                    }
                }
            }
            if c.name.ends_with("post api") || c.name.ends_with("gallery api") {
                let mut l = c.clone();
                l.key = format!("{}-local", c.key);
                l.name = format!("{} (local)", c.name);
                l.preferred_scheme = "http".into();
                l.domain_mask = DomainMask {
                    raw_domains: vec![host.to_string()],
                    domain_regexes: Vec::new(),
                    match_subdomains: false,
                    keep_matched_subdomains: true,
                };
                l.parameters.push(Parameter {
                    name: "host".into(),
                    value_match: StringMatch::default(),
                    is_ephemeral: false,
                    default_value: Some(host.to_string()),
                    default_processor: StringProcessor::default(),
                });
                extra.push((l, c.key.clone()));
            }
        }
        for (l, original_key) in extra {
            if let Some(p) = set.links.get(&original_key).cloned() {
                set.link(&l.key, &p);
            }
            set.add_url_class(l);
        }
        set.add_gug(hyrust_downloader::Gug {
            key: "local".into(),
            name: "local tag search".into(),
            url_template: format!(
                "http://{host}/posts.json?tags=%tags%&limit=320&mode=extended&page=1&host={host}"
            ),
            replacement_phrase: "%tags%".into(),
            search_terms_separator: " ".into(),
            initial_search_text: "search tags".into(),
            example_search_text: "rating:safe".into(),
        });
        set
    }
}
