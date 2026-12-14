//! `hyrustd`: the headless Hyrust server.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::Parser;
use hyrust_api::{ApiConfig, AppState};
use hyrust_library::Library;

mod logging;

#[derive(Parser)]
#[command(name = "hyrustd", version = hyrust_core::VERSION, about = "Hyrust headless server")]
struct Args {
    /// Library root directory.
    #[arg(long, env = "HYRUST_ROOT", default_value = "hyrust-data")]
    root: PathBuf,
    /// Address to listen on.
    #[arg(long, env = "HYRUST_BIND", default_value = "127.0.0.1:8787")]
    bind: SocketAddr,
    /// Skip access keys. Only allowed on a loopback address.
    #[arg(long)]
    no_auth: bool,
    /// Create the library if it does not exist.
    #[arg(long)]
    init: bool,
    /// Directory with the built web app (apps/web/dist) to serve at `/`.
    #[arg(long, env = "HYRUST_WEB_DIR")]
    web_dir: Option<PathBuf>,
    /// Create an all-permission access key with this name at startup and print
    /// it once. Useful because the CLI cannot open the store while the daemon
    /// holds it, and the way a container gets its first key.
    #[arg(long, value_name = "NAME", env = "HYRUST_CREATE_KEY")]
    create_key: Option<String>,
    /// Like --create-key, but only when the library has no access key yet:
    /// the desktop app's way of making sure a library it switches to can
    /// be reached from other devices.
    #[arg(long, value_name = "NAME")]
    create_key_if_none: Option<String>,
    /// With --no-auth, a page from another site may not use the API through
    /// your browser. This lets one origin in (https://tools.example); repeat
    /// for more. This computer's own pages are always let in.
    #[arg(long, value_name = "ORIGIN")]
    allow_origin: Vec<String>,
    /// Jobs (imports, downloads) run at the same time.
    #[arg(long, env = "HYRUST_JOB_WORKERS", default_value_t = 2)]
    job_workers: usize,
    /// Address of the Hydrus-compatible Client API. Defaults to the bind
    /// address's ip on Hydrus's own port, 45869.
    #[arg(long, env = "HYRUST_HYDRUS_BIND")]
    hydrus_bind: Option<SocketAddr>,
    /// Do not serve the Hydrus-compatible Client API.
    #[arg(long)]
    no_hydrus_api: bool,
    /// Port of the discovery listener (on the bind address's ip): it
    /// answers only which ports the server uses, so apps find it by its
    /// name alone.
    #[arg(long, env = "HYRUST_DISCOVERY_PORT", default_value_t = hyrust_api::discovery::DISCOVERY_PORT)]
    discovery_port: u16,
    /// No discovery listener, and the booru does not say where the
    /// management API is: the server is found only by those who know its
    /// ports.
    #[arg(long, env = "HYRUST_NO_DISCOVERY")]
    no_discovery: bool,
    /// Where the management API is reached from outside, when that is not
    /// this computer's name and the port (a reverse proxy, a Tailscale
    /// sidecar): apps that find the server are told it.
    #[arg(long, env = "HYRUST_PUBLIC_URL")]
    public_url: Option<String>,
    /// Where the booru is reached from outside, likewise.
    #[arg(long, env = "HYRUST_BOORU_PUBLIC_URL")]
    booru_public_url: Option<String>,
    /// Address of the booru (the browsing front end, with sign-in and
    /// sign-up). Defaults to the bind address's ip on port 8872.
    #[arg(long, env = "HYRUST_BOORU_BIND")]
    booru_bind: Option<SocketAddr>,
    /// Do not serve the booru.
    #[arg(long, env = "HYRUST_NO_BOORU")]
    no_booru: bool,
    /// Serve the booru's pages (index.html, login.html) from this directory
    /// instead of the copies built in.
    #[arg(long, env = "HYRUST_BOORU_DIR")]
    booru_dir: Option<PathBuf>,
    /// Take commands on stdin, one per line: `stop booru`, `start booru`,
    /// `stop hyrust` (the management app and APIs), `start hyrust`,
    /// `status`, `quit`. Each answers on stdout with
    /// `state hyrust=on|off booru=on|off`. Closing stdin quits. For the
    /// desktop app, which runs the daemon as its child.
    #[arg(long)]
    control_stdin: bool,
    /// Serve HTTPS on every listener. Without --tls-cert, a self-signed
    /// certificate is made once and kept in <root>/tls/.
    #[arg(long, env = "HYRUST_TLS")]
    tls: bool,
    /// PEM certificate chain (implies --tls; needs --tls-key).
    #[arg(long, env = "HYRUST_TLS_CERT", value_name = "PEM")]
    tls_cert: Option<PathBuf>,
    /// PEM private key for --tls-cert.
    #[arg(long, env = "HYRUST_TLS_KEY", value_name = "PEM")]
    tls_key: Option<PathBuf>,
    /// Extra host name or address for the self-signed certificate
    /// (repeatable; comma-separated in the environment).
    #[arg(long, env = "HYRUST_TLS_NAMES", value_delimiter = ',', value_name = "NAME")]
    tls_name: Vec<String>,
}

/// The listeners under `--control-stdin`, each started and stopped on its
/// own: "hyrust" is the management app with the native and
/// Hydrus-compatible APIs, "booru" the booru.
/// Where the discovery listener goes: the bind address's ip on the
/// discovery port. None when it is off, or when that port is one of the
/// other listeners'.
fn discovery_addr(args: &Args) -> Option<SocketAddr> {
    if args.no_discovery {
        return None;
    }
    let taken = [Some(args.bind.port()), (!args.no_booru).then(|| args.booru_bind.map_or(8872, |a| a.port())), (!args.no_hydrus_api).then(|| args.hydrus_bind.map_or(45869, |a| a.port()))];
    if taken.contains(&Some(args.discovery_port)) {
        tracing::warn!(port = args.discovery_port, "discovery is off: its port is another listener's");
        return None;
    }
    Some(SocketAddr::new(args.bind.ip(), args.discovery_port))
}

/// Serve the discovery listener until `shutdown`. A port taken (another
/// Hyrust on this computer) is said, and the rest runs without it.
async fn discover(state: Arc<AppState>, addr: SocketAddr, shutdown: impl std::future::Future<Output = ()> + Send + 'static) {
    if let Err(e) = hyrust_api::discovery::serve_until(state, addr, shutdown).await {
        tracing::warn!(%addr, error = %e, "discovery listener not started");
    }
}

async fn controlled(state: Arc<AppState>, args: &Args, web_dir: Option<PathBuf>, tls: Option<hyrust_api::tls::Tls>) -> Result<()> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::sync::oneshot;
    type Running = Vec<(tokio::task::JoinHandle<()>, oneshot::Sender<()>)>;

    let hydrus_addr = (!args.no_hydrus_api).then(|| args.hydrus_bind.unwrap_or_else(|| SocketAddr::new(args.bind.ip(), 45869)));
    let booru_addr = args.booru_bind.unwrap_or_else(|| SocketAddr::new(args.bind.ip(), 8872));
    let start_hyrust = || -> Running {
        let mut out = Vec::new();
        let (tx, rx) = oneshot::channel::<()>();
        let (st, t, w, addr) = (Arc::clone(&state), tls.clone(), web_dir.clone(), args.bind);
        out.push((
            tokio::spawn(async move {
                if let Err(e) = hyrust_api::serve_until(st, addr, w, t.as_ref(), async move {
                    let _ = rx.await;
                })
                .await
                {
                    tracing::error!(%addr, error = %e, "hyrust api not started");
                }
            }),
            tx,
        ));
        if let Some(addr) = discovery_addr(args) {
            let (tx, rx) = oneshot::channel::<()>();
            let st = Arc::clone(&state);
            out.push((
                tokio::spawn(discover(st, addr, async move {
                    let _ = rx.await;
                })),
                tx,
            ));
        }
        if let Some(addr) = hydrus_addr {
            let (tx, rx) = oneshot::channel::<()>();
            let (st, t) = (Arc::clone(&state), tls.clone());
            out.push((
                tokio::spawn(async move {
                    if let Err(e) = hyrust_api::hydrus::serve_until(st, addr, t.as_ref(), async move {
                        let _ = rx.await;
                    })
                    .await
                    {
                        tracing::warn!(%addr, error = %e, "hydrus-compatible api not started");
                    }
                }),
                tx,
            ));
        }
        out
    };
    let start_booru = || -> Running {
        let (tx, rx) = oneshot::channel::<()>();
        let (st, t, dir) = (Arc::clone(&state), tls.clone(), args.booru_dir.clone());
        vec![(
            tokio::spawn(async move {
                if let Err(e) = hyrust_api::booru::serve_until(st, booru_addr, dir, t.as_ref(), async move {
                    let _ = rx.await;
                })
                .await
                {
                    tracing::warn!(addr = %booru_addr, error = %e, "booru not started");
                }
            }),
            tx,
        )]
    };
    /// Graceful shutdown waits for open connections, and a browser tab keeps
    /// its event stream open for good: give requests a moment to finish,
    /// then close what is left.
    async fn stop(r: &mut Running) {
        for (task, tx) in r.drain(..) {
            let _ = tx.send(());
            let abort = task.abort_handle();
            if tokio::time::timeout(std::time::Duration::from_secs(3), task).await.is_err() {
                abort.abort();
            }
        }
    }
    fn alive(r: &Running) -> bool {
        !r.is_empty() && r.iter().any(|(t, _)| !t.is_finished())
    }

    // the app hosting this trusts the certificate by it; said before the
    // first state line, so it is known before anything connects
    if let Some(t) = &tls {
        println!("tls {}", t.fingerprint);
    }
    let mut hyrust: Running = start_hyrust();
    let mut booru: Running = if args.no_booru { Vec::new() } else { start_booru() };
    let say = |h: &Running, b: &Running| {
        println!("state hyrust={} booru={}", if alive(h) { "on" } else { "off" }, if alive(b) { "on" } else { "off" });
    };
    // Give the listeners a moment to bind, so the first report is true.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    say(&hyrust, &booru);
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        let line = tokio::select! {
            l = lines.next_line() => l,
            () = hyrust_api::shutdown_signal() => Ok(None),
        };
        // stdin closed (the desktop app is gone), "quit", or a stop asked
        // for by the system: quit
        let Ok(Some(line)) = line else { break };
        match line.trim() {
            "stop booru" => stop(&mut booru).await,
            "start booru" if !alive(&booru) => {
                stop(&mut booru).await;
                booru = start_booru();
            }
            "stop hyrust" => stop(&mut hyrust).await,
            "start hyrust" if !alive(&hyrust) => {
                stop(&mut hyrust).await;
                hyrust = start_hyrust();
            }
            "quit" => break,
            _ => {}
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        say(&hyrust, &booru);
    }
    tracing::info!("shutting down");
    stop(&mut booru).await;
    stop(&mut hyrust).await;
    finish(&state).await;
    Ok(())
}

/// The last of a stop, once the listeners are closed: running jobs stop at
/// their next safe point and go back in the queue, then the store is let go
/// (it commits whole, so nothing is ever half-written). Says how it went.
/// Set at the stop: the colour worker finishes the batch in hand and ends.
static COLOURS_STOP: std::sync::LazyLock<Arc<std::sync::atomic::AtomicBool>> = std::sync::LazyLock::new(Default::default);

/// Each file's colour for the booru's ambient colour, worked out in the
/// background from the thumbnails on disk (`Library::colour_pass`), while
/// the `ambient` experiment is on: passes
/// of a few dozen files with a pause between until none is left, then a
/// look a minute for new ones. Imports and searches never wait on it.
fn colour_worker(lib: Arc<Library>) {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    let stop = Arc::clone(&COLOURS_STOP);
    let mut busy = false;
    while !stop.load(Ordering::Relaxed) {
        // an experiment: nothing is worked out while it is off
        let on = lib.access_rules().is_ok_and(|r| hyrust_library::access::Rules::feature_on(&r, "ambient"));
        let pass = if on { lib.colour_pass(hyrust_library::colours::BATCH) } else { Ok(0) };
        {
            use hyrust_library::colours::{DONE, OFF, WORKER, WORKING};
            WORKER.store(
                match &pass {
                    _ if !on => OFF,
                    Ok(0) => DONE,
                    _ => WORKING,
                },
                Ordering::Relaxed,
            );
        }
        let pause = match pass {
            Ok(0) => {
                if busy {
                    tracing::info!("colours worked out for every file with a thumbnail");
                    busy = false;
                }
                Duration::from_secs(60)
            }
            Ok(_) => {
                if !busy && let Ok((done, all)) = lib.colour_progress() {
                    tracing::info!(done, all, "working out the colours of files for the booru's ambient colour");
                }
                busy = true;
                Duration::from_millis(150)
            }
            Err(e) => {
                tracing::warn!(error = %e, "colour pass failed");
                Duration::from_secs(60)
            }
        };
        // asleep in short steps: a stop is heard within half a second
        let until = Instant::now() + pause;
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(500).min(until.saturating_duration_since(Instant::now())));
        }
    }
}

async fn finish(state: &hyrust_api::SharedState) {
    COLOURS_STOP.store(true, std::sync::atomic::Ordering::Relaxed);
    const JOBS_GRACE: std::time::Duration = std::time::Duration::from_secs(25);
    state.nexus.shutdown();
    let dropped = state.jobs.shutdown(JOBS_GRACE).await;
    if dropped == 0 {
        tracing::info!("stopped cleanly");
    } else {
        tracing::warn!(jobs = dropped, "stopped; jobs still busy after {}s were left to carry on at the next start", JOBS_GRACE.as_secs());
    }
}

/// Daemon-only settings read from the library's `hyrust.toml`.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct DaemonConfig {
    network: hyrust_net::NetConfig,
}

impl DaemonConfig {
    fn load(root: &std::path::Path) -> Result<Self> {
        let path = hyrust_library::LibraryConfig::path(root);
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)?;
        toml::from_str(&text).with_context(|| format!("reading {}", path.display()))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let logger = logging::start();
    let args = Args::parse();
    if args.no_auth
        && (!args.bind.ip().is_loopback()
            || (!args.no_hydrus_api && args.hydrus_bind.is_some_and(|a| !a.ip().is_loopback()))
            || (!args.no_booru && args.booru_bind.is_some_and(|a| !a.ip().is_loopback())))
    {
        bail!("--no-auth is only allowed when binding to loopback addresses");
    }
    let library = if args.init && !Library::db_path(&args.root).exists() {
        Library::init(&args.root)
            .with_context(|| format!("creating library at {}", args.root.display()))?
    } else {
        Library::open(&args.root)
            .with_context(|| format!("opening library at {}", args.root.display()))?
    };
    let first_key = args.create_key_if_none.as_ref().filter(|_| library.access_keys().map(|k| k.is_empty()).unwrap_or(false));
    if let Some(name) = args.create_key.as_ref().or(first_key) {
        let key = library.create_access_key(
            name,
            &hyrust_core::Permission::ALL,
            hyrust_core::Role::Admin,
        )?;
        println!("{key}");
        tracing::info!(name = %name, "created access key (printed to stdout once)");
    }
    // the companion extension's key, made once so nobody has to set it up
    // (after the first key: that one is the owner's)
    if library.ensure_companion_key()? {
        tracing::info!("made the key for the Hyrust Companion extension (copy it from the keys page)");
    }
    let keys = library.access_keys()?.len();
    if !args.no_auth && keys == 0 {
        tracing::warn!(
            "no access keys exist; create one with `hyrust api-key create` or run with --no-auth on loopback"
        );
    }
    let stats = library.stats()?;
    tracing::info!(
        files = stats.files,
        tags = stats.tags,
        root = %args.root.display(),
        "library open"
    );
    match library.ffmpeg_path() {
        Some(p) => tracing::info!(ffmpeg = %p.display(), "video thumbnails through ffmpeg"),
        None => tracing::warn!(
            "ffmpeg/ffprobe not found (beside hyrustd, on PATH, or `ffmpeg` in hyrust.toml): videos get no thumbnails"
        ),
    }
    // Tell the person once, in the app: a notice that stays until dismissed.
    // It is taken away again when a later start finds ffmpeg.
    let told = library.notices()?.into_iter().find(|n| n.key.as_deref() == Some("ffmpeg") && n.source.is_none());
    match (library.ffmpeg_path().is_some(), told) {
        (false, None) => {
            let how = if cfg!(windows) {
                "Run `winget install Gyan.FFmpeg` in a terminal (or put ffmpeg.exe and ffprobe.exe beside hyrustd.exe), then quit Hyrust from its tray icon and start it again."
            } else {
                "Install ffmpeg with your package manager (or put ffmpeg and ffprobe beside hyrustd), then restart Hyrust."
            };
            library.add_notice(
                hyrust_api_types::NoticeInfo {
                    kind: hyrust_api_types::NoticeKind::Warn,
                    title: "ffmpeg was not found: videos have no thumbnails".into(),
                    body: Some(format!("Pictures are not affected. {how}")),
                    ttl_ms: Some(0),
                    key: Some("ffmpeg".into()),
                    ..Default::default()
                },
                None,
            )?;
        }
        (true, Some(n)) => {
            library.delete_notice(n.id)?;
        }
        _ => {}
    }
    let library = Arc::new(library);
    logger.restore(library.server_log_level().unwrap_or_default());
    hyrust_api::server_log::install(logger);
    let net = DaemonConfig::load(&args.root)?.network;
    tracing::info!(
        user_agent = %net.user_agent,
        per_domain_concurrency = net.per_domain_concurrency,
        per_domain_min_delay_ms = net.per_domain_min_delay_ms,
        "network rules"
    );
    let fetcher = Arc::new(hyrust_net::Fetcher::new(net).context("building http client")?);
    fetcher.set_usage_path(args.root.join("bandwidth.json"));
    // Routes, cookies and headers live in the library; apply what is stored.
    {
        let settings = library
            .network_settings()
            .context("reading network settings")?;
        let cookies = library.cookies().context("reading cookies")?;
        fetcher
            .apply(&settings, &cookies)
            .context("applying network settings")?;
    }
    let downloaders = hyrust_jobs::Runner::load_downloaders(&library);
    tracing::info!(
        url_classes = downloaders.url_classes.len(),
        parsers = downloaders.parsers.len(),
        gugs = downloaders.gugs.len(),
        "downloader definitions"
    );
    let jobs = hyrust_jobs::Runner::with_downloaders(
        Arc::clone(&library),
        fetcher,
        args.job_workers,
        downloaders,
    );
    jobs.start();
    let nexus = hyrust_api::nexus_for(&library, &jobs);
    nexus.start();
    let state = Arc::new(AppState {
        nexus,
        library,
        config: ApiConfig {
            no_auth: args.no_auth,
            bind: Some(args.bind),
            booru_port: (!args.no_booru).then(|| args.booru_bind.map_or(8872, |a| a.port())),
            hydrus_bind: if args.no_hydrus_api {
                None
            } else {
                Some(
                    args.hydrus_bind
                        .unwrap_or_else(|| SocketAddr::new(args.bind.ip(), 45869)),
                )
            },
            secure_cookies: args.tls || args.tls_cert.is_some() || args.tls_key.is_some(),
            https: args.tls || args.tls_cert.is_some() || args.tls_key.is_some(),
            discovery: discovery_addr(&args).is_some(),
            public_url: args.public_url.as_deref().map(|u| u.trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty()),
            booru_public_url: args.booru_public_url.as_deref().map(|u| u.trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty()),
            desktop: args.control_stdin,
            allowed_origins: args.allow_origin.clone(),
        },
        jobs,
        hydrus: hyrust_api::hydrus::HydrusState::new(),
        metrics: Default::default(),
        setup: Default::default(),
        backup: Default::default(),
                guard: Default::default(),
    });
    let _backups = hyrust_api::backup::spawn_scheduler(Arc::clone(&state));
    let web_dir = match args.web_dir.clone() {
        Some(d) if d.join("index.html").is_file() => Some(d),
        Some(d) => bail!("{} does not contain index.html", d.display()),
        None => None,
    };
    let tls = if args.tls || args.tls_cert.is_some() || args.tls_key.is_some() {
        let opts = hyrust_api::tls::TlsOptions {
            cert: args.tls_cert.clone(),
            key: args.tls_key.clone(),
            names: args.tls_name.clone(),
        };
        let t = hyrust_api::tls::load(&opts, &args.root).map_err(|e| anyhow::anyhow!("tls: {e}"))?;
        if t.self_signed {
            tracing::info!(
                "https with a self-signed certificate ({}). Browsers warn once; the CLI and \
                 MCP server trust it with HYRUST_TLS_FINGERPRINT={}",
                t.cert_path.display(),
                t.fingerprint
            );
        } else {
            tracing::info!("https with {} (sha256 {})", t.cert_path.display(), t.fingerprint);
        }
        Some(t)
    } else {
        None
    };
    // what a run stopped hard (or a power cut) left half-written, cleared
    // in the background: reading the store's 512 folders takes a while
    let lib = Arc::clone(&state.library);
    tokio::task::spawn_blocking(move || {
        let cleared = lib.clear_stale_temps();
        if cleared > 0 {
            tracing::info!(files = cleared, "cleared temporary files an earlier run left");
        }
    });
    let lib = Arc::clone(&state.library);
    if let Err(e) = std::thread::Builder::new().name("colours".into()).spawn(move || colour_worker(lib)) {
        tracing::warn!(error = %e, "colour worker not started");
    }
    if args.control_stdin {
        return controlled(state, &args, web_dir, tls).await;
    }
    // The Hydrus-compatible API and the booru are conveniences: if a port
    // is taken (a Hydrus client on the same box, an older booru), say so
    // and carry on without it.
    let mut side = Vec::new();
    if let Some(addr) = discovery_addr(&args) {
        side.push(tokio::spawn(discover(Arc::clone(&state), addr, hyrust_api::shutdown_signal())));
    }
    if !args.no_hydrus_api {
        let hydrus_addr = args
            .hydrus_bind
            .unwrap_or_else(|| SocketAddr::new(args.bind.ip(), 45869));
        let (st, t) = (Arc::clone(&state), tls.clone());
        side.push(tokio::spawn(async move {
            if let Err(e) = hyrust_api::hydrus::serve(st, hydrus_addr, t.as_ref()).await {
                tracing::warn!(addr = %hydrus_addr, error = %e, "hydrus-compatible api not started");
            }
        }));
    }
    if !args.no_booru {
        let booru_addr = args.booru_bind.unwrap_or_else(|| SocketAddr::new(args.bind.ip(), 8872));
        let (st, t, dir) = (Arc::clone(&state), tls.clone(), args.booru_dir.clone());
        side.push(tokio::spawn(async move {
            if let Err(e) = hyrust_api::booru::serve(st, booru_addr, dir, t.as_ref()).await {
                tracing::warn!(addr = %booru_addr, error = %e, "booru not started");
            }
        }));
    }
    let served = hyrust_api::serve(Arc::clone(&state), args.bind, web_dir, tls.as_ref()).await;
    // the other listeners heard the same stop; give them their grace too
    for mut task in side {
        if tokio::time::timeout(hyrust_api::tls::STOP_GRACE + std::time::Duration::from_secs(1), &mut task).await.is_err() {
            task.abort();
        }
    }
    finish(&state).await;
    served?;
    Ok(())
}
