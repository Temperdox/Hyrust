//! Bringing back a server that stopped answering (the owner, 2026-12-15).
//!
//! A connected server unheard for a few seconds is watched here: asked
//! every [`ACTIVE_EVERY`] for its first [`ACTIVE_FOR`], and then only in
//! three windows a day, [`WINDOW`] long and evenly apart, so a server that
//! is gone for a long while is not asked all day. Each server watched gets
//! windows of its own: no two share a window while there are free ones.
//!
//! Each time it does not answer, why is worked out: this computer on no
//! network, a network without the internet, a name that does not resolve
//! (Tailscale or DNS not running here), or the host itself down. When it
//! answers again it is marked back, for the app to take up or to tell of.

use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::Context;
use hyrust_client::Client;
use hyrust_client::booru::Booru;

use crate::config::{self, View};

/// How often a server is asked while it has just gone, and for how long.
pub const ACTIVE_EVERY: Duration = Duration::from_secs(15);
pub const ACTIVE_FOR: Duration = Duration::from_secs(3600);
/// After that: windows of this long, this many hours apart, asked this often.
const WINDOW: u64 = 3600;
const APART_HOURS: u64 = 8;
const WINDOW_EVERY: Duration = Duration::from_secs(30);
/// How long one asking may take.
const ASK_WAIT: Duration = Duration::from_secs(5);
/// How long a connection to a public address may take, for the internet check.
const NET_WAIT: Duration = Duration::from_secs(2);

/// Why a server is not answering, as far as this computer can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Diagnosis {
    /// Not asked yet.
    Checking,
    /// This computer is on no network at all.
    NoNetwork,
    /// On a network, but the internet does not answer.
    NoInternet,
    /// The internet answers, but the server's name does not resolve here
    /// (Tailscale or the DNS it needs not running on this computer).
    NameUnknown,
    /// This computer is online: the server, or its network, is down.
    HostDown,
}

/// Where in its asking a server is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The first hour: asked every [`ACTIVE_EVERY`].
    Active,
    /// In one of its windows.
    Window,
    /// Resting until its next window, this far off.
    Waiting(Duration),
}

#[derive(Clone, Debug)]
pub struct Status {
    pub diagnosis: Diagnosis,
    pub phase: Phase,
    pub tries: u32,
}

struct Entry {
    view: View,
    address: String,
    name: String,
    credential: String,
    began: Instant,
    /// Its place among the windows: hours past midnight (UTC) of the first.
    slot: Option<u64>,
    last_try: Option<Instant>,
    trying: bool,
    tries: u32,
    diagnosis: Diagnosis,
    back: bool,
    /// Asked for at once ("try now").
    force: bool,
}

#[derive(Default)]
struct Shared {
    entries: Vec<Entry>,
    running: bool,
}

#[derive(Default, Clone)]
pub struct Recon(Arc<Mutex<Shared>>);

impl Recon {
    /// Watch `address` (the view's usual one) until it answers. Again for
    /// one watched already changes nothing.
    pub fn watch(&self, view: View, address: &str, name: &str, credential: &str, ctx: &Context) {
        let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if !s.entries.iter().any(|e| e.view == view && e.address == address) {
            s.entries.push(Entry { view, address: address.to_string(), name: name.to_string(), credential: credential.to_string(), began: Instant::now(), slot: None, last_try: None, trying: false, tries: 0, diagnosis: Diagnosis::Checking, back: false, force: false });
        }
        if !s.running {
            s.running = true;
            let (me, ctx) = (self.clone(), ctx.clone());
            std::thread::spawn(move || me.run(ctx));
        }
    }

    pub fn status(&self, view: View, address: &str) -> Option<Status> {
        let s = self.0.lock().unwrap_or_else(|p| p.into_inner());
        s.entries.iter().find(|e| e.view == view && e.address == address).map(|e| Status { diagnosis: e.diagnosis, phase: phase(e, now_secs()), tries: e.tries })
    }

    /// Stop watching it.
    pub fn forget(&self, view: View, address: &str) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).entries.retain(|e| !(e.view == view && e.address == address));
    }

    /// Ask it at once, whatever its phase.
    pub fn now(&self, view: View, address: &str) {
        let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(e) = s.entries.iter_mut().find(|e| e.view == view && e.address == address) {
            e.force = true;
        }
    }

    /// The servers that answered again, each once: their view, address
    /// and name. They are no longer watched.
    pub fn take_back(&self) -> Vec<(View, String, String)> {
        let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let back = s.entries.iter().filter(|e| e.back).map(|e| (e.view, e.address.clone(), e.name.clone())).collect();
        s.entries.retain(|e| !e.back);
        back
    }

    fn run(&self, ctx: Context) {
        loop {
            let due: Vec<(usize, View, String, String)> = {
                let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
                if s.entries.is_empty() {
                    s.running = false;
                    return;
                }
                let secs = now_secs();
                // a server leaving its first hour takes the window place fewest have
                let mut taken: Vec<u64> = s.entries.iter().filter_map(|e| e.slot).collect();
                for e in s.entries.iter_mut().filter(|e| e.slot.is_none() && e.began.elapsed() >= ACTIVE_FOR) {
                    let slot = (0..APART_HOURS).min_by_key(|k| (taken.iter().filter(|t| *t == k).count(), *k)).unwrap_or(0);
                    e.slot = Some(slot);
                    taken.push(slot);
                }
                s.entries
                    .iter_mut()
                    .enumerate()
                    .filter(|(_, e)| !e.back && !e.trying)
                    .filter(|(_, e)| {
                        if e.force {
                            return true;
                        }
                        let every = match phase(e, secs) {
                            Phase::Active => ACTIVE_EVERY,
                            Phase::Window => WINDOW_EVERY,
                            Phase::Waiting(_) => return false,
                        };
                        e.last_try.is_none_or(|t| t.elapsed() >= every)
                    })
                    .map(|(i, e)| {
                        e.trying = true;
                        e.force = false;
                        e.last_try = Some(Instant::now());
                        (i, e.view, e.address.clone(), e.credential.clone())
                    })
                    .collect()
            };
            for (_, view, address, credential) in due {
                let (me, ctx) = (self.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let answers = ask(view, &address, &credential);
                    let diagnosis = if answers { Diagnosis::HostDown } else { diagnose(&address) };
                    let mut s = me.0.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(e) = s.entries.iter_mut().find(|e| e.view == view && e.address == address) {
                        e.trying = false;
                        e.tries += 1;
                        e.back = answers;
                        if !answers {
                            e.diagnosis = diagnosis;
                        }
                    }
                    drop(s);
                    ctx.request_repaint();
                });
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Where in its asking `e` is at `secs` (seconds since 1970, UTC).
fn phase(e: &Entry, secs: u64) -> Phase {
    if e.began.elapsed() < ACTIVE_FOR {
        return Phase::Active;
    }
    window_phase(e.slot.unwrap_or(0), secs)
}

/// In the window of `slot` (its hours: `slot`, `slot` + 8, `slot` + 16), or
/// how long until the next one begins.
fn window_phase(slot: u64, secs: u64) -> Phase {
    let hour = (secs / WINDOW) % 24;
    let into = (hour + 24 - slot % APART_HOURS) % APART_HOURS;
    if into == 0 {
        return Phase::Window;
    }
    let hours = APART_HOURS - into;
    Phase::Waiting(Duration::from_secs(hours * WINDOW - secs % WINDOW))
}

/// Whether the server answers, signed in as the view's session is.
fn ask(view: View, address: &str, credential: &str) -> bool {
    let key = (!credential.is_empty()).then_some(credential);
    match view {
        View::Hyrust => Client::new(address, key).ok().is_some_and(|c| c.within(ASK_WAIT).verify().is_ok()),
        View::Booru => Booru::new(address, key).ok().is_some_and(|b| b.within(ASK_WAIT).me().is_ok()),
    }
}

/// Why `address` may not be answering, from this computer.
pub fn diagnose(address: &str) -> Diagnosis {
    // the way out to anywhere: none when this computer is on no network
    let on_network = UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("192.0.2.1:9").and_then(|()| s.local_addr())).is_ok_and(|a| !a.ip().is_unspecified() && !a.ip().is_loopback());
    if !on_network {
        return Diagnosis::NoNetwork;
    }
    let host = config::host_of(address).trim_start_matches('[').trim_end_matches(']').to_string();
    // a server on the home network needs no internet
    if host.parse::<std::net::IpAddr>().is_ok_and(|ip| matches!(ip, std::net::IpAddr::V4(v4) if v4.is_private())) {
        return Diagnosis::HostDown;
    }
    // public resolvers, by address: a connection opened and closed, nothing sent
    let internet = ["1.1.1.1:443", "8.8.8.8:443", "9.9.9.9:443"].iter().filter_map(|a| a.parse::<SocketAddr>().ok()).any(|a| TcpStream::connect_timeout(&a, NET_WAIT).is_ok());
    if !internet {
        return Diagnosis::NoInternet;
    }
    if host.parse::<std::net::IpAddr>().is_err() && (host.as_str(), 443).to_socket_addrs().map_or(true, |mut a| a.next().is_none()) {
        return Diagnosis::NameUnknown;
    }
    Diagnosis::HostDown
}

/// "in 3 h 20 min", "in 12 min".
pub fn wait_said(d: Duration) -> String {
    let mins = d.as_secs().div_ceil(60);
    match (mins / 60, mins % 60) {
        (0, m) => format!("in {m} min"),
        (h, 0) => format!("in {h} h"),
        (h, m) => format!("in {h} h {m} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_windows_a_day_eight_hours_apart() {
        // slot 2: its windows begin 02:00, 10:00 and 18:00 (UTC)
        let day = 20_000 * 86_400;
        let open: Vec<u64> = (0..24).filter(|h| window_phase(2, day + h * 3600 + 60) == Phase::Window).collect();
        assert_eq!(open, vec![2, 10, 18]);
        // at 03:30 the next is 10:00, six and a half hours off
        assert_eq!(window_phase(2, day + 3 * 3600 + 1800), Phase::Waiting(Duration::from_secs(6 * 3600 + 1800)));
        // every hour of the day is one slot's window: eight servers share none
        for h in 0..24 {
            assert_eq!((0..8).filter(|k| window_phase(*k, day + h * 3600) == Phase::Window).count(), 1);
        }
    }

    #[test]
    fn waits_read_plainly() {
        assert_eq!(wait_said(Duration::from_secs(12 * 60)), "in 12 min");
        assert_eq!(wait_said(Duration::from_secs(3 * 3600 + 20 * 60)), "in 3 h 20 min");
        assert_eq!(wait_said(Duration::from_secs(2 * 3600)), "in 2 h");
    }
}
