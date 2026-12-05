//! Notices the daemon keeps: what a job, a plugin or an agent had to say,
//! with whether the person has seen it. Every app reads the same list, so
//! a refresh or a second device shows the same panel. Stored as JSON so
//! fields can be added without a schema step.

use hyrust_api_types::{Change, NoticeInfo};
use hyrust_core::now_ms;

use crate::{Library, LibraryError, Result};

/// The newest this many are kept; older ones go when a new one arrives.
pub const NOTICES_KEEP: usize = 300;

impl Library {
    /// Every kept notice, newest first.
    pub fn notices(&self) -> Result<Vec<NoticeInfo>> {
        let read = self.store.read()?;
        let mut out: Vec<NoticeInfo> = read
            .notices()?
            .into_iter()
            .filter_map(|(id, json)| {
                serde_json::from_str::<NoticeInfo>(&json).ok().map(|mut n| {
                    n.id = id;
                    n
                })
            })
            .collect();
        out.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(out)
    }

    /// Keep a notice and announce it. A notice with a `key` replaces the
    /// earlier one from the same source with that key (a progress report
    /// updates in place and reads as new again).
    pub fn add_notice(&self, mut notice: NoticeInfo, client: Option<&str>) -> Result<NoticeInfo> {
        if notice.title.trim().is_empty() {
            return Err(LibraryError::Invalid("a notice needs a title".into()));
        }
        if notice.at_ms == 0 {
            notice.at_ms = now_ms();
        }
        notice.read = false;
        let mut w = self.store.write()?;
        let existing: Vec<(u64, String)> = w.notices()?;
        let replaced = notice.key.as_deref().and_then(|key| {
            existing.iter().find_map(|(id, json)| {
                let n = serde_json::from_str::<NoticeInfo>(json).ok()?;
                (n.key.as_deref() == Some(key) && n.source == notice.source).then_some(*id)
            })
        });
        let id = match replaced {
            Some(id) => id,
            None => w.allocate_notice_id()?,
        };
        notice.id = id;
        w.put_notice(
            id,
            &serde_json::to_string(&notice).map_err(|e| LibraryError::Invalid(e.to_string()))?,
        )?;
        // Prune the oldest beyond the keep.
        if existing.len() + 1 > NOTICES_KEEP {
            let mut ids: Vec<u64> = existing
                .iter()
                .map(|(id, _)| *id)
                .filter(|i| *i != id)
                .collect();
            ids.sort_unstable();
            for old in ids.into_iter().take(existing.len() + 1 - NOTICES_KEEP) {
                w.delete_notice(old)?;
            }
        }
        w.commit()?;
        self.emit_by(
            Change::Notice {
                notice: notice.clone(),
            },
            client,
        );
        Ok(notice)
    }

    /// Mark notices read (`all` for every one). Returns how many changed.
    pub fn mark_notices_read(&self, ids: &[u64], all: bool) -> Result<u64> {
        let mut w = self.store.write()?;
        let mut changed = 0u64;
        for (id, json) in w.notices()? {
            if !(all || ids.contains(&id)) {
                continue;
            }
            if let Ok(mut n) = serde_json::from_str::<NoticeInfo>(&json)
                && !n.read
            {
                n.read = true;
                w.put_notice(
                    id,
                    &serde_json::to_string(&n).map_err(|e| LibraryError::Invalid(e.to_string()))?,
                )?;
                changed += 1;
            }
        }
        w.commit()?;
        if changed > 0 {
            self.emit(Change::NoticesChanged);
        }
        Ok(changed)
    }

    pub fn delete_notice(&self, id: u64) -> Result<bool> {
        let mut w = self.store.write()?;
        let existed = w.delete_notice(id)?;
        w.commit()?;
        if existed {
            self.emit(Change::NoticesChanged);
        }
        Ok(existed)
    }

    pub fn clear_notices(&self) -> Result<u64> {
        let mut w = self.store.write()?;
        let n = w.clear_notices()?;
        w.commit()?;
        if n > 0 {
            self.emit(Change::NoticesChanged);
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(title: &str, key: Option<&str>) -> NoticeInfo {
        NoticeInfo {
            title: title.into(),
            key: key.map(String::from),
            source: Some("t".into()),
            ..Default::default()
        }
    }

    #[test]
    fn notices_are_kept_read_replaced_and_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        let a = lib.add_notice(notice("first", None), None).unwrap();
        let b = lib
            .add_notice(notice("progress 1", Some("p")), None)
            .unwrap();
        assert!(b.id > a.id && b.at_ms > 0 && !b.read);
        let list = lib.notices().unwrap();
        assert_eq!(
            list.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(),
            vec!["progress 1", "first"],
            "newest first"
        );
        assert_eq!(lib.mark_notices_read(&[b.id], false).unwrap(), 1);
        assert!(lib.notices().unwrap()[0].read);
        // The same key from the same source replaces in place and is unread again.
        let b2 = lib
            .add_notice(notice("progress 2", Some("p")), None)
            .unwrap();
        assert_eq!(b2.id, b.id);
        let list = lib.notices().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(
            (list[0].title.as_str(), list[0].read),
            ("progress 2", false)
        );
        assert_eq!(lib.mark_notices_read(&[], true).unwrap(), 2);
        assert!(lib.delete_notice(a.id).unwrap());
        assert!(!lib.delete_notice(a.id).unwrap());
        assert_eq!(lib.clear_notices().unwrap(), 1);
        assert!(lib.notices().unwrap().is_empty());
        assert!(lib.add_notice(notice("  ", None), None).is_err());
    }
}
