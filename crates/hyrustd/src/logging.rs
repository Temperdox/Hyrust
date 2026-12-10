//! The daemon's log: written to stderr as before (where the start script
//! sends it to a file), at a level the owner can change while it runs,
//! with the recent lines kept in memory for the apps' log page.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Registry, fmt, reload};

/// Lines kept in memory.
const KEEP: usize = 3000;

/// The filter for each of `LOG_LEVELS`. The network crates stay quieter
/// than ours even at verbose: their debug lines are many and say little.
fn filter_for(level: &str) -> Option<&'static str> {
    Some(match level {
        "errors" => "error",
        "warnings" => "warn",
        "info" => "info,tower_http=info",
        "verbose" => "debug,hyper=info,hyper_util=info,h2=info,rustls=info,tower=info,reqwest=info,mio=info,tokio_util=info",
        "everything" => "trace,hyper=debug,hyper_util=debug,h2=info,rustls=info,mio=info,tokio_util=info",
        _ => return None,
    })
}

#[derive(Default)]
struct Ring(Mutex<VecDeque<String>>);

/// One event's text, put in the ring when the logger lets go of it.
struct RingWriter(Arc<Ring>, Vec<u8>);

impl std::io::Write for RingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.1.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for RingWriter {
    fn drop(&mut self) {
        let text = String::from_utf8_lossy(&self.1);
        let mut ring = self.0.0.lock().unwrap_or_else(|p| p.into_inner());
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            if ring.len() >= KEEP {
                ring.pop_front();
            }
            ring.push_back(line.to_string());
        }
    }
}

#[derive(Clone)]
struct RingMaker(Arc<Ring>);

impl<'a> fmt::MakeWriter<'a> for RingMaker {
    type Writer = RingWriter;
    fn make_writer(&'a self) -> Self::Writer {
        RingWriter(Arc::clone(&self.0), Vec::new())
    }
}

pub struct Logger {
    handle: reload::Handle<EnvFilter, Registry>,
    ring: Arc<Ring>,
    level: Mutex<String>,
    /// `RUST_LOG` was given: it stands until a level is chosen in an app.
    from_env: bool,
}

/// Start the logger. Call once, first thing.
pub fn start() -> Arc<Logger> {
    let env = EnvFilter::try_from_default_env().ok();
    let from_env = env.is_some();
    let filter = env.unwrap_or_else(|| EnvFilter::new(filter_for("info").unwrap_or("info")));
    let (filter, handle) = reload::Layer::new(filter);
    let ring = Arc::new(Ring::default());
    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_writer(std::io::stderr))
        .with(fmt::layer().with_ansi(false).with_writer(RingMaker(Arc::clone(&ring))))
        .init();
    Arc::new(Logger { handle, ring, level: Mutex::new("info".into()), from_env })
}

impl Logger {
    /// The level chosen last time, unless `RUST_LOG` says otherwise.
    pub fn restore(&self, saved: Option<String>) {
        if let Some(level) = saved.filter(|_| !self.from_env)
            && let Err(e) = hyrust_api::server_log::LogControl::set_level(self, &level)
        {
            tracing::warn!("the saved log level is not used: {e}");
        }
    }
}

impl hyrust_api::server_log::LogControl for Logger {
    fn level(&self) -> String {
        self.level.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn set_level(&self, level: &str) -> Result<(), String> {
        let filter = filter_for(level).ok_or_else(|| format!("no log level {level}"))?;
        self.handle.reload(EnvFilter::new(filter)).map_err(|e| e.to_string())?;
        *self.level.lock().unwrap_or_else(|p| p.into_inner()) = level.to_string();
        Ok(())
    }

    fn lines(&self) -> Vec<String> {
        self.ring.0.lock().unwrap_or_else(|p| p.into_inner()).iter().cloned().collect()
    }
}
