//! Subscriptions: named gallery queries the daemon checks on a schedule.
//! The record itself is JSON (the API's `SubscriptionInfo`), so the schema
//! can grow without store migrations; the seen-url set is a store table.

use hyrust_api_types::Change;
use hyrust_api_types::{
    ImportJobParams, QueryBody, SubscriptionBody, SubscriptionInfo, SubscriptionQuery,
    SubscriptionRun,
};
use hyrust_core::{FileId, now_ms};
use roaring::RoaringBitmap;

use crate::{Library, LibraryError, Result};

const HISTORY_KEEP: usize = 50;

// Automatic check timing, after Hydrus's checker options for subscriptions:
// aim for a few new files per check, never check faster than once a day
// nor slower than once a month, and declare a query dead after a long
// stretch with nothing new.
const INTENDED_FILES_PER_CHECK: u64 = 5;
const NEVER_FASTER_THAN_SECS: u64 = 24 * 3600;
const NEVER_SLOWER_THAN_SECS: u64 = 30 * 24 * 3600;
const DEATH_WINDOW_SECS: u64 = 90 * 24 * 3600;

/// Files a query found in the recent window and the window's length. The
/// window is the death window, or the query's whole life when younger.
fn velocity(s: &SubscriptionInfo, text: &str, now: u64) -> (u32, u64) {
    let runs: Vec<&SubscriptionRun> = s
        .history
        .iter()
        .filter(|r| r.query == text && r.finished_ms.is_some())
        .collect();
    let first = runs
        .iter()
        .map(|r| r.started_ms)
        .min()
        .unwrap_or(now)
        .min(now);
    let window_ms = DEATH_WINDOW_SECS * 1000;
    let age_ms = now.saturating_sub(first);
    let effective_ms = age_ms.min(window_ms).max(1000);
    let since = now.saturating_sub(window_ms);
    let files: u32 = runs
        .iter()
        .filter(|r| r.started_ms >= since)
        .map(|r| r.new_files)
        .sum();
    (files, effective_ms / 1000)
}

/// Seconds until the next check for a query found `files` in
/// `window_secs`: enough time for the intended number of files at that
/// pace, clamped. Nothing found: the slowest pace.
fn auto_period(files: u32, window_secs: u64) -> u64 {
    if files == 0 {
        return NEVER_SLOWER_THAN_SECS;
    }
    let per_file = window_secs as f64 / files as f64;
    let period = (INTENDED_FILES_PER_CHECK as f64 * per_file) as u64;
    period.clamp(NEVER_FASTER_THAN_SECS, NEVER_SLOWER_THAN_SECS)
}

fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = tags
        .iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    out.dedup();
    out
}

fn new_query(q: &QueryBody, now: u64) -> SubscriptionQuery {
    SubscriptionQuery {
        text: q.text.trim().to_string(),
        name: q.name.trim().to_string(),
        tags: clean_tags(&q.tags),
        enabled: true,
        paused: q.paused,
        next_check_ms: Some(now),
        ..Default::default()
    }
}

fn decode(id: u64, json: &str) -> Result<SubscriptionInfo> {
    serde_json::from_str(json)
        .map_err(|e| LibraryError::Invalid(format!("subscription {id} is unreadable: {e}")))
}

/// The setting that remembers which subscriptions "pause all" paused.
const PAUSED_TOGETHER: &str = "subscriptions_paused_together";

impl Library {
    pub fn subscriptions(&self) -> Result<Vec<SubscriptionInfo>> {
        let read = self.store.read()?;
        let mut out = Vec::new();
        for (id, json) in read.subscriptions()? {
            let mut s = decode(id, &json)?;
            s.id = id;
            out.push(s);
        }
        Ok(out)
    }

    pub fn subscription(&self, id: u64) -> Result<SubscriptionInfo> {
        let json = self
            .store
            .read()?
            .subscription(id)?
            .ok_or(LibraryError::NoSuchSubscription(id))?;
        let mut s = decode(id, &json)?;
        s.id = id;
        Ok(s)
    }

    /// Create a subscription. Every query is due immediately.
    pub fn create_subscription(&self, body: &SubscriptionBody) -> Result<SubscriptionInfo> {
        validate(body)?;
        let now = now_ms();
        let mut w = self.store.write()?;
        let id = w.allocate_subscription_id()?;
        let info = SubscriptionInfo {
            id,
            name: body.name.trim().to_string(),
            gug: body.gug.trim().to_string(),
            queries: body
                .queries
                .iter()
                .filter(|q| !q.text.trim().is_empty())
                .map(|q| new_query(q, now))
                .collect(),
            check_period_secs: period_of(body),
            initial_file_limit: body.initial_file_limit,
            periodic_file_limit: body.periodic_file_limit,
            paused: body.paused,
            params: ImportJobParams {
                subscription: None,
                query_index: None,
                gug: None,
                query: None,
                file_limit: 0,
                ..body.params.clone()
            },
            created_ms: now,
            updated_ms: now,
            history: Vec::new(),
        };
        w.put_subscription(
            id,
            &serde_json::to_string(&info).map_err(|e| LibraryError::Invalid(e.to_string()))?,
        )?;
        w.commit()?;
        self.emit(Change::SubscriptionChanged { id });
        Ok(info)
    }

    /// Replace a subscription's settings, keeping the state of queries whose
    /// text is unchanged. New queries are due immediately.
    pub fn update_subscription(
        &self,
        id: u64,
        body: &SubscriptionBody,
    ) -> Result<SubscriptionInfo> {
        validate(body)?;
        let now = now_ms();
        // Saved with its pause as it is: still one of those paused together.
        // Saved with it changed: changed by hand.
        if self.subscription(id).is_ok_and(|s| s.paused != body.paused) {
            self.forget_paused_together(id)?;
        }
        self.modify_subscription(id, |s| {
            s.name = body.name.trim().to_string();
            s.gug = body.gug.trim().to_string();
            let old = std::mem::take(&mut s.queries);
            s.queries = body
                .queries
                .iter()
                .filter(|q| !q.text.trim().is_empty())
                .map(|q| {
                    let text = q.text.trim();
                    match old.iter().find(|o| o.text == text) {
                        Some(o) => SubscriptionQuery {
                            name: q.name.trim().to_string(),
                            tags: clean_tags(&q.tags),
                            paused: q.paused,
                            ..o.clone()
                        },
                        None => new_query(q, now),
                    }
                })
                .collect();
            s.check_period_secs = period_of(body);
            s.initial_file_limit = body.initial_file_limit;
            s.periodic_file_limit = body.periodic_file_limit;
            s.paused = body.paused;
            s.params = ImportJobParams {
                subscription: None,
                query_index: None,
                gug: None,
                query: None,
                file_limit: 0,
                ..body.params.clone()
            };
        })
    }

    /// Read-modify-write in one transaction.
    pub fn modify_subscription(
        &self,
        id: u64,
        f: impl FnOnce(&mut SubscriptionInfo),
    ) -> Result<SubscriptionInfo> {
        let mut w = self.store.write()?;
        let json = w
            .subscription(id)?
            .ok_or(LibraryError::NoSuchSubscription(id))?;
        let mut s = decode(id, &json)?;
        s.id = id;
        f(&mut s);
        s.updated_ms = now_ms();
        if s.history.len() > HISTORY_KEEP {
            s.history.truncate(HISTORY_KEEP);
        }
        w.put_subscription(
            id,
            &serde_json::to_string(&s).map_err(|e| LibraryError::Invalid(e.to_string()))?,
        )?;
        w.commit()?;
        self.emit(Change::SubscriptionChanged { id });
        Ok(s)
    }

    // Pausing every subscription at once, and putting them back

    /// The subscriptions "pause all" paused that are still paused: what
    /// "resume" would start again.
    pub fn subscriptions_paused_together(&self) -> Result<Vec<u64>> {
        let r = self.store.read()?;
        let ids: Vec<u64> = match r.setting(PAUSED_TOGETHER)? {
            Some(json) => serde_json::from_str(&json).unwrap_or_default(),
            None => Vec::new(),
        };
        let mut out = Vec::new();
        for id in ids {
            if let Some(json) = r.subscription(id)? {
                if decode(id, &json)?.paused {
                    out.push(id);
                }
            }
        }
        Ok(out)
    }

    fn put_paused_together(&self, ids: &[u64]) -> Result<()> {
        let mut w = self.store.write()?;
        w.put_setting(PAUSED_TOGETHER, &serde_json::to_string(ids).map_err(|e| LibraryError::Invalid(e.to_string()))?)?;
        w.commit()?;
        Ok(())
    }

    /// Pause every subscription that is running, and remember which those
    /// were. One already paused is left as it is and is not remembered, so
    /// it stays paused when the rest are resumed. Queries are not touched:
    /// a paused subscription checks none of them, and each keeps its own
    /// pause for afterwards.
    pub fn pause_all_subscriptions(&self) -> Result<Vec<u64>> {
        let mut remembered = self.subscriptions_paused_together()?;
        for s in self.subscriptions()? {
            if !s.paused {
                self.modify_subscription(s.id, |s| s.paused = true)?;
                remembered.push(s.id);
            }
        }
        self.put_paused_together(&remembered)?;
        Ok(remembered)
    }

    /// Resume the subscriptions "pause all" paused. One that was resumed
    /// or paused by hand since then is left as it is. Returns how many
    /// were resumed.
    pub fn resume_all_subscriptions(&self) -> Result<u64> {
        let ids = self.subscriptions_paused_together()?;
        for id in &ids {
            self.modify_subscription(*id, |s| s.paused = false)?;
        }
        self.put_paused_together(&[])?;
        Ok(ids.len() as u64)
    }

    /// Pause or resume one subscription by hand: it is then no longer one
    /// of those "pause all" paused, whatever happens to the rest.
    pub fn set_subscription_paused(&self, id: u64, paused: bool) -> Result<SubscriptionInfo> {
        let s = self.modify_subscription(id, |s| s.paused = paused)?;
        self.forget_paused_together(id)?;
        Ok(s)
    }

    fn forget_paused_together(&self, id: u64) -> Result<()> {
        let ids = self.subscriptions_paused_together()?;
        if ids.contains(&id) {
            let rest: Vec<u64> = ids.into_iter().filter(|x| *x != id).collect();
            self.put_paused_together(&rest)?;
        }
        Ok(())
    }

    pub fn delete_subscription(&self, id: u64) -> Result<bool> {
        let mut w = self.store.write()?;
        let r = w.delete_subscription(id)?;
        w.commit()?;
        if r {
            self.emit(Change::SubscriptionChanged { id });
        }
        Ok(r)
    }

    pub fn subscription_seen_urls(&self, id: u64) -> Result<Vec<String>> {
        Ok(self.store.read()?.subscription_seen_urls(id)?)
    }

    pub fn mark_subscription_seen(&self, id: u64, urls: &[String]) -> Result<u64> {
        if urls.is_empty() {
            return Ok(0);
        }
        let mut w = self.store.write()?;
        let n = w.mark_subscription_seen(id, urls, now_ms())?;
        w.commit()?;
        Ok(n)
    }

    /// Record the start of a check in a subscription's history.
    pub fn subscription_run_started(
        &self,
        id: u64,
        query_index: u32,
        job_id: u64,
    ) -> Result<SubscriptionInfo> {
        let now = now_ms();
        self.modify_subscription(id, |s| {
            let text = s
                .queries
                .get(query_index as usize)
                .map(|q| q.text.clone())
                .unwrap_or_default();
            let period = if s.check_period_secs > 0 {
                s.check_period_secs
            } else {
                NEVER_FASTER_THAN_SECS
            };
            if let Some(q) = s.queries.get_mut(query_index as usize) {
                q.last_check_ms = Some(now);
                q.next_check_ms = Some(now + period * 1000);
                q.last_job_id = Some(job_id);
                q.last_status = "running".into();
                q.dead = false;
            }
            s.history.insert(
                0,
                SubscriptionRun {
                    started_ms: now,
                    finished_ms: None,
                    query: text,
                    job_id,
                    new_files: 0,
                    status: "running".into(),
                    error: None,
                    cleared: false,
                },
            );
        })
    }

    /// Record the end of a check: how many files it added, its outcome and,
    /// when it failed, why.
    pub fn subscription_run_finished(
        &self,
        id: u64,
        query_index: u32,
        job_id: u64,
        new_files: u32,
        status: &str,
        error: Option<&str>,
    ) -> Result<SubscriptionInfo> {
        let now = now_ms();
        let seen = self.store.read()?.subscription_seen_count(id)?;
        self.modify_subscription(id, |s| {
            if let Some(run) = s.history.iter_mut().find(|r| r.job_id == job_id) {
                run.finished_ms = Some(now);
                run.new_files = new_files;
                run.status = status.to_string();
                run.error = error.map(String::from);
            }
            let text = s
                .queries
                .get(query_index as usize)
                .map(|q| q.text.clone())
                .unwrap_or_default();
            let (files, window_secs) = velocity(s, &text, now);
            let fixed = s.check_period_secs;
            if let Some(q) = s.queries.get_mut(query_index as usize) {
                q.last_new_files = new_files;
                if new_files > 0 {
                    q.last_new_file_ms = Some(now);
                }
                q.last_status = status.to_string();
                q.seen = seen;
                q.velocity_files = files;
                q.velocity_window_secs = window_secs;
                if status == "done" {
                    // Dead: a whole death window with nothing new. Only a
                    // "check now" brings it back.
                    q.dead = files == 0 && window_secs >= DEATH_WINDOW_SECS;
                    let period = if fixed > 0 {
                        fixed
                    } else {
                        auto_period(files, window_secs)
                    };
                    q.next_check_ms = if q.dead {
                        None
                    } else {
                        Some(now + period * 1000)
                    };
                }
            }
        })
    }

    /// A check that could not even be queued (its downloader is gone, its
    /// query makes no url): recorded as a failed check with the reason, so
    /// the page says why instead of sitting on "next check now", and tried
    /// again in an hour.
    pub fn subscription_check_not_started(&self, id: u64, query_index: u32, error: &str) -> Result<SubscriptionInfo> {
        let now = now_ms();
        self.modify_subscription(id, |s| {
            let Some(q) = s.queries.get_mut(query_index as usize) else { return };
            q.last_check_ms = Some(now);
            q.next_check_ms = Some(now + 3600 * 1000);
            q.last_status = "failed".into();
            q.last_new_files = 0;
            let text = q.text.clone();
            s.history.insert(
                0,
                SubscriptionRun {
                    started_ms: now,
                    finished_ms: Some(now),
                    query: text,
                    job_id: 0,
                    new_files: 0,
                    status: "failed".into(),
                    error: Some(error.to_string()),
                    cleared: false,
                },
            );
            s.history.truncate(200);
        })
    }

    /// Clear failed checks from "needs attention": the one that started
    /// at `started_ms`, or all of the subscription's.
    pub fn clear_subscription_failures(&self, id: u64, started_ms: Option<u64>) -> Result<SubscriptionInfo> {
        self.modify_subscription(id, |s| {
            for r in s.history.iter_mut().filter(|r| r.status == "failed" && started_ms.is_none_or(|t| r.started_ms == t)) {
                r.cleared = true;
            }
        })
    }

    /// Is this query still behind: did its last check that ended stop for
    /// bandwidth, with posts left to get? The next check then reads on
    /// past pages it has seen instead of taking them for the end. Checks
    /// that failed or were cancelled in between do not change the answer.
    pub fn subscription_behind(&self, id: u64, query_index: u32) -> Result<bool> {
        let s = self.subscription(id)?;
        let Some(q) = s.queries.get(query_index as usize) else { return Ok(false) };
        // history is newest first
        Ok(s.history.iter().filter(|r| r.query == q.text).find(|r| r.status == "done" || r.status == "bandwidth").is_some_and(|r| r.status == "bandwidth"))
    }

    /// A check that stopped early for bandwidth: what it got so far counts,
    /// and the query tries again once the wait is over (five minutes at
    /// least), without touching the velocity or the death clock.
    pub fn subscription_run_deferred(
        &self,
        id: u64,
        query_index: u32,
        job_id: u64,
        new_files: u32,
        wait_secs: u64,
        note: &str,
    ) -> Result<SubscriptionInfo> {
        let now = now_ms();
        let seen = self.store.read()?.subscription_seen_count(id)?;
        self.modify_subscription(id, |s| {
            if let Some(run) = s.history.iter_mut().find(|r| r.job_id == job_id) {
                run.finished_ms = Some(now);
                run.new_files = new_files;
                run.status = "bandwidth".into();
                run.error = Some(note.to_string());
            }
            if let Some(q) = s.queries.get_mut(query_index as usize) {
                q.last_new_files = new_files;
                if new_files > 0 {
                    q.last_new_file_ms = Some(now);
                }
                q.last_status = "bandwidth".into();
                q.seen = seen;
                q.dead = false;
                q.next_check_ms = Some(now + wait_secs.max(300) * 1000);
            }
        })
    }

    /// Put off a query's next check until `at_ms` (its site's daily
    /// allowance for the query is used up until then).
    pub fn subscription_query_later(&self, id: u64, query_index: u32, at_ms: u64) -> Result<SubscriptionInfo> {
        self.modify_subscription(id, |s| {
            if let Some(q) = s.queries.get_mut(query_index as usize) {
                q.next_check_ms = Some(at_ms);
            }
        })
    }

    /// Files a job produced (added or already present), for `system:job=`.
    pub fn job_file_bitmap(&self, job: u64) -> Result<RoaringBitmap> {
        let read = self.store.read()?;
        let total = read.job(job)?.map(|j| j.total).unwrap_or(0);
        let mut bm = RoaringBitmap::new();
        for (_, item) in read.job_items(job, 0, total as usize)? {
            if let Some(f) = item.file_id {
                bm.insert(FileId::new(f).raw());
            }
        }
        Ok(bm)
    }
}

fn validate(body: &SubscriptionBody) -> Result<()> {
    if body.name.trim().is_empty() {
        return Err(LibraryError::Invalid("a subscription needs a name".into()));
    }
    if body.gug.trim().is_empty() {
        return Err(LibraryError::Invalid(
            "a subscription needs a gallery url generator".into(),
        ));
    }
    if body.check_period_secs > 0 && body.check_period_secs < 60 {
        return Err(LibraryError::Invalid(
            "the check period is at least a minute, or 0 for automatic".into(),
        ));
    }
    Ok(())
}

/// A fixed period, or 0 for automatic.
fn period_of(body: &SubscriptionBody) -> u64 {
    body.check_period_secs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pausing_all_remembers_what_ran_and_leaves_alone_what_was_changed_by_hand() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        let make = |name: &str, paused: bool, query_paused: bool| {
            lib.create_subscription(&SubscriptionBody {
                name: name.into(),
                gug: "any".into(),
                queries: vec![hyrust_api_types::QueryBody { text: name.into(), paused: query_paused, ..Default::default() }],
                check_period_secs: 3600,
                initial_file_limit: 0,
                periodic_file_limit: 0,
                paused,
                params: Default::default(),
            })
            .unwrap()
            .id
        };
        let (a, b, c, was_paused) = (make("a", false, true), make("b", false, false), make("c", false, false), make("d", true, false));
        let paused = |id| lib.subscription(id).unwrap().paused;

        let mut together = lib.pause_all_subscriptions().unwrap();
        together.sort_unstable();
        assert_eq!(together, vec![a, b, c]);
        assert!(paused(a) && paused(b) && paused(c) && paused(was_paused));

        // b is resumed by hand, c resumed and paused again by hand
        lib.set_subscription_paused(b, false).unwrap();
        lib.set_subscription_paused(c, false).unwrap();
        lib.set_subscription_paused(c, true).unwrap();
        assert_eq!(lib.subscriptions_paused_together().unwrap(), vec![a]);

        assert_eq!(lib.resume_all_subscriptions().unwrap(), 1);
        // a runs again with its query still paused; b as left; c and the one paused before stay paused
        assert!(!paused(a) && !paused(b) && paused(c) && paused(was_paused));
        assert!(lib.subscription(a).unwrap().queries[0].paused);
        assert!(lib.subscriptions_paused_together().unwrap().is_empty());
        assert_eq!(lib.resume_all_subscriptions().unwrap(), 0);
    }

    #[test]
    fn automatic_period_follows_the_pace_of_new_files() {
        let day = 24 * 3600;
        // Nothing found: the slowest pace.
        assert_eq!(auto_period(0, 90 * day), NEVER_SLOWER_THAN_SECS);
        // A file a day: five days between checks.
        assert_eq!(auto_period(90, 90 * day), 5 * day);
        // A flood: never faster than daily.
        assert_eq!(auto_period(5000, 90 * day), day);
        // A trickle: never slower than monthly.
        assert_eq!(auto_period(1, 90 * day), 30 * day);
    }

    #[test]
    fn velocity_counts_recent_runs_over_the_query_life() {
        let now = 1_700_000_000_000u64;
        let day = 24 * 3600 * 1000u64;
        let run = |started: u64, files: u32| SubscriptionRun {
            started_ms: started,
            finished_ms: Some(started + 1000),
            query: "q".into(),
            job_id: started,
            new_files: files,
            status: "done".into(),
            error: None,
            cleared: false,
        };
        let mut s = SubscriptionInfo {
            history: vec![
                run(now - 2 * day, 3),
                run(now - 10 * day, 4),
                run(now - 200 * day, 50),
            ],
            ..Default::default()
        };
        let (files, window) = velocity(&s, "q", now);
        assert_eq!(files, 7, "the run outside the window does not count");
        assert_eq!(
            window, DEATH_WINDOW_SECS,
            "an old query uses the full window"
        );
        s.history = vec![run(now - 2 * day, 3)];
        let (files, window) = velocity(&s, "q", now);
        assert_eq!(
            (files, window),
            (3, 2 * 24 * 3600),
            "a young query uses its own life"
        );
        assert_eq!(
            velocity(&s, "other", now),
            (0, 1),
            "no runs: nothing over no time (clamped to a second)"
        );
    }
}
