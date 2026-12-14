//! Friends between accounts on the booru: a request, and the other
//! person accepting it, makes two people friends of each other.
//!
//! Each account keeps its own side (`friends` in its user data): its
//! friends, the requests it sent, the ones sent to it. A request, its
//! answer and an unfriending change both sides in one transaction, so
//! they never disagree. Asking someone who already asked you accepts
//! their request.
//!
//! Friendship is what the shared game library's settings can name
//! (`nexus_share`): the owner's friends, and their friends' friends.
//! Who may send requests is the API's to check: accounts that have been
//! let in (user or above), to others like them.

use hyrust_api_types::{FriendRequest, FriendsInfo, Person};
use hyrust_core::{Role, UserStatus, now_ms};
use hyrust_store::tables::{decode_json, encode_json};
use serde::{Deserialize, Serialize};

use crate::{Library, LibraryError, Result};

const FRIENDS: &str = "friends";
/// Requests one account may have waiting on others at once.
pub const MAX_SENT: usize = 200;
/// Friends one account may have.
pub const MAX_FRIENDS: usize = 5000;

fn invalid(msg: impl Into<String>) -> LibraryError {
    LibraryError::Invalid(msg.into())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Side {
    friends: Vec<u32>,
    /// (to whom, when)
    sent: Vec<(u32, u64)>,
    /// (from whom, when)
    received: Vec<(u32, u64)>,
}

impl Side {
    fn forget(&mut self, other: u32) {
        self.friends.retain(|f| *f != other);
        self.sent.retain(|(u, _)| *u != other);
        self.received.retain(|(u, _)| *u != other);
    }
}

/// What came of asking someone to be friends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The request waits for them.
    Sent,
    /// They had asked first: now friends.
    Friends,
}

impl Library {
    fn side(&self, user: u32) -> Result<Side> {
        Ok(match self.store.read()?.user_data(user, FRIENDS)? {
            Some(b) => decode_json(&b)?,
            None => Side::default(),
        })
    }

    /// Change both people's sides at once.
    fn both(&self, me: u32, other: u32, change: impl FnOnce(&mut Side, &mut Side) -> Result<Asked>) -> Result<Asked> {
        if me == other {
            return Err(invalid("that is you"));
        }
        let mut w = self.store.write()?;
        for (who, what) in [(me, "your account"), (other, "that account")] {
            match w.user(who)? {
                Some(u) if u.status == UserStatus::Active && u.role.at_least(Role::User) => {}
                _ => return Err(invalid(format!("{what} cannot have friends here (it is not an approved account)"))),
            }
        }
        let read = |w: &hyrust_store::WriteTxn, u: u32| -> Result<Side> {
            Ok(match w.user_data(u, FRIENDS)? {
                Some(b) => decode_json(&b)?,
                None => Side::default(),
            })
        };
        let (mut mine, mut theirs) = (read(&w, me)?, read(&w, other)?);
        let came = change(&mut mine, &mut theirs)?;
        w.put_user_data(me, FRIENDS, Some(&encode_json(&mine)?))?;
        w.put_user_data(other, FRIENDS, Some(&encode_json(&theirs)?))?;
        w.commit()?;
        Ok(came)
    }

    /// `me` asks `other` to be friends; accepts their request if they
    /// asked first.
    pub fn befriend(&self, me: u32, other: u32) -> Result<Asked> {
        self.both(me, other, |mine, theirs| {
            if mine.friends.contains(&other) {
                return Ok(Asked::Friends);
            }
            if mine.received.iter().any(|(u, _)| *u == other) {
                if mine.friends.len() >= MAX_FRIENDS || theirs.friends.len() >= MAX_FRIENDS {
                    return Err(invalid(format!("an account has {MAX_FRIENDS} friends at most")));
                }
                mine.forget(other);
                theirs.forget(me);
                mine.friends.push(other);
                theirs.friends.push(me);
                return Ok(Asked::Friends);
            }
            if mine.sent.iter().any(|(u, _)| *u == other) {
                return Ok(Asked::Sent);
            }
            if mine.sent.len() >= MAX_SENT {
                return Err(invalid(format!("{MAX_SENT} requests are waiting already: wait for some to be answered")));
            }
            let now = now_ms();
            mine.sent.push((other, now));
            theirs.received.push((me, now));
            Ok(Asked::Sent)
        })
    }

    /// No longer friends, and no request either way: unfriending,
    /// declining and withdrawing are all this.
    pub fn unfriend(&self, me: u32, other: u32) -> Result<()> {
        if me == other {
            return Err(invalid("that is you"));
        }
        let mut w = self.store.write()?;
        for (a, b) in [(me, other), (other, me)] {
            if let Some(bytes) = w.user_data(a, FRIENDS)? {
                let mut side: Side = decode_json(&bytes)?;
                side.forget(b);
                w.put_user_data(a, FRIENDS, Some(&encode_json(&side)?))?;
            }
        }
        w.commit()?;
        Ok(())
    }

    /// The ids of `user`'s friends.
    pub fn friend_ids(&self, user: u32) -> Result<Vec<u32>> {
        Ok(self.side(user)?.friends)
    }

    /// `me`'s friends and the requests waiting, with names; accounts
    /// gone since are left out.
    pub fn friends_info(&self, me: u32) -> Result<FriendsInfo> {
        let side = self.side(me)?;
        let users = self.users()?;
        let name = |id: u32| users.iter().find(|u| u.id == id && u.status == UserStatus::Active).map(|u| u.name.clone());
        let mut friends: Vec<Person> = side.friends.iter().filter_map(|&id| name(id).map(|name| Person { user_id: id, name })).collect();
        friends.sort_by_key(|p| p.name.to_lowercase());
        let requests = |list: &[(u32, u64)]| -> Vec<FriendRequest> {
            let mut out: Vec<FriendRequest> = list.iter().filter_map(|&(id, at)| name(id).map(|name| FriendRequest { user_id: id, name, sent_ms: at })).collect();
            out.sort_by_key(|r| std::cmp::Reverse(r.sent_ms));
            out
        };
        Ok(FriendsInfo { incoming: requests(&side.received), outgoing: requests(&side.sent), friends })
    }

    /// Approved accounts whose name has `like` in it, for finding someone
    /// to befriend or to name in a list; at most `limit`.
    pub fn people(&self, like: &str, limit: usize) -> Result<Vec<Person>> {
        let like = like.trim().to_lowercase();
        let mut out: Vec<Person> = self
            .users()?
            .into_iter()
            .filter(|u| u.status == UserStatus::Active && u.role.at_least(Role::User) && u.name.to_lowercase().contains(&like))
            .map(|u| Person { user_id: u.id, name: u.name })
            .collect();
        // names that start with it first
        out.sort_by_key(|p| (!p.name.to_lowercase().starts_with(&like), p.name.to_lowercase()));
        out.truncate(limit.clamp(1, 200));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Actor;

    fn lib() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        (dir, lib)
    }

    #[test]
    fn a_request_and_its_answer_make_friends_of_both() {
        let (_d, lib) = lib();
        let admin = Actor { role: Role::Owner, name: "owner".into(), user_id: None };
        let mk = |name: &str, role: Role| lib.create_user(&admin, name, "password1", role).unwrap().id;
        let (a, b, c, g) = (mk("ann", Role::User), mk("bea", Role::User), mk("cal", Role::User), mk("gus", Role::Unverified));
        assert_eq!(lib.befriend(a, b).unwrap(), Asked::Sent);
        assert_eq!(lib.befriend(a, b).unwrap(), Asked::Sent, "asking again changes nothing");
        assert_eq!(lib.friends_info(b).unwrap().incoming.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["ann"]);
        // asking back accepts
        assert_eq!(lib.befriend(b, a).unwrap(), Asked::Friends);
        assert_eq!(lib.friend_ids(a).unwrap(), [b]);
        assert_eq!(lib.friend_ids(b).unwrap(), [a]);
        assert!(lib.friends_info(a).unwrap().outgoing.is_empty() && lib.friends_info(b).unwrap().incoming.is_empty());
        // declining is unfriending
        lib.befriend(c, a).unwrap();
        lib.unfriend(a, c).unwrap();
        assert!(lib.friends_info(c).unwrap().outgoing.is_empty() && lib.friends_info(a).unwrap().incoming.is_empty());
        lib.unfriend(b, a).unwrap();
        assert!(lib.friend_ids(a).unwrap().is_empty() && lib.friend_ids(b).unwrap().is_empty());
        // not oneself, not an account that has not been let in
        assert!(lib.befriend(a, a).is_err() && lib.befriend(a, g).is_err());
        assert_eq!(lib.people("A", 10).unwrap().iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["ann", "bea", "cal"]);
    }
}
