//! Query model and the text syntax the CLI and API accept.
//!
//! Terms:
//! * `tag` or `namespace:tag`: the file carries the tag.
//! * `-term`: negation of any term.
//! * `namespace:*`: any tag in the namespace.
//! * `sam*`, `character:s*s`: wildcard on the subtag or the full tag.
//! * `system:filetype=jpg,png,video`: mime or mime group filter.
//! * `system:inbox`, `system:archive`.
//! * `system:size>10mb`, `system:width>=1920`, `system:height<800`,
//!   `system:duration>5s`, `system:frames>1`, `system:imported<7d` (within the
//!   last seven days), `system:imported>30d` (older than thirty days),
//!   `system:imported>=2026-08-15` (on or after that day, UTC),
//!   `system:imported<2026-08-15` (before it), `system:imported=2026-08-15`
//!   (during it).
//! * `system:has audio`, `system:no audio`.
//! * `system:everything`.

use hyrust_core::{Mime, MimeGroup, NumericField, ServiceId, Tag, TagError, now_ms};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum QueryError {
    #[error("empty search term")]
    Empty,
    #[error("{0:?} looks like a command-line option; options must come before search terms")]
    OptionAfterTerms(String),
    #[error(transparent)]
    Tag(#[from] TagError),
    #[error("unknown system predicate {0:?}")]
    UnknownSystem(String),
    #[error("unknown filetype {0:?}")]
    UnknownFiletype(String),
    #[error("bad number in {0:?}")]
    BadNumber(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SystemPredicate {
    Mime(Vec<Mime>),
    Inbox,
    Archive,
    HasAudio(bool),
    /// `field` within `[min, max]`, both inclusive and optional.
    Range {
        field: NumericField,
        min: Option<u64>,
        max: Option<u64>,
    },
    Everything,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Predicate {
    Tag(Tag),
    Namespace(String),
    Wildcard(String),
    Not(Box<Predicate>),
    And(Vec<Predicate>),
    Or(Vec<Predicate>),
    System(SystemPredicate),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub file_domain: ServiceId,
    /// `None` searches every tag service ("all known tags"), as Hydrus does
    /// by default.
    pub tag_domain: Option<ServiceId>,
    /// Implicitly ANDed.
    pub predicates: Vec<Predicate>,
}

pub fn parse_terms<S: AsRef<str>>(terms: &[S]) -> Result<Vec<Predicate>, QueryError> {
    terms.iter().map(|t| parse_term(t.as_ref())).collect()
}

pub fn parse_term(term: &str) -> Result<Predicate, QueryError> {
    let t = term.trim();
    if t.is_empty() {
        return Err(QueryError::Empty);
    }
    if t.starts_with("--") {
        return Err(QueryError::OptionAfterTerms(t.to_string()));
    }
    if let Some(rest) = t.strip_prefix('-') {
        return Ok(Predicate::Not(Box::new(parse_term(rest)?)));
    }
    if let Some(rest) = t.strip_prefix("system:") {
        return parse_system(rest).map(Predicate::System);
    }
    if let Some(ns) = t.strip_suffix(":*")
        && !ns.contains(':')
        && !ns.contains('*')
        && !ns.is_empty()
    {
        return Ok(Predicate::Namespace(ns.trim().to_lowercase()));
    }
    if t.contains('*') {
        return Ok(Predicate::Wildcard(t.to_lowercase()));
    }
    Ok(Predicate::Tag(Tag::parse(t)?))
}

/// Resolve user filetype names (`jpg`, `image/png`, `video`) to concrete mimes.
pub fn mimes_from_names(names: &[&str]) -> Result<Vec<Mime>, QueryError> {
    let mut out = Vec::new();
    for raw in names {
        let name = raw.trim();
        if let Some(group) = MimeGroup::from_name(name) {
            out.extend(Mime::ALL.iter().copied().filter(|m| m.group() == group));
        } else if let Some(m) = Mime::from_extension(name).or_else(|| Mime::from_mime_type(name)) {
            out.push(m);
        } else {
            return Err(QueryError::UnknownFiletype(name.to_string()));
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn parse_system(raw: &str) -> Result<SystemPredicate, QueryError> {
    let s = raw.trim().to_lowercase();
    match s.as_str() {
        "everything" => return Ok(SystemPredicate::Everything),
        "inbox" => return Ok(SystemPredicate::Inbox),
        "archive" | "archived" => return Ok(SystemPredicate::Archive),
        "has audio" | "has_audio" => return Ok(SystemPredicate::HasAudio(true)),
        "no audio" | "no_audio" => return Ok(SystemPredicate::HasAudio(false)),
        _ => {}
    }
    if let Some(list) = s
        .strip_prefix("filetype=")
        .or_else(|| s.strip_prefix("mime="))
    {
        let names: Vec<&str> = list
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .collect();
        return Ok(SystemPredicate::Mime(mimes_from_names(&names)?));
    }

    // `<field> <op> <value>`
    let op_at = s
        .find(['<', '>', '='])
        .ok_or_else(|| QueryError::UnknownSystem(raw.to_string()))?;
    let field = NumericField::parse(&s[..op_at])
        .ok_or_else(|| QueryError::UnknownSystem(raw.to_string()))?;
    let rest = &s[op_at..];
    let (op, value_text) = if let Some(v) = rest.strip_prefix(">=") {
        (Cmp::Ge, v)
    } else if let Some(v) = rest.strip_prefix("<=") {
        (Cmp::Le, v)
    } else if let Some(v) = rest.strip_prefix('>') {
        (Cmp::Gt, v)
    } else if let Some(v) = rest.strip_prefix('<') {
        (Cmp::Lt, v)
    } else if let Some(v) = rest.strip_prefix("==").or_else(|| rest.strip_prefix('=')) {
        (Cmp::Eq, v)
    } else {
        return Err(QueryError::UnknownSystem(raw.to_string()));
    };
    let bad = || QueryError::BadNumber(raw.to_string());
    let value = match field {
        NumericField::Size => parse_size(value_text).ok_or_else(bad)?,
        NumericField::Duration => parse_duration_ms(value_text).ok_or_else(bad)?,
        NumericField::ImportTime if parse_date_ms(value_text).is_some() => {
            // A calendar date compares as a time, the way it reads.
            let day = parse_date_ms(value_text).ok_or_else(bad)?;
            let next = day + 86_400_000;
            let (min, max) = match op {
                Cmp::Ge => (Some(day), None),
                Cmp::Gt => (Some(next), None),
                Cmp::Lt => (None, Some(day.saturating_sub(1))),
                Cmp::Le => (None, Some(next - 1)),
                Cmp::Eq => (Some(day), Some(next - 1)),
            };
            return Ok(SystemPredicate::Range { field, min, max });
        }
        NumericField::ImportTime => {
            // "imported<7d" means within the last seven days, so the comparison
            // direction flips: an age threshold becomes an absolute time.
            let age_ms = parse_duration_ms(value_text).ok_or_else(bad)?;
            let cutoff = now_ms().saturating_sub(age_ms);
            return Ok(match op {
                Cmp::Lt | Cmp::Le => SystemPredicate::Range {
                    field,
                    min: Some(cutoff),
                    max: None,
                },
                Cmp::Gt | Cmp::Ge => SystemPredicate::Range {
                    field,
                    min: None,
                    max: Some(cutoff),
                },
                Cmp::Eq => SystemPredicate::Range {
                    field,
                    min: Some(cutoff),
                    max: Some(cutoff),
                },
            });
        }
        NumericField::Width | NumericField::Height | NumericField::NumFrames => {
            value_text.trim().parse::<u64>().ok().ok_or_else(bad)?
        }
    };
    Ok(match op {
        Cmp::Ge => SystemPredicate::Range {
            field,
            min: Some(value),
            max: None,
        },
        Cmp::Gt => SystemPredicate::Range {
            field,
            min: Some(value.saturating_add(1)),
            max: None,
        },
        Cmp::Le => SystemPredicate::Range {
            field,
            min: None,
            max: Some(value),
        },
        Cmp::Lt => SystemPredicate::Range {
            field,
            min: None,
            max: Some(value.saturating_sub(1)),
        },
        Cmp::Eq => SystemPredicate::Range {
            field,
            min: Some(value),
            max: Some(value),
        },
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cmp {
    Ge,
    Gt,
    Le,
    Lt,
    Eq,
}

fn split_number_unit(s: &str) -> Option<(f64, String)> {
    let s = s.trim().to_lowercase();
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let value: f64 = num.parse().ok()?;
    Some((value, unit.trim().to_string()))
}

/// Parse `123`, `10kb`, `2.5mb`, `1gb`, `4k`.
pub fn parse_size(s: &str) -> Option<u64> {
    let (value, unit) = split_number_unit(s)?;
    let mult: f64 = match unit.as_str() {
        "" | "b" => 1.0,
        "k" | "kb" => 1024.0,
        "m" | "mb" => 1024.0 * 1024.0,
        "g" | "gb" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((value * mult) as u64)
}

/// Parse `500ms`, `5s`, `2m`, `1.5h`, `7d`. A bare number is seconds.
/// `YYYY-MM-DD` (an optional time after it is ignored) as the first
/// millisecond of that day, UTC.
pub fn parse_date_ms(s: &str) -> Option<u64> {
    let d = s.trim().get(..10)?;
    let mut parts = d.split('-');
    let (y, m, day) = (parts.next()?, parts.next()?, parts.next()?);
    if y.len() != 4 || m.len() != 2 || day.len() != 2 {
        return None;
    }
    let (y, m, day): (i64, u32, u32) = (y.parse().ok()?, m.parse().ok()?, day.parse().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) || y < 1970 {
        return None;
    }
    // days from civil (proleptic Gregorian)
    let yy = if m <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days).ok().map(|d| d * 86_400_000)
}

pub fn parse_duration_ms(s: &str) -> Option<u64> {
    let (value, unit) = split_number_unit(s)?;
    let mult: f64 = match unit.as_str() {
        "ms" => 1.0,
        "" | "s" | "sec" | "secs" | "second" | "seconds" => 1000.0,
        "m" | "min" | "mins" | "minute" | "minutes" => 60_000.0,
        "h" | "hr" | "hour" | "hours" => 3_600_000.0,
        "d" | "day" | "days" => 86_400_000.0,
        "w" | "week" | "weeks" => 7.0 * 86_400_000.0,
        _ => return None,
    };
    Some((value * mult) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(field: NumericField, min: Option<u64>, max: Option<u64>) -> Predicate {
        Predicate::System(SystemPredicate::Range { field, min, max })
    }

    #[test]
    fn import_dates_compare_as_times() {
        let day = 1_786_752_000_000; // 2026-08-15T00:00:00Z
        assert_eq!(parse_date_ms("2026-08-15"), Some(day));
        assert_eq!(parse_date_ms("1970-01-01"), Some(0));
        assert_eq!(parse_date_ms("2026-13-01"), None);
        assert_eq!(parse_date_ms("7d"), None);
        let f = NumericField::ImportTime;
        assert_eq!(parse_term("system:imported>=2026-08-15").unwrap(), range(f, Some(day), None));
        assert_eq!(parse_term("system:imported<2026-08-15").unwrap(), range(f, None, Some(day - 1)));
        assert_eq!(parse_term("system:imported=2026-08-15").unwrap(), range(f, Some(day), Some(day + 86_399_999)));
        assert_eq!(parse_term("system:imported>2026-08-15").unwrap(), range(f, Some(day + 86_400_000), None));
    }

    #[test]
    fn parses_terms() {
        assert_eq!(
            parse_term("Red").unwrap(),
            Predicate::Tag(Tag::parse("red").unwrap())
        );
        assert!(matches!(parse_term("-red").unwrap(), Predicate::Not(_)));
        assert_eq!(
            parse_term("creator:*").unwrap(),
            Predicate::Namespace("creator".into())
        );
        assert_eq!(
            parse_term("sam*").unwrap(),
            Predicate::Wildcard("sam*".into())
        );
        assert_eq!(
            parse_term("system:filetype=png,jpg").unwrap(),
            Predicate::System(SystemPredicate::Mime(vec![Mime::ImageJpeg, Mime::ImagePng]))
        );
        let Predicate::System(SystemPredicate::Mime(videos)) =
            parse_term("system:filetype=video").unwrap()
        else {
            panic!()
        };
        assert!(videos.contains(&Mime::VideoMp4) && videos.iter().all(|m| m.is_video()));
        assert_eq!(
            parse_term("system:inbox").unwrap(),
            Predicate::System(SystemPredicate::Inbox)
        );
        assert_eq!(
            parse_term("system:archive").unwrap(),
            Predicate::System(SystemPredicate::Archive)
        );
        assert_eq!(
            parse_term("system:size>1kb").unwrap(),
            range(NumericField::Size, Some(1025), None)
        );
        assert_eq!(
            parse_term("system:width>=1920").unwrap(),
            range(NumericField::Width, Some(1920), None)
        );
        assert_eq!(
            parse_term("system:height<800").unwrap(),
            range(NumericField::Height, None, Some(799))
        );
        assert_eq!(
            parse_term("system:frames=1").unwrap(),
            range(NumericField::NumFrames, Some(1), Some(1))
        );
        assert_eq!(
            parse_term("system:duration>5s").unwrap(),
            range(NumericField::Duration, Some(5001), None)
        );
        assert!(matches!(
            parse_term("system:imported<7d").unwrap(),
            Predicate::System(SystemPredicate::Range {
                field: NumericField::ImportTime,
                min: Some(_),
                max: None
            })
        ));
        assert!(matches!(
            parse_term("system:nope"),
            Err(QueryError::UnknownSystem(_))
        ));
        assert!(matches!(
            parse_term("system:width>abc"),
            Err(QueryError::BadNumber(_))
        ));
        assert!(matches!(
            parse_term("--count"),
            Err(QueryError::OptionAfterTerms(_))
        ));
    }
}
