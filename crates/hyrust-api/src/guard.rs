//! Slowing down password guessing and sign-up floods, for a booru that
//! is open to the internet. Kept in memory: a restart forgets, which
//! costs an attacker nothing they could not get by waiting.
//!
//! Wrong passwords are counted three ways over a quarter of an hour:
//!
//! * per address and name: five, then each further one doubles a wait
//!   that starts at thirty seconds (up to the quarter hour). This is the
//!   one people meet; it cannot lock anyone else out of the account.
//! * per address: thirty, whatever the names, since each check costs an
//!   Argon2 hash.
//! * per name: fifty from anywhere, so guessing spread over many
//!   addresses is slowed too. The wait is short, as it also holds up the
//!   account's own person.
//!
//! Signing in clears the first. Sign-ups are counted per address: ten an
//! hour.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;

const WINDOW_MS: u64 = 15 * 60 * 1000;
const HOUR_MS: u64 = 60 * 60 * 1000;
const MAX_KEYS: usize = 20_000;
pub const SIGNUPS_AN_HOUR: usize = 10;

struct Rule {
    after: usize,
    first_wait_ms: u64,
    longest_wait_ms: u64,
}

const PAIR: Rule = Rule { after: 5, first_wait_ms: 30_000, longest_wait_ms: WINDOW_MS };
const ADDRESS: Rule = Rule { after: 30, first_wait_ms: 5 * 60_000, longest_wait_ms: WINDOW_MS };
const NAME: Rule = Rule { after: 50, first_wait_ms: 60_000, longest_wait_ms: 5 * 60_000 };

#[derive(Default)]
pub struct Guard {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// Times of wrong passwords, by key.
    fails: HashMap<String, Vec<u64>>,
    /// Times of sign-ups, by address.
    signups: HashMap<String, Vec<u64>>,
}

fn address(ip: Option<IpAddr>) -> String {
    ip.map(|i| i.to_string()).unwrap_or_else(|| "?".into())
}

fn keys(ip: Option<IpAddr>, name: &str) -> [(String, &'static Rule); 3] {
    let name: String = name.trim().to_lowercase().chars().take(64).collect();
    let a = address(ip);
    [(format!("p|{a}|{name}"), &PAIR), (format!("a|{a}"), &ADDRESS), (format!("n|{name}"), &NAME)]
}

/// How long until this key may try again, from its recent failures.
fn wait_ms(times: &[u64], rule: &Rule, now: u64) -> u64 {
    let recent: Vec<u64> = times.iter().copied().filter(|t| now.saturating_sub(*t) < WINDOW_MS).collect();
    let (Some(last), true) = (recent.last(), recent.len() >= rule.after) else { return 0 };
    let doublings = (recent.len() - rule.after).min(16) as u32;
    let wait = rule.first_wait_ms.saturating_mul(1u64 << doublings).min(rule.longest_wait_ms);
    (last + wait).saturating_sub(now)
}

impl Guard {
    /// May this address try this name's password now? `Err` is how many
    /// seconds to wait.
    pub fn check(&self, ip: Option<IpAddr>, name: &str, now: u64) -> Result<(), u64> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let wait = keys(ip, name).iter().map(|(k, rule)| g.fails.get(k).map_or(0, |t| wait_ms(t, rule, now))).max().unwrap_or(0);
        if wait == 0 { Ok(()) } else { Err(wait.div_ceil(1000)) }
    }

    pub fn failed(&self, ip: Option<IpAddr>, name: &str, now: u64) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.fails.len() >= MAX_KEYS {
            g.fails.retain(|_, t| t.last().is_some_and(|l| now.saturating_sub(*l) < WINDOW_MS));
        }
        for (k, _) in keys(ip, name) {
            let t = g.fails.entry(k).or_default();
            t.retain(|x| now.saturating_sub(*x) < WINDOW_MS);
            t.push(now);
        }
    }

    /// The right password: this address's count for the name starts over.
    pub fn succeeded(&self, ip: Option<IpAddr>, name: &str) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.fails.remove(&keys(ip, name)[0].0);
    }

    /// Count a sign-up from this address. `Err` is how many seconds until
    /// one more is taken.
    pub fn signup(&self, ip: Option<IpAddr>, now: u64) -> Result<(), u64> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.signups.len() >= MAX_KEYS {
            g.signups.retain(|_, t| t.last().is_some_and(|l| now.saturating_sub(*l) < HOUR_MS));
        }
        let t = g.signups.entry(address(ip)).or_default();
        t.retain(|x| now.saturating_sub(*x) < HOUR_MS);
        if t.len() >= SIGNUPS_AN_HOUR {
            return Err((t[0] + HOUR_MS).saturating_sub(now).div_ceil(1000).max(1));
        }
        t.push(now);
        Ok(())
    }
}

/// "in 40 seconds", "in 12 minutes".
pub fn in_words(secs: u64) -> String {
    if secs < 90 { format!("in {secs} seconds") } else { format!("in {} minutes", secs.div_ceil(60)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_passwords_wait_longer_each_time_and_only_where_they_came_from() {
        let g = Guard::default();
        let (home, away): (Option<IpAddr>, Option<IpAddr>) = (Some("10.0.0.5".parse().unwrap()), Some("203.0.113.9".parse().unwrap()));
        let mut now = 1_000_000;
        for _ in 0..4 {
            g.failed(away, "Ann", now);
            assert!(g.check(away, "ann", now).is_ok());
        }
        g.failed(away, "ann ", now);
        assert_eq!(g.check(away, "ANN", now), Err(30), "the fifth starts the wait, whatever the spelling");
        assert!(g.check(home, "ann", now).is_ok(), "the account's own person is not held up");
        assert!(g.check(away, "bob", now).is_ok(), "nor is another name from there");
        now += 30_000;
        assert!(g.check(away, "ann", now).is_ok());
        g.failed(away, "ann", now);
        assert_eq!(g.check(away, "ann", now), Err(60), "and doubles");
        // the right password starts the count over; the window forgets the rest
        g.succeeded(away, "ann");
        assert!(g.check(away, "ann", now).is_ok());
        for _ in 0..6 {
            g.failed(away, "ann", now);
        }
        assert!(g.check(away, "ann", now).is_err());
        assert!(g.check(away, "ann", now + WINDOW_MS).is_ok());
    }

    #[test]
    fn an_address_guessing_many_names_and_a_name_guessed_from_many_addresses_wait() {
        let g = Guard::default();
        let now = 5_000_000;
        let ip: Option<IpAddr> = Some("203.0.113.9".parse().unwrap());
        for i in 0..30 {
            g.failed(ip, &format!("name{i}"), now);
        }
        assert!(g.check(ip, "someone new", now).is_err());
        for i in 0..50u8 {
            g.failed(Some(IpAddr::from([198, 51, 100, i])), "boss", now);
        }
        assert_eq!(g.check(Some("192.0.2.1".parse().unwrap()), "boss", now), Err(60));
    }

    #[test]
    fn sign_ups_are_ten_an_hour_from_one_address() {
        let g = Guard::default();
        let ip: Option<IpAddr> = Some("203.0.113.9".parse().unwrap());
        for i in 0..SIGNUPS_AN_HOUR as u64 {
            assert!(g.signup(ip, 1000 + i).is_ok());
        }
        assert!(g.signup(ip, 2000).is_err());
        assert!(g.signup(Some("203.0.113.10".parse().unwrap()), 2000).is_ok());
        assert!(g.signup(ip, 1000 + HOUR_MS).is_ok());
        assert_eq!((in_words(40), in_words(700)), ("in 40 seconds".to_string(), "in 12 minutes".to_string()));
    }
}
