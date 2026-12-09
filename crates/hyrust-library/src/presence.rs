//! Presence and direct messages between accounts: an experiment, kept
//! small until its shape settles.
//!
//! * **Presence**: what each account chose to show (auto, away, busy,
//!   invisible) and a few words, kept with the account; and when it was
//!   last seen. The API knows who is using the server this minute and
//!   writes "last seen" here now and then, not on every request; how
//!   someone is (online, away, busy, offline) is worked out from the two
//!   by [`status_of`].
//! * **Messages**: a thread between two accounts, kept with the one of
//!   lower id (`dm:<other id>`), its newest [`MAX_THREAD`] messages.
//!
//! Who may see or write what is the API's to check: accounts that have
//! been let in (user or above), each to their own threads.

use std::collections::HashMap;

use hyrust_api_types::{ConversationInfo, MessageInfo, PresenceChoice, PresenceInfo, PresencePatch, PresenceStatus};
use hyrust_core::{UserStatus, now_ms};
use hyrust_store::tables::{decode_json, encode_json};
use serde::{Deserialize, Serialize};

use crate::{Library, LibraryError, Result};

const PRESENCE: &str = "presence";
/// Seen within this long: online.
pub const ONLINE_MS: u64 = 2 * 60_000;
/// Seen within this long, but not the last two minutes: away.
pub const AWAY_MS: u64 = 15 * 60_000;
pub const MAX_NOTE: usize = 80;
pub const MAX_BODY: usize = 4000;
/// The newest messages a thread keeps.
pub const MAX_THREAD: usize = 2000;

fn invalid(msg: impl Into<String>) -> LibraryError {
    LibraryError::Invalid(msg.into())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct PresenceRecord {
    choice: PresenceChoice,
    note: String,
    last_seen_ms: Option<u64>,
}

/// How someone is to others: by what they chose and when they were last
/// seen (`seen`), at `now`.
pub fn status_of(choice: PresenceChoice, seen: Option<u64>, now: u64) -> PresenceStatus {
    let ago = seen.map(|s| now.saturating_sub(s));
    match (choice, ago) {
        (PresenceChoice::Invisible, _) | (_, None) => PresenceStatus::Offline,
        (_, Some(ago)) if ago > AWAY_MS => PresenceStatus::Offline,
        (PresenceChoice::Busy, _) => PresenceStatus::Busy,
        (PresenceChoice::Away, _) => PresenceStatus::Away,
        (PresenceChoice::Auto, Some(ago)) if ago <= ONLINE_MS => PresenceStatus::Online,
        (PresenceChoice::Auto, _) => PresenceStatus::Away,
    }
}

fn thread_key(a: u32, b: u32) -> (u32, String) {
    (a.min(b), format!("dm:{}", a.max(b)))
}

impl Library {
    fn presence_record(&self, user: u32) -> Result<PresenceRecord> {
        Ok(match self.store.read()?.user_data(user, PRESENCE)? {
            Some(b) => decode_json(&b)?,
            None => PresenceRecord::default(),
        })
    }

    fn put_presence(&self, user: u32, change: impl FnOnce(&mut PresenceRecord)) -> Result<PresenceRecord> {
        let mut w = self.store.write()?;
        if w.user(user)?.is_none() {
            return Err(invalid(format!("no account {user}")));
        }
        let mut rec: PresenceRecord = match w.user_data(user, PRESENCE)? {
            Some(b) => decode_json(&b)?,
            None => PresenceRecord::default(),
        };
        change(&mut rec);
        w.put_user_data(user, PRESENCE, Some(&encode_json(&rec)?))?;
        w.commit()?;
        Ok(rec)
    }

    /// Keep when `user` was last seen (the API calls this now and then).
    pub fn note_seen(&self, user: u32, at_ms: u64) -> Result<()> {
        self.put_presence(user, |r| r.last_seen_ms = Some(r.last_seen_ms.unwrap_or(0).max(at_ms))).map(drop)
    }

    /// Change what `user` shows of themselves; their presence as they see it.
    pub fn set_presence(&self, user: u32, patch: PresencePatch, live: Option<u64>) -> Result<PresenceInfo> {
        let note = match patch.note {
            Some(n) => {
                let n = n.trim().to_string();
                if n.chars().count() > MAX_NOTE {
                    return Err(invalid(format!("the note is {MAX_NOTE} characters at most")));
                }
                if n.chars().any(char::is_control) {
                    return Err(invalid("the note holds characters that cannot be shown"));
                }
                Some(n)
            }
            None => None,
        };
        self.put_presence(user, |r| {
            if let Some(c) = patch.choice {
                r.choice = c;
            }
            if let Some(n) = note {
                r.note = n;
            }
        })?;
        Ok(self.presence(&HashMap::from_iter(live.map(|l| (user, l))), Some(user))?.into_iter().find(|p| p.user_id == user).unwrap_or_default())
    }

    /// Everyone let in (active accounts, user or above), as `viewer` sees
    /// them: `live` says who was seen since "last seen" was last kept.
    /// Someone invisible is offline with no "last seen", but to themselves.
    pub fn presence(&self, live: &HashMap<u32, u64>, viewer: Option<u32>) -> Result<Vec<PresenceInfo>> {
        let now = now_ms();
        let mut out = Vec::new();
        for u in self.users()? {
            if u.status != UserStatus::Active || !u.role.at_least(hyrust_core::Role::User) {
                continue;
            }
            let rec = self.presence_record(u.id)?;
            let seen = live.get(&u.id).copied().max(rec.last_seen_ms);
            let me = viewer == Some(u.id);
            let hidden = rec.choice == PresenceChoice::Invisible && !me;
            out.push(PresenceInfo {
                user_id: u.id,
                name: u.name,
                status: if me && rec.choice == PresenceChoice::Invisible { status_of(PresenceChoice::Auto, seen, now) } else { status_of(rec.choice, seen, now) },
                note: rec.note,
                last_seen_ms: if hidden { None } else { seen },
                choice: me.then_some(rec.choice),
            });
        }
        // online first, then by who was seen last
        let rank = |s: PresenceStatus| match s {
            PresenceStatus::Online => 0,
            PresenceStatus::Busy => 1,
            PresenceStatus::Away => 2,
            PresenceStatus::Offline => 3,
        };
        out.sort_by(|a, b| rank(a.status).cmp(&rank(b.status)).then(b.last_seen_ms.cmp(&a.last_seen_ms)).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    fn thread_of(&self, a: u32, b: u32) -> Result<Vec<MessageInfo>> {
        let (owner, key) = thread_key(a, b);
        Ok(match self.store.read()?.user_data(owner, &key)? {
            Some(bytes) => decode_json(&bytes)?,
            None => Vec::new(),
        })
    }

    /// Send `body` from one account to another.
    pub fn send_message(&self, from: u32, to: u32, body: &str) -> Result<MessageInfo> {
        let body = body.trim();
        if from == to {
            return Err(invalid("a message goes to someone else"));
        }
        if body.is_empty() {
            return Err(invalid("write something to send"));
        }
        if body.chars().count() > MAX_BODY {
            return Err(invalid(format!("a message is {MAX_BODY} characters at most")));
        }
        if body.chars().any(|c| c.is_control() && c != '\n') {
            return Err(invalid("the message holds characters that cannot be shown"));
        }
        let (owner, key) = thread_key(from, to);
        let mut w = self.store.write()?;
        match w.user(to)? {
            Some(u) if u.status == UserStatus::Active => {}
            _ => return Err(invalid("there is no such account to write to")),
        }
        let mut thread: Vec<MessageInfo> = match w.user_data(owner, &key)? {
            Some(b) => decode_json(&b)?,
            None => Vec::new(),
        };
        let sent = MessageInfo { id: thread.last().map_or(1, |m| m.id + 1), from, to, body: body.to_string(), sent_ms: now_ms(), read_ms: None };
        thread.push(sent.clone());
        if thread.len() > MAX_THREAD {
            thread.drain(..thread.len() - MAX_THREAD);
        }
        w.put_user_data(owner, &key, Some(&encode_json(&thread)?))?;
        w.commit()?;
        Ok(sent)
    }

    /// The thread between `me` and `other`, oldest first; what was sent to
    /// `me` is marked read.
    pub fn read_thread(&self, me: u32, other: u32) -> Result<Vec<MessageInfo>> {
        let mut thread = self.thread_of(me, other)?;
        if thread.iter().any(|m| m.to == me && m.read_ms.is_none()) {
            let now = now_ms();
            let (owner, key) = thread_key(me, other);
            let mut w = self.store.write()?;
            // as it is now, not as it was read above: a message may have come since
            thread = match w.user_data(owner, &key)? {
                Some(b) => decode_json(&b)?,
                None => Vec::new(),
            };
            for m in thread.iter_mut().filter(|m| m.to == me && m.read_ms.is_none()) {
                m.read_ms = Some(now);
            }
            w.put_user_data(owner, &key, Some(&encode_json(&thread)?))?;
            w.commit()?;
        }
        Ok(thread)
    }

    /// The conversations `me` has, the latest first.
    pub fn conversations(&self, me: u32) -> Result<Vec<ConversationInfo>> {
        let mut out = Vec::new();
        for u in self.users()? {
            if u.id == me {
                continue;
            }
            let thread = self.thread_of(me, u.id)?;
            if thread.is_empty() {
                continue;
            }
            let unread = thread.iter().filter(|m| m.to == me && m.read_ms.is_none()).count() as u32;
            out.push(ConversationInfo { with: u.id, name: u.name, last: thread.last().cloned(), unread });
        }
        out.sort_by(|a, b| b.last.as_ref().map(|m| m.sent_ms).cmp(&a.last.as_ref().map(|m| m.sent_ms)));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_someone_is_comes_from_their_choice_and_when_they_were_seen() {
        let now = 100 * AWAY_MS;
        let ago = |ms: u64| Some(now - ms);
        assert_eq!(status_of(PresenceChoice::Auto, ago(10_000), now), PresenceStatus::Online);
        assert_eq!(status_of(PresenceChoice::Auto, ago(ONLINE_MS + 1), now), PresenceStatus::Away);
        assert_eq!(status_of(PresenceChoice::Auto, ago(AWAY_MS + 1), now), PresenceStatus::Offline);
        assert_eq!(status_of(PresenceChoice::Auto, None, now), PresenceStatus::Offline);
        assert_eq!(status_of(PresenceChoice::Busy, ago(10_000), now), PresenceStatus::Busy);
        assert_eq!(status_of(PresenceChoice::Away, ago(10_000), now), PresenceStatus::Away);
        // gone is gone, whatever was chosen; invisible is never seen
        assert_eq!(status_of(PresenceChoice::Busy, ago(AWAY_MS + 1), now), PresenceStatus::Offline);
        assert_eq!(status_of(PresenceChoice::Invisible, ago(1), now), PresenceStatus::Offline);
    }

    #[test]
    fn a_thread_is_kept_once_for_both() {
        assert_eq!(thread_key(7, 3), thread_key(3, 7));
        assert_eq!(thread_key(7, 3), (3, "dm:7".to_string()));
    }
}
