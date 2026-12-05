//! Bandwidth accounting the way Hydrus does it: every request is counted
//! against a few contexts (everything, the domain, the subscription that
//! asked), each context has rules (so many requests or bytes per window),
//! and a request waits for the rules to allow it, or is refused with an
//! estimate when the wait is long. Usage is kept in one-minute buckets over
//! a day and written to a small file so a restart does not forget today.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// So many requests and bytes per window; None for no cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub window_secs: u64,
    pub max_requests: Option<u64>,
    pub max_bytes: Option<u64>,
}

impl Rule {
    pub const fn per_day(max_requests: Option<u64>, max_bytes: Option<u64>) -> Self {
        Self { window_secs: 86_400, max_requests, max_bytes }
    }
}

/// Usage of one context in one-minute buckets, newest last.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Usage {
    /// (minute since the epoch, requests, bytes)
    buckets: Vec<(u64, u64, u64)>,
}

const KEEP_SECS: u64 = 86_400 + 60;

impl Usage {
    fn record(&mut self, now_secs: u64, requests: u64, bytes: u64) {
        let minute = now_secs / 60;
        match self.buckets.last_mut() {
            Some(b) if b.0 == minute => {
                b.1 += requests;
                b.2 += bytes;
            }
            _ => self.buckets.push((minute, requests, bytes)),
        }
        self.prune(now_secs);
    }

    fn prune(&mut self, now_secs: u64) {
        let oldest = now_secs.saturating_sub(KEEP_SECS) / 60;
        self.buckets.retain(|b| b.0 >= oldest);
    }

    /// Requests and bytes within the last `window_secs`.
    pub fn within(&self, now_secs: u64, window_secs: u64) -> (u64, u64) {
        let from = now_secs.saturating_sub(window_secs) / 60;
        self.buckets.iter().filter(|b| b.0 >= from).fold((0, 0), |(r, by), b| (r + b.1, by + b.2))
    }

    /// How long until enough usage has left the window for `requests` more
    /// requests and `bytes` more bytes to fit under the rule. Zero when
    /// they fit now. With `bytes` 0 the byte rule only asks that the cap is
    /// not spent yet: a request's size is unknown until it lands, so the
    /// one that crosses the line is allowed and the next waits (Hydrus does
    /// the same).
    fn wait_for(&self, now_secs: u64, rule: &Rule, requests: u64, bytes: u64) -> Duration {
        let from = now_secs.saturating_sub(rule.window_secs) / 60;
        let (mut used_r, mut used_b) = self.within(now_secs, rule.window_secs);
        let fits = |r: u64, b: u64| {
            rule.max_requests.is_none_or(|m| r + requests <= m) && rule.max_bytes.is_none_or(|m| if bytes == 0 { b < m } else { b + bytes <= m })
        };
        if fits(used_r, used_b) {
            return Duration::ZERO;
        }
        // Drop buckets oldest first until it fits; the wait is until that
        // bucket leaves the window.
        for b in self.buckets.iter().filter(|b| b.0 >= from) {
            used_r = used_r.saturating_sub(b.1);
            used_b = used_b.saturating_sub(b.2);
            if fits(used_r, used_b) {
                let leaves_at = (b.0 + 1) * 60 + rule.window_secs;
                return Duration::from_secs(leaves_at.saturating_sub(now_secs).max(1));
            }
        }
        Duration::from_secs(rule.window_secs)
    }
}

/// Why a request may not start yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wait {
    pub context: String,
    pub wait: Duration,
}

/// Every context's usage, with the rules that apply to each.
#[derive(Debug, Default)]
pub struct Tracker {
    usage: HashMap<String, Usage>,
    path: Option<PathBuf>,
    last_save: Option<u64>,
    dirty: bool,
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Tracker {
    /// A tracker that remembers across restarts through `path`.
    pub fn load(path: Option<PathBuf>) -> Self {
        let mut usage = HashMap::new();
        if let Some(p) = &path
            && let Ok(text) = std::fs::read_to_string(p)
            && let Ok(saved) = serde_json::from_str::<HashMap<String, Usage>>(&text)
        {
            usage = saved;
        }
        let now = now_secs();
        for u in usage.values_mut() {
            u.prune(now);
        }
        Self { usage, path, last_save: None, dirty: false }
    }

    /// The longest wait any of `contexts` demands, or None when the
    /// request may start now.
    pub fn wait(&self, now_secs: u64, contexts: &[(String, Vec<Rule>)], requests: u64, bytes: u64) -> Option<Wait> {
        let mut worst: Option<Wait> = None;
        for (name, rules) in contexts {
            let Some(u) = self.usage.get(name) else {
                continue;
            };
            for rule in rules {
                let w = u.wait_for(now_secs, rule, requests, bytes);
                if !w.is_zero() && worst.as_ref().is_none_or(|x| w > x.wait) {
                    worst = Some(Wait { context: name.clone(), wait: w });
                }
            }
        }
        worst
    }

    pub fn record(&mut self, now_secs: u64, contexts: &[String], requests: u64, bytes: u64) {
        for name in contexts {
            self.usage.entry(name.clone()).or_default().record(now_secs, requests, bytes);
        }
        self.dirty = true;
        self.maybe_save(now_secs);
    }

    pub fn usage(&self, context: &str, now_secs: u64, window_secs: u64) -> (u64, u64) {
        self.usage.get(context).map(|u| u.within(now_secs, window_secs)).unwrap_or((0, 0))
    }

    /// Context names with any usage in the last day.
    pub fn contexts(&self, now_secs: u64) -> Vec<String> {
        let mut out: Vec<String> = self.usage.iter().filter(|(_, u)| u.within(now_secs, 86_400) != (0, 0)).map(|(k, _)| k.clone()).collect();
        out.sort();
        out
    }

    /// Write at most every half minute; a crash loses that much.
    fn maybe_save(&mut self, now_secs: u64) {
        if !self.dirty || self.path.is_none() {
            return;
        }
        if self.last_save.is_some_and(|t| now_secs < t + 30) {
            return;
        }
        self.save(now_secs);
    }

    pub fn save(&mut self, now_secs: u64) {
        let Some(p) = &self.path else {
            return;
        };
        if let Ok(text) = serde_json::to_string(&self.usage) {
            let tmp = p.with_extension("json.tmp");
            if std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, p)).is_ok() {
                self.last_save = Some(now_secs);
                self.dirty = false;
            }
        }
    }
}

/// The domain contexts a host counts against: the host itself and its
/// registrable parent (`static1.e621.net` shares `e621.net`'s budget).
pub fn domain_contexts(host: &str) -> Vec<String> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return Vec::new();
    }
    let labels: Vec<&str> = host.split('.').collect();
    let mut out = vec![format!("domain:{host}")];
    if labels.len() > 2 {
        let parent = labels[labels.len() - 2..].join(".");
        out.push(format!("domain:{parent}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_counts_within_the_window_and_says_how_long_to_wait() {
        let mut u = Usage::default();
        let t0 = 1_000_000 * 60; // on a minute boundary
        u.record(t0, 1, 500);
        u.record(t0 + 30, 1, 500);
        u.record(t0 + 3600, 1, 100);
        assert_eq!(u.within(t0 + 3600, 86_400), (3, 1100));
        assert_eq!(u.within(t0 + 3600, 60), (1, 100), "only the newest minute");
        let rule = Rule::per_day(Some(3), None);
        assert_eq!(u.wait_for(t0 + 3600, &rule, 1, 0), Duration::from_secs(86_400 - 3600 + 60), "until the first minute leaves the day");
        assert_eq!(u.wait_for(t0 + 3600, &Rule::per_day(Some(10), None), 1, 0), Duration::ZERO);
        let bytes = Rule::per_day(None, Some(1000));
        assert!(u.wait_for(t0 + 3600, &bytes, 1, 0).as_secs() > 0, "1100 of 1000 bytes used");
        assert_eq!(u.wait_for(t0 + 3600, &Rule::per_day(None, Some(1200)), 1, 0), Duration::ZERO, "under the cap: the next one may go");
        assert_eq!(u.wait_for(t0 + 3600 + 86_400, &bytes, 1, 0), Duration::ZERO, "a day later it is free again");
    }

    #[test]
    fn tracker_takes_the_worst_context_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usage.json");
        let mut t = Tracker::load(Some(path.clone()));
        let now = now_secs();
        let ctx = |name: &str, r: Rule| (name.to_string(), vec![r]);
        let names = vec!["global".to_string(), "domain:e621.net".to_string()];
        t.record(now, &names, 2, 10);
        assert!(t.wait(now, &[ctx("global", Rule::per_day(Some(5), None)), ctx("domain:e621.net", Rule::per_day(Some(2), None))], 1, 0).is_some_and(|w| w.context == "domain:e621.net"));
        assert!(t.wait(now, &[ctx("global", Rule::per_day(Some(5), None))], 1, 0).is_none());
        t.save(now);
        let again = Tracker::load(Some(path));
        assert_eq!(again.usage("domain:e621.net", now, 3600), (2, 10));
        assert_eq!(again.contexts(now), vec!["domain:e621.net".to_string(), "global".to_string()]);
    }

    #[test]
    fn hosts_share_their_parent_domain() {
        assert_eq!(domain_contexts("static1.e621.net"), vec!["domain:static1.e621.net", "domain:e621.net"]);
        assert_eq!(domain_contexts("e621.net"), vec!["domain:e621.net"]);
        assert!(domain_contexts("").is_empty());
    }
}
