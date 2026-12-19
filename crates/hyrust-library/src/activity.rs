//! Time series for the statistics page.
//!
//! Imports come from each file's domain entry time, trashing and purging
//! from the deletion records, and tag activity from the mapping log, which
//! is append-only with increasing timestamps so a bucket boundary is a
//! binary search rather than a scan of millions of events.

use std::collections::BTreeMap;

use hyrust_api_types::{BytesByKind, ContentGrowth, ContentStats, GrowthPoint, LibraryActivity, NameCount, TimelineSeries};
use hyrust_core::{MimeGroup, now_ms};

use crate::{Library, Result};

pub const DAY_MS: u64 = 86_400_000;
const MAX_DAYS: u32 = 3660;

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// (year, month, day) to days since 1970-01-01.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// First millisecond of the month containing `ms`.
pub fn month_start_ms(ms: u64) -> u64 {
    let (y, m, _) = civil_from_days((ms / DAY_MS) as i64);
    days_from_civil(y, m, 1) as u64 * DAY_MS
}

fn next_month_ms(ms: u64) -> u64 {
    let (y, m, _) = civil_from_days((ms / DAY_MS) as i64);
    let (y, m) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    days_from_civil(y, m, 1) as u64 * DAY_MS
}

struct Daily {
    from_ms: u64,
    days: u32,
    values: Vec<u64>,
}

impl Daily {
    fn new(from_ms: u64, days: u32) -> Self {
        Self {
            from_ms,
            days,
            values: vec![0; days as usize],
        }
    }

    fn add(&mut self, ts: u64) {
        if ts >= self.from_ms {
            let i = ((ts - self.from_ms) / DAY_MS) as usize;
            if i < self.days as usize {
                self.values[i] += 1;
            }
        }
    }

    fn series(self, name: &str) -> TimelineSeries {
        TimelineSeries {
            name: name.to_string(),
            values: self.values,
        }
    }
}

/// A breakdown's rows, most first; the same count by name.
pub(crate) fn most_first(counts: BTreeMap<String, u64>) -> Vec<NameCount> {
    let mut rows: Vec<NameCount> = counts.into_iter().map(|(name, count)| NameCount { name, count }).collect();
    rows.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    rows
}

impl Library {
    /// The games and stories a caller may see, put beside the files'
    /// figures: what each holds, how many were added each day of the
    /// activity's days, and how many there were month by month.
    pub fn with_content(&self, mut activity: LibraryActivity, hidden: &[String]) -> Result<LibraryActivity> {
        let (games, games_added) = self.game_stats(hidden)?;
        let (stories, stories_added) = self.story_stats(hidden)?;
        let mut by_month: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
        let mut daily = [Daily::new(activity.from_ms, activity.days), Daily::new(activity.from_ms, activity.days)];
        for (which, added) in [&games_added, &stories_added].into_iter().enumerate() {
            for &at in added {
                daily[which].add(at);
                let month = by_month.entry(month_start_ms(at)).or_default();
                if which == 0 { month.0 += 1 } else { month.1 += 1 }
            }
        }
        // one point a month from the first to now, the months with nothing added included
        let mut growth = Vec::new();
        if let Some(&first) = by_month.keys().next() {
            let (mut m, last) = (first, month_start_ms(now_ms()));
            let (mut g, mut s) = (0u64, 0u64);
            while m <= last {
                let (dg, ds) = by_month.get(&m).copied().unwrap_or_default();
                (g, s) = (g + dg, s + ds);
                growth.push(ContentGrowth { month_ms: m, games: g, stories: s });
                m = next_month_ms(m);
            }
        }
        let [g, s] = daily;
        activity.daily.push(g.series("games_added"));
        activity.daily.push(s.series("stories_added"));
        activity.content = Some(ContentStats { games, stories, growth });
        Ok(activity)
    }

    /// Count mapping-log events with a timestamp before `ts`, by binary
    /// search over the sequence numbers.
    fn mapping_events_before(&self, ts: u64) -> Result<u64> {
        let read = self.store.read()?;
        let Some((first, last)) = read.mapping_log_bounds()? else {
            return Ok(0);
        };
        let (mut lo, mut hi) = (first, last + 1);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let at = read
                .mapping_events(mid, 1)?
                .first()
                .map(|e| e.timestamp_ms)
                .unwrap_or(u64::MAX);
            if at < ts {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Ok(lo - first)
    }

    /// What happened per day over the last `days` days, plus lifetime
    /// growth and storage figures.
    pub fn activity(&self, days: u32) -> Result<LibraryActivity> {
        let days = days.clamp(1, MAX_DAYS);
        let now = now_ms();
        let today = now - now % DAY_MS;
        let from_ms = today - DAY_MS * (days as u64 - 1);

        let read = self.store.read()?;
        let my_files = self.my_files()?.id;
        let trash = self.trash_service()?.id;
        // storage counts what is on disk: files in my files or the trash,
        // not the records Hydrus keeps of files deleted for good
        let held = read.domain_bitmap(my_files)? | read.domain_bitmap(trash)?;

        let mut imported = Daily::new(from_ms, days);
        let mut growth: BTreeMap<u64, u64> = BTreeMap::new();
        let mut bytes_total = 0u64;
        let mut largest = 0u64;
        let mut by_kind: BTreeMap<&'static str, (u64, u64)> = BTreeMap::new();
        let (mut oldest, mut newest) = (None::<u64>, None::<u64>);
        for f in read.all_files()? {
            let t = f.meta.import_time_ms;
            imported.add(t);
            *growth.entry(month_start_ms(t)).or_default() += 1;
            oldest = Some(oldest.map_or(t, |o: u64| o.min(t)));
            newest = Some(newest.map_or(t, |n: u64| n.max(t)));
            if !held.contains(f.id.raw()) {
                continue;
            }
            bytes_total += f.meta.size;
            largest = largest.max(f.meta.size);
            let kind = match f.meta.mime.group() {
                MimeGroup::Image => "image",
                MimeGroup::Animation => "animation",
                MimeGroup::Video => "video",
                MimeGroup::Audio => "audio",
                _ => "other",
            };
            let e = by_kind.entry(kind).or_default();
            e.0 += 1;
            e.1 += f.meta.size;
        }

        let mut trashed = Daily::new(from_ms, days);
        let mut purged = Daily::new(from_ms, days);
        let mut deletions = 0u64;
        for (service, _, rec) in read.deletion_records()? {
            deletions += 1;
            if service == my_files {
                trashed.add(rec.deleted_at_ms);
            } else if service == trash {
                purged.add(rec.deleted_at_ms);
            }
        }
        drop(read);

        let mut tag_events = Daily::new(from_ms, days);
        if self.store.read()?.mapping_log_bounds()?.is_some() {
            let mut prev = self.mapping_events_before(from_ms)?;
            for i in 0..days as usize {
                let end = from_ms + DAY_MS * (i as u64 + 1);
                let upto = self.mapping_events_before(end)?;
                tag_events.values[i] = upto.saturating_sub(prev);
                prev = upto;
            }
        }

        // Growth: one point per month from the first import to now, months
        // without imports included so the line is honest.
        let mut points = Vec::new();
        if let (Some(first), Some(_)) = (oldest, newest) {
            let mut m = month_start_ms(first);
            let last = month_start_ms(now);
            let mut cumulative = 0u64;
            while m <= last {
                let n = growth.get(&m).copied().unwrap_or(0);
                cumulative += n;
                points.push(GrowthPoint {
                    month_ms: m,
                    imported: n,
                    cumulative,
                });
                m = next_month_ms(m);
            }
        }

        let read = self.store.read()?;
        let mut bytes_by_kind: Vec<BytesByKind> = by_kind
            .into_iter()
            .map(|(name, (files, bytes))| BytesByKind {
                name: name.to_string(),
                files,
                bytes,
            })
            .collect();
        bytes_by_kind.sort_by_key(|b| std::cmp::Reverse(b.bytes));
        Ok(LibraryActivity {
            from_ms,
            bucket_ms: DAY_MS,
            days,
            daily: vec![
                imported.series("imported"),
                trashed.series("trashed"),
                purged.series("purged"),
                tag_events.series("tag_events"),
            ],
            growth: points,
            bytes_total,
            bytes_by_kind,
            largest_file_bytes: largest,
            oldest_import_ms: oldest,
            newest_import_ms: newest,
            files_with_urls: read.files_with_urls_count()?,
            files_with_notes: read.files_with_notes_count()?,
            ratings: read.rating_count()?,
            deletions,
            duplicate_groups: read.duplicate_group_count()?,
            subscriptions: read.subscriptions()?.len() as u64,
            jobs: read.jobs()?.len() as u64,
            pages: read.pages()?.len() as u64,
            content: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for days in [-1000i64, 0, 1, 59, 365, 19_000, 20_789, 30_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_358), (2023, 1, 1));
    }

    #[test]
    fn month_boundaries() {
        let jan_15_2024 = 19_737 * DAY_MS + 5 * 3_600_000;
        assert_eq!(month_start_ms(jan_15_2024), 19_723 * DAY_MS);
        assert_eq!(next_month_ms(jan_15_2024), 19_754 * DAY_MS);
        let dec = days_from_civil(2024, 12, 20) as u64 * DAY_MS;
        assert_eq!(
            next_month_ms(dec),
            days_from_civil(2025, 1, 1) as u64 * DAY_MS
        );
    }
}
