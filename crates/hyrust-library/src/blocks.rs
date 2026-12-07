//! Kicks and bans: keeping an account, an address, or both out, for a time
//! or for good.
//!
//! A block ends the account's sessions and is checked on every request
//! (`Library::blocked`), so it holds whichever way somebody signs in. The
//! list is small and read constantly, so it is kept in memory and written
//! through to one setting.

use std::collections::BTreeMap;
use std::net::IpAddr;

use hyrust_api_types::{BlockInfo, BlockKind, Blocked, Change, NewBlock};
use hyrust_core::{Role, now_ms};
use serde::{Deserialize, Serialize};

use crate::accounts::Actor;
use crate::{Library, LibraryError, Result};

const KEY: &str = "account_blocks";
/// Addresses remembered per account, newest first.
const SEEN_PER_USER: usize = 6;
/// An account's address is noted again after this long, so "lately" stays true.
const SEEN_REFRESH_MS: u64 = 6 * 3_600_000;
/// Addresses older than this are not swept up by "and their addresses".
const SEEN_KEEP_MS: u64 = 30 * 86_400_000;
const MAX_REASON: usize = 500;
/// Past blocks kept for the record.
const MAX_KEPT: usize = 500;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct BlockRecord {
    id: u64,
    kind: BlockKind,
    #[serde(default)]
    user: Option<u32>,
    #[serde(default)]
    user_name: Option<String>,
    #[serde(default)]
    addresses: Vec<String>,
    #[serde(default)]
    reason: String,
    by: String,
    /// The rank of whoever made it: nobody below lifts it.
    #[serde(default)]
    by_rank: u8,
    created_ms: u64,
    #[serde(default)]
    until_ms: Option<u64>,
    #[serde(default)]
    lifted_ms: Option<u64>,
    #[serde(default)]
    lifted_by: Option<String>,
}

impl BlockRecord {
    fn active(&self, now: u64) -> bool {
        self.lifted_ms.is_none() && self.until_ms.is_none_or(|u| u > now)
    }

    fn info(&self, now: u64) -> BlockInfo {
        BlockInfo {
            id: self.id,
            kind: self.kind,
            user: self.user,
            user_name: self.user_name.clone(),
            addresses: self.addresses.clone(),
            reason: self.reason.clone(),
            by: self.by.clone(),
            created_ms: self.created_ms,
            until_ms: self.until_ms,
            lifted_ms: self.lifted_ms,
            lifted_by: self.lifted_by.clone(),
            active: self.active(now),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct BlockState {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    blocks: Vec<BlockRecord>,
    /// The addresses each account lately connected from: (address, when).
    #[serde(default)]
    seen: BTreeMap<u32, Vec<(String, u64)>>,
}

fn forbidden(msg: impl Into<String>) -> LibraryError {
    LibraryError::Forbidden(msg.into())
}

fn invalid(msg: impl Into<String>) -> LibraryError {
    LibraryError::Invalid(msg.into())
}

/// An address or a range of them, as written in a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Net {
    addr: IpAddr,
    prefix: u8,
}

/// IPv4 written inside IPv6 (`::ffff:203.0.113.5`) is the IPv4 address.
fn plain(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

impl Net {
    fn parse(s: &str) -> Option<Net> {
        let s = s.trim();
        let (a, p) = match s.split_once('/') {
            Some((a, p)) => (a, Some(p.trim().parse::<u8>().ok()?)),
            None => (s, None),
        };
        let addr = plain(a.trim().parse().ok()?);
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = p.unwrap_or(max);
        (prefix <= max).then_some(Net { addr, prefix })
    }

    fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, plain(ip)) {
            (IpAddr::V4(n), IpAddr::V4(i)) => {
                let mask = if self.prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - self.prefix as u32)
                };
                u32::from(n) & mask == u32::from(i) & mask
            }
            (IpAddr::V6(n), IpAddr::V6(i)) => {
                let mask = if self.prefix == 0 {
                    0
                } else {
                    u128::MAX << (128 - self.prefix as u32)
                };
                u128::from(n) & mask == u128::from(i) & mask
            }
            _ => false,
        }
    }

    /// Wide enough to take in a large part of the internet: refused, as a
    /// slip of the finger rather than a block.
    fn too_wide(&self) -> bool {
        if self.addr.is_ipv4() {
            self.prefix < 16
        } else {
            self.prefix < 32
        }
    }

    fn written(&self) -> String {
        let max = if self.addr.is_ipv4() { 32 } else { 128 };
        if self.prefix == max {
            self.addr.to_string()
        } else {
            format!("{}/{}", self.addr, self.prefix)
        }
    }
}

/// "2 days 3 hours", "45 minutes", "less than a minute".
pub fn span_words(ms: u64) -> String {
    let mins = ms / 60_000;
    let (d, h, m) = (mins / 1440, (mins % 1440) / 60, mins % 60);
    let unit = |n: u64, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
    match (d, h, m) {
        (0, 0, 0) => "less than a minute".into(),
        (0, 0, m) => unit(m, "minute"),
        (0, h, 0) => unit(h, "hour"),
        (0, h, m) => format!("{} {}", unit(h, "hour"), unit(m, "minute")),
        (d, 0, _) => unit(d, "day"),
        (d, h, _) => format!("{} {}", unit(d, "day"), unit(h, "hour")),
    }
}

/// What to tell somebody who is kept out.
pub fn blocked_message(b: &Blocked, now: u64) -> String {
    let what = match b.kind {
        BlockKind::Kick => "You have been kicked from this Hyrust",
        BlockKind::Ban => "You are banned from this Hyrust",
    };
    let how_long = match b.until_ms {
        Some(u) => format!(" for another {}", span_words(u.saturating_sub(now))),
        None => " for good".to_string(),
    };
    let why = if b.reason.is_empty() {
        String::new()
    } else {
        format!(" Reason: {}", b.reason)
    };
    format!("{what}{how_long}.{why}")
}

impl Library {
    fn with_blocks<T>(&self, f: impl FnOnce(&BlockState) -> T) -> Result<T> {
        if let Some(s) = self
            .blocks
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            return Ok(f(s));
        }
        let mut slot = self.blocks.write().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            let state = match self.store.read()?.setting(KEY)? {
                Some(json) => serde_json::from_str(&json).map_err(|e| {
                    invalid(format!("the list of kicks and bans is unreadable: {e}"))
                })?,
                None => BlockState::default(),
            };
            *slot = Some(state);
        }
        Ok(f(slot.as_ref().expect("just filled")))
    }

    /// Change the list: in memory and in the library together. `f` may also
    /// write to the same transaction (the audit log).
    fn change_blocks<T>(
        &self,
        f: impl FnOnce(&mut BlockState, &mut hyrust_store::WriteTxn) -> Result<T>,
    ) -> Result<T> {
        self.with_blocks(|_| ())?;
        let mut slot = self.blocks.write().unwrap_or_else(|e| e.into_inner());
        let mut state = slot.clone().unwrap_or_default();
        let mut w = self.store.write()?;
        let out = f(&mut state, &mut w)?;
        let json = serde_json::to_string(&state).map_err(|e| invalid(e.to_string()))?;
        w.put_setting(KEY, &json)?;
        w.commit()?;
        *slot = Some(state);
        Ok(out)
    }

    /// Every kick and ban, the newest first.
    pub fn blocks(&self) -> Result<Vec<BlockInfo>> {
        let now = now_ms();
        self.with_blocks(|s| s.blocks.iter().rev().map(|b| b.info(now)).collect())
    }

    /// Is there a block with addresses in force? (Whether a request's
    /// address needs working out at all.)
    pub fn any_address_blocked(&self) -> bool {
        let now = now_ms();
        self.with_blocks(|s| {
            s.blocks
                .iter()
                .any(|b| !b.addresses.is_empty() && b.active(now))
        })
        .unwrap_or(false)
    }

    /// Is this account, or this address, kept out right now? Of several
    /// blocks, the one that lasts longest answers.
    pub fn blocked(&self, user: Option<u32>, ip: Option<IpAddr>) -> Option<Blocked> {
        let now = now_ms();
        self.with_blocks(|s| {
            s.blocks
                .iter()
                .filter(|b| b.active(now))
                .filter(|b| {
                    (user.is_some() && b.user == user)
                        || ip.is_some_and(|ip| {
                            !plain(ip).is_loopback()
                                && b.addresses
                                    .iter()
                                    .filter_map(|a| Net::parse(a))
                                    .any(|n| n.contains(ip))
                        })
                })
                .max_by_key(|b| b.until_ms.unwrap_or(u64::MAX))
                .map(|b| Blocked {
                    kind: b.kind,
                    reason: b.reason.clone(),
                    until_ms: b.until_ms,
                })
        })
        .ok()
        .flatten()
    }

    /// Should this account's address be noted? Cheap: asked on every
    /// signed-in request.
    pub fn address_due(&self, user: u32, now: u64) -> bool {
        self.with_blocks(|s| {
            s.seen
                .get(&user)
                .and_then(|v| v.first())
                .is_none_or(|(_, at)| now.saturating_sub(*at) > SEEN_REFRESH_MS)
        })
        .unwrap_or(false)
    }

    /// Note the address an account connected from.
    pub fn saw_address(&self, user: u32, ip: IpAddr) -> Result<()> {
        let ip = plain(ip);
        if ip.is_loopback() {
            return Ok(());
        }
        let now = now_ms();
        let text = ip.to_string();
        let fresh = self.with_blocks(|s| {
            s.seen
                .get(&user)
                .and_then(|v| v.first())
                .is_some_and(|(a, at)| *a == text && now.saturating_sub(*at) <= SEEN_REFRESH_MS)
        })?;
        if fresh {
            return Ok(());
        }
        self.change_blocks(|s, _| {
            let list = s.seen.entry(user).or_default();
            list.retain(|(a, at)| *a != text && now.saturating_sub(*at) <= SEEN_KEEP_MS);
            list.insert(0, (text, now));
            list.truncate(SEEN_PER_USER);
            Ok(())
        })
    }

    /// The addresses an account lately connected from, newest first.
    pub fn addresses_of(&self, user: u32) -> Result<Vec<String>> {
        let now = now_ms();
        self.with_blocks(|s| {
            s.seen
                .get(&user)
                .map(|v| {
                    v.iter()
                        .filter(|(_, at)| now.saturating_sub(*at) <= SEEN_KEEP_MS)
                        .map(|(a, _)| a.clone())
                        .collect()
                })
                .unwrap_or_default()
        })
    }

    /// Kick or ban. Moderators and above keep out accounts below their own
    /// role; naming addresses takes an admin. `actor_ip` is where the one
    /// asking is connected from, so nobody locks themselves out.
    pub fn create_block(
        &self,
        actor: &Actor,
        actor_ip: Option<IpAddr>,
        req: &NewBlock,
    ) -> Result<BlockInfo> {
        if !actor.role.at_least(Role::Moderator) {
            return Err(forbidden("only moderators and above kick and ban"));
        }
        let word = match req.kind {
            BlockKind::Kick => "kick",
            BlockKind::Ban => "ban",
        };
        let reason = req.reason.trim();
        if reason.chars().count() > MAX_REASON {
            return Err(invalid(format!(
                "keep the reason under {MAX_REASON} characters"
            )));
        }
        let target = match req.user {
            Some(id) => {
                let u = self
                    .store
                    .read()?
                    .user(id)?
                    .ok_or_else(|| invalid(format!("no account {id}")))?;
                if actor.user_id == Some(id) {
                    return Err(invalid(format!("you cannot {word} yourself")));
                }
                if u.role.rank() >= actor.role.rank() {
                    return Err(forbidden(format!(
                        "a {} cannot {word} a {}",
                        actor.role.name(),
                        u.role.name()
                    )));
                }
                Some((id, u.name))
            }
            None => None,
        };
        let mut nets: Vec<Net> = Vec::new();
        for a in req
            .addresses
            .iter()
            .map(|a| a.trim())
            .filter(|a| !a.is_empty())
        {
            nets.push(Net::parse(a).ok_or_else(|| {
                invalid(format!(
                    "{a:?} is not an address or a range like 203.0.113.0/24"
                ))
            })?);
        }
        if req.with_addresses
            && let Some((id, _)) = &target
        {
            nets.extend(self.addresses_of(*id)?.iter().filter_map(|a| Net::parse(a)));
        }
        // An address shared with the one asking, or this machine's own, is
        // left out of a sweep and refused when typed.
        let own = |n: &Net| actor_ip.is_some_and(|ip| n.contains(ip));
        let typed = nets.len().min(
            req.addresses
                .iter()
                .filter(|a| !a.trim().is_empty())
                .count(),
        );
        for (i, n) in nets.iter().enumerate() {
            let refuse =
                if n.addr.is_loopback() || n.contains(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)) {
                    Some("that is this computer's own address")
                } else if own(n) {
                    Some("that is the address you are connected from")
                } else if n.too_wide() {
                    Some("that range is too wide (at most a /16, or a /32 for IPv6)")
                } else {
                    None
                };
            if let Some(why) = refuse
                && i < typed
            {
                return Err(invalid(format!("{}: {why}", n.written())));
            }
        }
        nets.retain(|n| {
            !(n.addr.is_loopback()
                || n.contains(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
                || own(n)
                || n.too_wide())
        });
        let mut addresses: Vec<String> = nets.iter().map(Net::written).collect();
        addresses.sort();
        addresses.dedup();
        if !addresses.is_empty() && !actor.role.at_least(Role::Admin) {
            return Err(forbidden("blocking addresses takes an admin"));
        }
        if target.is_none() && addresses.is_empty() {
            return Err(invalid(format!("name an account or an address to {word}")));
        }
        let now = now_ms();
        let until_ms = req.minutes.map(|m| now + (m.max(1) as u64) * 60_000);
        let info = self.change_blocks(|s, w| {
            s.next_id += 1;
            let rec = BlockRecord {
                id: s.next_id,
                kind: req.kind,
                user: target.as_ref().map(|(id, _)| *id),
                user_name: target.as_ref().map(|(_, n)| n.clone()),
                addresses: addresses.clone(),
                reason: reason.to_string(),
                by: actor.name.clone(),
                by_rank: actor.role.rank(),
                created_ms: now,
                until_ms,
                lifted_ms: None,
                lifted_by: None,
            };
            if let Some((id, _)) = &target {
                w.delete_sessions_of(*id)?;
            }
            let who = match (&target, addresses.len()) {
                (Some((_, n)), 0) => n.clone(),
                (Some((_, n)), k) => {
                    format!("{n} and {k} address{}", if k == 1 { "" } else { "es" })
                }
                (None, _) => addresses.join(", "),
            };
            let verb = match req.kind {
                BlockKind::Kick => "kicked",
                BlockKind::Ban => "banned",
            };
            let how_long = match req.minutes {
                Some(m) => format!("for {}", span_words(m.max(1) as u64 * 60_000)),
                None => "for good".into(),
            };
            let why = if reason.is_empty() {
                String::new()
            } else {
                format!(": {reason}")
            };
            let undo = crate::reports::Undo {
                block: Some(rec.id),
                ..Default::default()
            };
            crate::reports::log(
                w,
                actor,
                "accounts",
                format!("{verb} {who} {how_long}{why}"),
                Some(undo),
            )?;
            let info = rec.info(now);
            s.blocks.push(rec);
            // The record does not grow without end: the oldest finished ones go.
            if s.blocks.len() > MAX_KEPT {
                let mut over = s.blocks.len() - MAX_KEPT;
                s.blocks.retain(|b| {
                    if over > 0 && !b.active(now) {
                        over -= 1;
                        false
                    } else {
                        true
                    }
                });
            }
            Ok(info)
        })?;
        self.emit(Change::AccountsChanged);
        Ok(info)
    }

    /// Let somebody back in before the time is up. Nobody lifts a block
    /// made by someone above them.
    pub fn lift_block(&self, actor: &Actor, id: u64) -> Result<BlockInfo> {
        self.lift_block_logged(actor, id, true)
    }

    pub(crate) fn lift_block_logged(&self, actor: &Actor, id: u64, log: bool) -> Result<BlockInfo> {
        if !actor.role.at_least(Role::Moderator) {
            return Err(forbidden("only moderators and above lift a kick or ban"));
        }
        let now = now_ms();
        let info = self.change_blocks(|s, w| {
            let b = s
                .blocks
                .iter_mut()
                .find(|b| b.id == id)
                .ok_or_else(|| invalid(format!("no kick or ban {id}")))?;
            if !b.active(now) {
                return Err(invalid("that one is over already"));
            }
            if b.by_rank > actor.role.rank() {
                return Err(forbidden(format!(
                    "{} made that one: a {} cannot lift it",
                    b.by,
                    actor.role.name()
                )));
            }
            if !b.addresses.is_empty() && !actor.role.at_least(Role::Admin) {
                return Err(forbidden("lifting a block on addresses takes an admin"));
            }
            b.lifted_ms = Some(now);
            b.lifted_by = Some(actor.name.clone());
            if log {
                let who = b
                    .user_name
                    .clone()
                    .unwrap_or_else(|| b.addresses.join(", "));
                let what = match b.kind {
                    BlockKind::Kick => "kick",
                    BlockKind::Ban => "ban",
                };
                crate::reports::log(
                    w,
                    actor,
                    "accounts",
                    format!("lifted the {what} on {who}"),
                    None,
                )?;
            }
            Ok(b.info(now))
        })?;
        self.emit(Change::AccountsChanged);
        Ok(info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lib() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        (dir, lib)
    }

    fn actor(role: Role, id: u32) -> Actor {
        Actor {
            role,
            name: role.name().to_string(),
            user_id: Some(id),
        }
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn ranges_match_what_they_say() {
        let n = Net::parse("203.0.113.0/24").unwrap();
        assert!(n.contains(ip("203.0.113.77")));
        assert!(!n.contains(ip("203.0.114.1")));
        assert!(
            n.contains(ip("::ffff:203.0.113.9")),
            "IPv4 written inside IPv6 is the same address"
        );
        let one = Net::parse(" 198.51.100.4 ").unwrap();
        assert!(one.contains(ip("198.51.100.4")) && !one.contains(ip("198.51.100.5")));
        let six = Net::parse("2001:db8:1::/48").unwrap();
        assert!(six.contains(ip("2001:db8:1:2::9")) && !six.contains(ip("2001:db8:2::9")));
        assert!(Net::parse("203.0.113.0/33").is_none() && Net::parse("nonsense").is_none());
        assert!(
            Net::parse("10.0.0.0/8").unwrap().too_wide()
                && !Net::parse("10.1.0.0/16").unwrap().too_wide()
        );
        assert_eq!(n.written(), "203.0.113.0/24");
        assert_eq!(one.written(), "198.51.100.4");
    }

    #[test]
    fn time_left_reads_naturally() {
        assert_eq!(span_words(20_000), "less than a minute");
        assert_eq!(span_words(60_000), "1 minute");
        assert_eq!(span_words(90 * 60_000), "1 hour 30 minutes");
        assert_eq!(span_words(26 * 3_600_000), "1 day 2 hours");
        assert_eq!(span_words(7 * 86_400_000), "7 days");
        let b = Blocked {
            kind: BlockKind::Ban,
            reason: "spam".into(),
            until_ms: None,
        };
        assert_eq!(
            blocked_message(&b, 0),
            "You are banned from this Hyrust for good. Reason: spam"
        );
        let k = Blocked {
            kind: BlockKind::Kick,
            reason: String::new(),
            until_ms: Some(3_600_000),
        };
        assert_eq!(
            blocked_message(&k, 0),
            "You have been kicked from this Hyrust for another 1 hour."
        );
    }

    #[test]
    fn a_kick_ends_sessions_and_keeps_the_account_out_until_lifted() {
        let (_d, lib) = lib();
        let owner = Actor::local();
        let user = lib
            .create_user(&owner, "sorrel", "demo-password-1", Role::User)
            .unwrap();
        let (token, _) = lib.log_in("sorrel", "demo-password-1").unwrap();
        assert!(lib.session_user(&token).unwrap().is_some());
        assert!(lib.blocked(Some(user.id), None).is_none());

        let moderator = actor(Role::Moderator, 900);
        let req = NewBlock {
            kind: BlockKind::Kick,
            user: Some(user.id),
            minutes: Some(60),
            reason: " cool off ".into(),
            ..Default::default()
        };
        let b = lib.create_block(&moderator, None, &req).unwrap();
        assert!(
            b.active
                && b.until_ms.is_some()
                && b.reason == "cool off"
                && b.user_name.as_deref() == Some("sorrel")
        );
        assert!(
            lib.session_user(&token).unwrap().is_none(),
            "the session ended"
        );
        let told = lib.blocked(Some(user.id), None).unwrap();
        assert_eq!(
            (told.kind, told.reason.as_str()),
            (BlockKind::Kick, "cool off")
        );
        assert!(lib.blocked(Some(user.id + 1), None).is_none());

        // it is in the audit log, and undoing it there lifts it
        let line = lib
            .audit(&owner)
            .unwrap()
            .into_iter()
            .find(|a| a.summary.starts_with("kicked sorrel"))
            .unwrap();
        assert_eq!(line.summary, "kicked sorrel for 1 hour: cool off");
        assert!(line.can_undo);
        lib.undo_audit(&owner, line.id).unwrap();
        assert!(lib.blocked(Some(user.id), None).is_none());
        assert!(!lib.blocks().unwrap()[0].active);
        assert!(lib.lift_block(&owner, b.id).is_err(), "over already");
        // lifted by hand, the line that made it offers no undo
        let again = lib.create_block(&moderator, None, &req).unwrap();
        lib.lift_block(&moderator, again.id).unwrap();
        assert!(lib.audit(&owner).unwrap().iter().all(|a| !a.can_undo));
    }

    #[test]
    fn who_may_block_whom() {
        let (_d, lib) = lib();
        let owner = Actor::local();
        let user = lib
            .create_user(&owner, "tansy", "demo-password-1", Role::User)
            .unwrap();
        let staff = lib
            .create_user(&owner, "juniper", "demo-password-1", Role::Moderator)
            .unwrap();
        let admin = lib
            .create_user(&owner, "maple", "demo-password-1", Role::Admin)
            .unwrap();
        let ban = |user: u32| NewBlock {
            kind: BlockKind::Ban,
            user: Some(user),
            ..Default::default()
        };
        assert!(
            lib.create_block(&actor(Role::User, user.id), None, &ban(staff.id))
                .is_err(),
            "users block nobody"
        );
        let moderator = actor(Role::Moderator, staff.id);
        assert!(
            lib.create_block(&moderator, None, &ban(staff.id)).is_err(),
            "not oneself"
        );
        assert!(
            lib.create_block(&moderator, None, &ban(admin.id)).is_err(),
            "nor someone above"
        );
        let addr = NewBlock {
            kind: BlockKind::Ban,
            addresses: vec!["203.0.113.9".into()],
            ..Default::default()
        };
        assert!(
            lib.create_block(&moderator, None, &addr).is_err(),
            "addresses take an admin"
        );
        assert!(
            lib.create_block(&moderator, None, &NewBlock::default())
                .is_err(),
            "nothing named"
        );

        // an admin's ban is not a moderator's to lift
        let b = lib
            .create_block(&actor(Role::Admin, admin.id), None, &ban(user.id))
            .unwrap();
        assert!(b.until_ms.is_none(), "no time given: for good");
        assert!(lib.lift_block(&moderator, b.id).is_err());
        assert!(lib.lift_block(&actor(Role::Admin, admin.id), b.id).is_ok());
    }

    #[test]
    fn addresses_are_blocked_but_never_ones_own_or_this_machine() {
        let (_d, lib) = lib();
        let owner = Actor::local();
        let user = lib
            .create_user(&owner, "bramble", "demo-password-1", Role::User)
            .unwrap();
        lib.saw_address(user.id, ip("198.51.100.20")).unwrap();
        lib.saw_address(user.id, ip("203.0.113.5")).unwrap();
        lib.saw_address(user.id, ip("127.0.0.1")).unwrap();
        assert_eq!(
            lib.addresses_of(user.id).unwrap(),
            vec!["203.0.113.5".to_string(), "198.51.100.20".to_string()]
        );
        assert!(!lib.any_address_blocked());

        // the admin shares 203.0.113.5 with the account: a sweep leaves it out
        let mine = Some(ip("203.0.113.5"));
        let req = NewBlock {
            kind: BlockKind::Ban,
            user: Some(user.id),
            with_addresses: true,
            reason: "ban evasion".into(),
            ..Default::default()
        };
        let b = lib.create_block(&owner, mine, &req).unwrap();
        assert_eq!(b.addresses, vec!["198.51.100.20".to_string()]);
        assert!(lib.any_address_blocked());
        assert!(lib.blocked(None, Some(ip("198.51.100.20"))).is_some());
        assert!(lib.blocked(None, Some(ip("203.0.113.5"))).is_none());
        assert!(lib.blocked(None, Some(ip("198.51.100.21"))).is_none());

        // typed outright, one's own address, this machine and half the internet are refused
        let typed = |a: &str| NewBlock {
            kind: BlockKind::Ban,
            addresses: vec![a.into()],
            ..Default::default()
        };
        assert!(
            lib.create_block(&owner, mine, &typed("203.0.113.0/24"))
                .is_err()
        );
        assert!(lib.create_block(&owner, mine, &typed("127.0.0.1")).is_err());
        assert!(lib.create_block(&owner, mine, &typed("0.0.0.0/0")).is_err());
        assert!(
            lib.create_block(&owner, mine, &typed("not an address"))
                .is_err()
        );
        let range = lib
            .create_block(&owner, mine, &typed("192.0.2.0/24"))
            .unwrap();
        assert!(lib.blocked(None, Some(ip("192.0.2.200"))).is_some());
        lib.lift_block(&owner, range.id).unwrap();
        assert!(lib.blocked(None, Some(ip("192.0.2.200"))).is_none());

        // it is all still there after the library is opened again
        let again = lib.blocks().unwrap();
        assert_eq!(again.len(), 2);
        assert!(again.iter().any(|x| x.id == b.id && x.active));
    }
}
