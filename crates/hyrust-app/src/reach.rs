//! Whether the saved connections' addresses answer, for the connection
//! pages: green "online" or red "offline" under each address (the owner,
//! 2026-12-12). Asked on a thread of its own every few seconds while a
//! connection page is showing, and not at all once none has been drawn
//! for a while.
//!
//! The app never switches to another server by itself when the saved one
//! does not answer (the owner, 2026-12-12): it says so here, keeps asking,
//! and the owner presses Connect once it is online again.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::Context;
use hyrust_client::booru::Booru;
use hyrust_client::{Client, ClientError};

use crate::config::View;

/// How often each address is asked.
const EVERY: Duration = Duration::from_secs(5);
/// How long after the last connection page was drawn the asking stops.
const IDLE: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Shared {
    /// What to ask: an address and the view it is for.
    watch: Vec<(String, View)>,
    /// What each address last answered: true online, false offline.
    answers: HashMap<String, bool>,
    /// When a connection page last asked to be told.
    seen: Option<Instant>,
    /// The asking thread is running.
    running: bool,
}

#[derive(Default, Clone)]
pub struct Reach(Arc<Mutex<Shared>>);

impl Reach {
    /// Called each frame a connection page is drawn: keep asking about
    /// `addresses`, and say what is known about each (None: not asked yet).
    pub fn watch(&self, view: View, addresses: impl IntoIterator<Item = String>, ctx: &Context) -> HashMap<String, Option<bool>> {
        let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
        s.seen = Some(Instant::now());
        let list: Vec<(String, View)> = addresses.into_iter().map(|a| (a, view)).collect();
        if s.watch != list {
            s.watch = list;
        }
        let out = s.watch.iter().map(|(a, _)| (a.clone(), s.answers.get(a).copied())).collect();
        if !s.running && !s.watch.is_empty() {
            s.running = true;
            let me = self.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || me.ask(ctx));
        }
        out
    }

    /// The asking thread: every address in turn, then a pause, until no
    /// connection page has been drawn for a while.
    fn ask(self, ctx: Context) {
        loop {
            let list = {
                let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
                if s.seen.is_none_or(|at| at.elapsed() > IDLE) {
                    s.running = false;
                    return;
                }
                s.watch.clone()
            };
            for (address, view) in list {
                let up = answers(&address, view);
                let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
                if s.answers.insert(address, up) != Some(up) {
                    ctx.request_repaint();
                }
            }
            std::thread::sleep(EVERY);
        }
    }

    /// Forget what was heard about `address`, so it shows as being
    /// checked again (after a connection to it was lost).
    pub fn forget(&self, address: &str) {
        let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
        s.answers.insert(address.to_string(), false);
    }
}

/// Whether something of `view`'s kind answers at `address`. A booru that
/// wants a sign-in still answers.
fn answers(address: &str, view: View) -> bool {
    match view {
        View::Hyrust => Client::new(address, None).and_then(|c| c.version()).is_ok(),
        View::Booru => match Booru::new(address, None).and_then(|b| b.me()) {
            Ok(_) => true,
            Err(ClientError::Api { status, .. }) => status == 401 || status == 403,
            Err(_) => false,
        },
    }
}
