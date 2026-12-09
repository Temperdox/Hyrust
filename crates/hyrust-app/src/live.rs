//! Live updates: the server's event stream (`GET /events`), read on a
//! thread of its own and handed to the view each frame, so what another
//! client or a running job changes shows without asking again on a timer.
//!
//! The stream is one long answer. When it ends (the server restarted, the
//! network dropped, the client's own time limit) it is asked for again a
//! few seconds later, and the view is told to look at everything again,
//! since what happened meanwhile was missed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use eframe::egui::Context;
use hyrust_client::{Client, ServerEvent};

pub struct Live {
    rx: mpsc::Receiver<ServerEvent>,
    /// The stream is open, or was until just now and is being asked for
    /// again: false once an asking has failed.
    up: Arc<AtomicBool>,
}

impl Live {
    /// Start reading `client`'s events. The thread ends by itself soon
    /// after this is dropped (at the next event or keep-alive).
    pub fn start(client: Client, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let up = Arc::new(AtomicBool::new(true));
        let said = up.clone();
        std::thread::spawn(move || {
            let mut again = false;
            loop {
                if again && tx.send(ServerEvent::Resync).is_err() {
                    return;
                }
                again = true;
                let (mut gone, mut opened) = (false, false);
                let _ = client.events(|event| {
                    // keep-alives only say the line is open; nothing to draw
                    let quiet = matches!(event, ServerEvent::Alive);
                    if !opened {
                        opened = true;
                        said.store(true, Ordering::Relaxed);
                        ctx.request_repaint();
                    }
                    gone = tx.send(event).is_err();
                    if !quiet {
                        ctx.request_repaint();
                    }
                    !gone
                });
                if gone {
                    return;
                }
                // a stream that was open and ended (the client's own time
                // limit does that) is asked for again at once, and only
                // an asking that fails says the server is not there
                if !opened {
                    said.store(false, Ordering::Relaxed);
                    ctx.request_repaint();
                    std::thread::sleep(Duration::from_secs(3));
                }
            }
        });
        Self { rx, up }
    }

    /// Whether the server is being heard from.
    pub fn up(&self) -> bool {
        self.up.load(Ordering::Relaxed)
    }

    /// What has arrived since the last frame.
    pub fn drain(&mut self) -> Vec<ServerEvent> {
        self.rx.try_iter().collect()
    }
}
