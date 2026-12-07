//! Hyrust for desktops. Starts the daemon (the library, the management app
//! and the booru) and sits in the system tray, so someone who installed
//! Hyrust never has to open a terminal. Right-click the icon for:
//!
//! * open Hyrust (the management app) or the booru in the browser;
//! * stop or start the booru, or Hyrust (the management app and its APIs),
//!   each on its own;
//! * quit, which stops both.
//!
//! The daemon runs as a child process with `--control-stdin`; the menu
//! sends it commands and reads back which listeners are up. If this app
//! goes away, the daemon's stdin closes and it shuts down too.
//!
//! Settings live in `desktop.toml` in the data folder (`%APPDATA%\Hyrust`,
//! `~/Library/Application Support/Hyrust`, `~/.local/share/hyrust`),
//! written with the defaults on first run: the library beside it, and
//! everything on this computer only (127.0.0.1), where no sign-in is
//! needed. Set `host = "0.0.0.0"` to reach it from other devices; then the
//! daemon asks for keys and accounts, and the first run writes an admin key
//! to `admin-key.txt`.
//!
//! The library can live anywhere, an external drive included: the welcome
//! screen and Settings > Library choose it, and the daemon then prints
//! `library <path>`, which this app saves and restarts it on. A library
//! away from the default whose drive is not plugged in is never replaced by
//! a new empty one: the tray says so and offers to try again.
//!
//! On Windows the pages open in the app's own windows (see `window`), not
//! in the browser; `window = false` in the settings goes back to the
//! browser. Elsewhere the browser is used.
//!
//! **A Hyrust that runs somewhere else** (a NAS, a server): set
//! `server = "http://nas:8787"` in the settings, or start this once as
//! `hyrust-desktop --server http://nas:8787`. Then no daemon is started
//! here: the tray only opens that server's management app and booru
//! (`booru_server`, by default the same host on the booru's port), which
//! ask for a sign-in themselves.
//!
//! Servers do not use this: run `hyrustd` directly (see the README).

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};

#[cfg(windows)]
mod window;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    /// Where the library lives.
    library: PathBuf,
    /// 127.0.0.1: this computer only, no sign-in. 0.0.0.0: other devices
    /// too, with keys and accounts.
    host: String,
    api_port: u16,
    booru_port: u16,
    hydrus_port: u16,
    /// Start the booru with Hyrust.
    booru: bool,
    /// Open the pages in the app's own windows (Windows), not the browser.
    window: bool,
    /// A Hyrust running somewhere else (`http://nas:8787`): nothing is
    /// started here, the tray opens that one.
    #[serde(skip_serializing_if = "Option::is_none")]
    server: Option<String>,
    /// That server's booru, when it is not the same host on port 8872.
    #[serde(skip_serializing_if = "Option::is_none")]
    booru_server: Option<String>,
}

impl Settings {
    fn defaults(data: &Path) -> Self {
        Self { library: data.join("library"), host: "127.0.0.1".into(), api_port: 8787, booru_port: 8872, hydrus_port: 45869, booru: true, window: true, server: None, booru_server: None }
    }

    fn loopback(&self) -> bool {
        self.host.parse::<std::net::IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(self.host == "localhost")
    }

    /// The two pages of a Hyrust running somewhere else, if one is set.
    fn remote(&self) -> Option<(String, String)> {
        let server = self.server.as_deref().map(str::trim).filter(|s| s.starts_with("http://") || s.starts_with("https://"))?;
        let manage = format!("{}/", server.trim_end_matches('/'));
        let booru = match self.booru_server.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(b) => format!("{}/", b.trim_end_matches('/')),
            None => {
                // the same host, on the booru's port
                let (scheme, rest) = server.split_once("://")?;
                let host = rest.split('/').next().unwrap_or(rest);
                let host = match host.rsplit_once(':') {
                    Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) => h,
                    _ => host,
                };
                format!("{scheme}://{host}:8872/")
            }
        };
        Some((manage, booru))
    }

    /// The address a browser on this computer uses.
    fn local_host(&self) -> &str {
        if self.host == "0.0.0.0" || self.host == "::" { "127.0.0.1" } else { &self.host }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self::defaults(&data_dir())
    }
}

fn data_dir() -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(home).join("Hyrust")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Hyrust")
    } else {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("hyrust")
    }
}

fn load_settings(data: &Path) -> Result<Settings> {
    let path = data.join("desktop.toml");
    if path.exists() {
        let text = std::fs::read_to_string(&path)?;
        return toml::from_str(&text).with_context(|| format!("reading {}", path.display()));
    }
    let s = Settings::defaults(data);
    save_settings(data, &s)?;
    Ok(s)
}

fn save_settings(data: &Path, s: &Settings) -> Result<()> {
    let text = format!(
        "# Hyrust desktop settings. Restart Hyrust after changing them.\n\
         # host = \"127.0.0.1\" keeps everything on this computer, with no sign-in.\n\
         # host = \"0.0.0.0\" lets other devices in; then keys and accounts are needed.\n\
         # server = \"http://nas:8787\" shows a Hyrust that runs somewhere else: nothing is started here.\n\
         # window = false opens the pages in the browser, not in the app's own windows.\n{}",
        toml::to_string_pretty(s)?
    );
    std::fs::write(data.join("desktop.toml"), text)?;
    Ok(())
}

/// A library away from the default folder that is not there: an external
/// drive not plugged in, or a folder moved. Starting the daemon on it would
/// make a new, empty library in its place.
fn library_missing(s: &Settings, data: &Path) -> bool {
    s.library != Settings::defaults(data).library && !s.library.join("hyrust.redb").is_file()
}

/// The library on another drive letter: an external drive plugged into a
/// different port (or another computer) often comes up under a new letter.
/// The same path is looked for on every other drive; found on exactly one,
/// that is the library.
fn relocated(library: &Path) -> Option<PathBuf> {
    let text = library.to_str()?;
    let (letter, rest) = (text.chars().next()?, text.get(1..)?);
    if !letter.is_ascii_alphabetic() || !rest.starts_with(':') {
        return None;
    }
    let mut found = ('A'..='Z')
        .filter(|l| !l.eq_ignore_ascii_case(&letter))
        .map(|l| PathBuf::from(format!("{l}{rest}")))
        .filter(|p| p.join("hyrust.redb").is_file());
    match (found.next(), found.next()) {
        (Some(p), None) => Some(p),
        _ => None,
    }
}

/// Tell the user something the tray cannot show well.
fn alert(text: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide = |s: &str| std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect::<Vec<u16>>();
        let (body, title) = (wide(text), wide("Hyrust"));
        // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                std::ptr::null_mut(),
                body.as_ptr(),
                title.as_ptr(),
                windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONWARNING,
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        let quoted = text.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = Command::new("osascript").args(["-e", &format!("display alert \"Hyrust\" message \"{quoted}\"")]).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = text;
}

/// `library <path>`: the daemon wants to be restarted on another library.
fn parse_library(line: &str) -> Option<PathBuf> {
    let path = line.trim_end_matches(['\r', '\n']).strip_prefix("library ")?;
    (!path.trim().is_empty()).then(|| PathBuf::from(path))
}

/// Which listeners the daemon says are up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Up {
    hyrust: bool,
    booru: bool,
}

fn parse_state(line: &str) -> Option<Up> {
    let rest = line.trim().strip_prefix("state ")?;
    let mut up = Up::default();
    for kv in rest.split_whitespace() {
        match kv {
            "hyrust=on" => up.hyrust = true,
            "booru=on" => up.booru = true,
            _ => {}
        }
    }
    Some(up)
}

struct Daemon {
    child: Child,
    stdin: ChildStdin,
    up: Arc<Mutex<Option<Up>>>,
    /// A library the daemon asked to be restarted on.
    switch: Arc<Mutex<Option<PathBuf>>>,
}

impl Daemon {
    fn start(s: &Settings, data: &Path) -> Result<Self> {
        let dir = std::env::current_exe()?.parent().map(Path::to_path_buf).unwrap_or_default();
        let exe = dir.join(format!("hyrustd{}", std::env::consts::EXE_SUFFIX));
        if !exe.exists() {
            bail!("{} is missing; reinstall Hyrust", exe.display());
        }
        let log = std::fs::OpenOptions::new().create(true).append(true).open(data.join("hyrustd.log"))?;
        let key_file = data.join("admin-key.txt");
        let mut cmd = Command::new(&exe);
        cmd.arg("--root")
            .arg(&s.library)
            .arg("--init")
            .args(["--bind", &format!("{}:{}", s.host, s.api_port)])
            .args(["--hydrus-bind", &format!("{}:{}", s.host, s.hydrus_port)])
            .args(["--booru-bind", &format!("{}:{}", s.host, s.booru_port)])
            .arg("--control-stdin");
        // beside the exe (Windows, Linux) or in the app bundle's Resources (macOS)
        if let Some(web) = [dir.join("web"), dir.join("../Resources/web")].into_iter().find(|w| w.join("index.html").exists()) {
            cmd.arg("--web-dir").arg(&web);
        }
        if !s.booru {
            cmd.arg("--no-booru");
        }
        if s.loopback() {
            // Only this computer can connect: no keys or sign-in needed.
            cmd.arg("--no-auth");
        } else if !key_file.exists() {
            // Reachable from other devices: make the first admin key once.
            cmd.args(["--create-key", "desktop"]);
        } else {
            // A library switched to (imported from Hydrus, new, restored)
            // may have no key at all: make its first one, so it can be
            // reached. A library that has keys is left as it is.
            cmd.args(["--create-key-if-none", "desktop"]);
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(log);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().with_context(|| format!("starting {}", exe.display()))?;
        let stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
        let up = Arc::new(Mutex::new(None));
        let switch = Arc::new(Mutex::new(None));
        let (seen, asked) = (Arc::clone(&up), Arc::clone(&switch));
        let library = s.library.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
                if let Some(u) = parse_state(&line) {
                    *seen.lock().expect("state lock") = Some(u);
                } else if let Some(root) = parse_library(&line) {
                    *asked.lock().expect("switch lock") = Some(root);
                } else if line.len() == 64 && line.bytes().all(|b| b.is_ascii_hexdigit()) {
                    // A new key is printed once; keep it for the owner,
                    // under the library it opens.
                    use std::io::Write;
                    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&key_file) {
                        let _ = writeln!(f, "# admin key for the library at {}", library.display());
                        let _ = writeln!(f, "{line}");
                    }
                }
            }
            // stdout closed: the daemon has exited
            *seen.lock().expect("state lock") = Some(Up::default());
        });
        Ok(Self { child, stdin, up, switch })
    }

    fn switch(&self) -> Option<PathBuf> {
        self.switch.lock().expect("switch lock").take()
    }

    fn send(&mut self, command: &str) {
        let _ = writeln!(self.stdin, "{command}");
        let _ = self.stdin.flush();
    }

    fn up(&self) -> Option<Up> {
        *self.up.lock().expect("state lock")
    }

    fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Ask it to stop, and make sure it has after a while.
    fn quit(mut self) {
        self.send("quit");
        drop(self.stdin);
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
    }
}

fn open_url(url: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide = |s: &str| std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect::<Vec<u16>>();
        let (verb, target) = (wide("open"), wide(url));
        // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call.
        unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            );
        }
    }
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(url).spawn();
}

/// Show a page: in the app's own window where there is one (Windows, unless
/// the settings say otherwise), else in the browser.
fn show(settings: &Settings, data: &Path, key: &str, title: &str, url: &str) {
    #[cfg(windows)]
    if settings.window {
        let (rgba, n) = icon_rgba();
        match window::open(key, title, url, data, &rgba, n) {
            Ok(()) => return,
            // no WebView2 on this machine: the browser still works
            Err(e) => eprintln!("hyrust-desktop: {e:#}; opening the browser instead"),
        }
    }
    let _ = (settings, data, key, title);
    open_url(url);
}

/// The tray icon, drawn here: a rounded pink square with a white "H".
fn icon() -> Icon {
    let (rgba, n) = icon_rgba();
    Icon::from_rgba(rgba, n, n).expect("a 32x32 icon")
}

fn icon_rgba() -> (Vec<u8>, u32) {
    const N: u32 = 32;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    let r = 7.0f32;
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // distance outside the rounded square, for a soft edge
            let dx = (r - fx).max(fx - (N as f32 - r)).max(0.0);
            let dy = (r - fy).max(fy - (N as f32 - r)).max(0.0);
            let out = (dx * dx + dy * dy).sqrt() - r;
            let alpha = (0.5 - out).clamp(0.0, 1.0);
            let h = (8..=12).contains(&x) || (19..=23).contains(&x);
            let bar = (14..=17).contains(&y) && (8..=23).contains(&x);
            let stem = h && (7..=24).contains(&y);
            let (cr, cg, cb) = if stem || bar { (255, 255, 255) } else { (255, 79, 147) };
            rgba.extend_from_slice(&[cr, cg, cb, (alpha * 255.0) as u8]);
        }
    }
    (rgba, N)
}

/// Let the platform's events through for up to `wait`: the tray's menu
/// clicks arrive this way. On Linux the tray runs on its own thread.
fn pump(wait: Duration) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage,
        };
        // SAFETY: plain Win32 message pumping on this thread with a local MSG.
        unsafe {
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, wait.as_millis() as u32, QS_ALLINPUT);
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    #[cfg(target_os = "macos")]
    mac::pump(wait);
    #[cfg(all(unix, not(target_os = "macos")))]
    std::thread::sleep(wait);
}

#[cfg(target_os = "macos")]
mod mac {
    use std::time::Duration;

    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEventMask};
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode};

    /// A menu-bar app: no Dock icon, and the run loop going before the
    /// tray icon is made, as AppKit wants.
    pub fn init() {
        let mtm = MainThreadMarker::new().expect("the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        pump(Duration::from_millis(10));
    }

    pub fn pump(wait: Duration) {
        let mtm = MainThreadMarker::new().expect("the main thread");
        let app = NSApplication::sharedApplication(mtm);
        let mut until = NSDate::dateWithTimeIntervalSinceNow(wait.as_secs_f64());
        // SAFETY: AppKit event dispatch on the main thread, as NSApplication::run does.
        unsafe {
            while let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&until), NSDefaultRunLoopMode, true) {
                app.sendEvent(&event);
                until = NSDate::distantPast();
            }
        }
    }
}

fn main() -> Result<()> {
    let data = data_dir();
    std::fs::create_dir_all(&data)?;
    let mut settings = load_settings(&data)?;
    // `--server http://nas:8787 [--booru http://nas:8872]`: remembered.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    if let Some(server) = flag("--server") {
        settings.server = Some(server).filter(|s| !s.is_empty() && s != "none");
        settings.booru_server = flag("--booru");
        save_settings(&data, &settings)?;
    }
    #[cfg(target_os = "macos")]
    mac::init();
    #[cfg(windows)]
    window::dpi_aware();

    // A Hyrust that runs somewhere else: nothing to start, only to show.
    if let Some((manage_url, booru_url)) = settings.remote() {
        let open_hyrust = MenuItem::new("Open Hyrust", true, None);
        let open_booru = MenuItem::new("Open booru", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[&open_hyrust, &open_booru, &PredefinedMenuItem::separator(), &quit])?;
        let tray = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip(format!("Hyrust: {manage_url}")).with_icon(icon()).build()?;
        show(&settings, &data, "hyrust", "Hyrust", &manage_url);
        loop {
            pump(Duration::from_millis(50));
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if ev.id == open_hyrust.id() {
                    show(&settings, &data, "hyrust", "Hyrust", &manage_url);
                } else if ev.id == open_booru.id() {
                    show(&settings, &data, "booru", "Hyrust booru", &booru_url);
                } else if ev.id == quit.id() {
                    let _ = tray.set_visible(false);
                    #[cfg(windows)]
                    window::close_all();
                    return Ok(());
                }
            }
        }
    }

    let host = settings.local_host().to_string();
    let scheme = "http";
    let manage_url = format!("{scheme}://{host}:{}/", settings.api_port);
    let booru_url = format!("{scheme}://{host}:{}/", settings.booru_port);
    let missing_text = |s: &Settings| {
        format!(
            "Hyrust's library is not at {}.\n\nIf it is on an external drive, plug the drive in, then choose \
             \"Try again\" in the Hyrust tray menu. To start over with a library on this computer instead, \
             choose \"Use a library on this computer\".",
            s.library.display()
        )
    };

    let open_hyrust = MenuItem::new("Open Hyrust", true, None);
    let open_booru = MenuItem::new("Open booru", settings.booru, None);
    let toggle_booru = MenuItem::new("Stop booru", true, None);
    let toggle_hyrust = MenuItem::new("Stop Hyrust", true, None);
    let use_local = MenuItem::new("Use a library on this computer", false, None);
    let quit = MenuItem::new("Quit (stop both)", true, None);
    let menu = Menu::new();
    menu.append_items(&[
        &open_hyrust,
        &open_booru,
        &PredefinedMenuItem::separator(),
        &toggle_booru,
        &toggle_hyrust,
        &use_local,
        &PredefinedMenuItem::separator(),
        &quit,
    ])?;
    let tray = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("Hyrust: starting").with_icon(icon()).build()?;

    // Start the daemon, unless the library's drive is missing: then say so
    // and wait for "Try again" or "Use a library on this computer".
    let start = |s: &Settings| -> Result<Option<Daemon>> {
        if library_missing(s, &data) {
            toggle_hyrust.set_text("Try again");
            toggle_booru.set_enabled(false);
            use_local.set_enabled(true);
            let _ = tray.set_tooltip(Some("Hyrust: library drive not found"));
            return Ok(None);
        }
        std::fs::create_dir_all(&s.library)?;
        toggle_booru.set_enabled(true);
        use_local.set_enabled(false);
        Daemon::start(s, &data).map(Some)
    };
    // A library whose drive came up under another letter is followed there.
    let follow = |s: &mut Settings| -> Result<()> {
        if library_missing(s, &data)
            && let Some(found) = relocated(&s.library)
        {
            s.library = found;
            save_settings(&data, s)?;
        }
        Ok(())
    };
    follow(&mut settings)?;
    let mut daemon = start(&settings)?;
    if daemon.is_none() {
        alert(&missing_text(&settings));
    }

    let mut shown: Option<Up> = None;
    let mut started = Instant::now();
    let mut restarts = 0u32;
    loop {
        pump(Duration::from_millis(50));
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            let Some(d) = daemon.as_mut() else {
                // No daemon: the library's drive is missing.
                if ev.id == toggle_hyrust.id() || ev.id == open_hyrust.id() {
                    follow(&mut settings)?;
                    daemon = start(&settings)?;
                    if daemon.is_none() {
                        alert(&missing_text(&settings));
                    } else if ev.id == open_hyrust.id() {
                        show(&settings, &data, "hyrust", "Hyrust", &manage_url);
                    }
                    (started, restarts, shown) = (Instant::now(), 0, None);
                } else if ev.id == use_local.id() {
                    settings.library = Settings::defaults(&data).library;
                    save_settings(&data, &settings)?;
                    daemon = start(&settings)?;
                    (started, restarts, shown) = (Instant::now(), 0, None);
                    show(&settings, &data, "hyrust", "Hyrust", &manage_url);
                } else if ev.id == quit.id() {
                    let _ = tray.set_visible(false);
                    return Ok(());
                }
                continue;
            };
            let up = d.up().unwrap_or_default();
            if ev.id == open_hyrust.id() {
                if !up.hyrust {
                    d.send("start hyrust");
                }
                show(&settings, &data, "hyrust", "Hyrust", &manage_url);
            } else if ev.id == open_booru.id() {
                if !up.booru {
                    d.send("start booru");
                }
                show(&settings, &data, "booru", "Hyrust booru", &booru_url);
            } else if ev.id == toggle_booru.id() {
                d.send(if up.booru { "stop booru" } else { "start booru" });
            } else if ev.id == toggle_hyrust.id() {
                if !d.running() {
                    // gave up restarting it: try again now
                    daemon = start(&settings)?;
                    (started, restarts) = (Instant::now(), 0);
                } else {
                    d.send(if up.hyrust { "stop hyrust" } else { "start hyrust" });
                }
            } else if ev.id == quit.id() {
                let _ = tray.set_visible(false);
                #[cfg(windows)]
                window::close_all();
                if let Some(d) = daemon.take() {
                    d.quit();
                }
                return Ok(());
            }
        }
        let Some(d) = daemon.as_mut() else { continue };
        // The welcome screen or Settings > Library chose another library:
        // remember it and restart the daemon there.
        if let Some(root) = d.switch() {
            settings.library = root;
            save_settings(&data, &settings)?;
            if let Some(old) = daemon.take() {
                old.quit();
            }
            daemon = start(&settings)?;
            (started, restarts, shown) = (Instant::now(), 0, None);
            continue;
        }
        // The daemon died (a crash, or another copy holds the library):
        // start it again a few times, then leave it to the menu (its log is
        // hyrustd.log in the data folder).
        if !d.running() && restarts < 3 && started.elapsed() > Duration::from_secs(5) {
            daemon = start(&settings)?;
            started = Instant::now();
            restarts += 1;
            continue;
        }
        let up = d.up();
        if up != shown && up.is_some() {
            let u = up.unwrap_or_default();
            toggle_booru.set_text(if u.booru { "Stop booru" } else { "Start booru" });
            toggle_hyrust.set_text(if u.hyrust { "Stop Hyrust" } else { "Start Hyrust" });
            let tip = match (u.hyrust, u.booru) {
                (true, true) => "Hyrust: running, booru on",
                (true, false) => "Hyrust: running, booru off",
                (false, true) => "Hyrust: stopped, booru on",
                (false, false) => "Hyrust: stopped",
            };
            let _ = tray.set_tooltip(Some(tip));
            shown = up;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_lines() {
        assert_eq!(parse_state("state hyrust=on booru=off"), Some(Up { hyrust: true, booru: false }));
        assert_eq!(parse_state("state hyrust=off booru=on\n"), Some(Up { hyrust: false, booru: true }));
        assert_eq!(parse_state("something else"), None);
    }

    #[test]
    fn settings_round_trip_and_loopback() {
        let s = Settings::defaults(Path::new("/data"));
        assert!(s.loopback());
        let back: Settings = toml::from_str(&toml::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(back.api_port, 8787);
        let lan = Settings { host: "0.0.0.0".into(), ..s };
        assert!(!lan.loopback());
        assert_eq!(lan.local_host(), "127.0.0.1");
    }

    #[test]
    fn library_lines() {
        assert_eq!(parse_library("library E:\\Hydrus\\hyrust\r\n"), Some(PathBuf::from(r"E:\Hydrus\hyrust")));
        assert_eq!(parse_library("library /Volumes/Drive/my lib"), Some(PathBuf::from("/Volumes/Drive/my lib")));
        assert_eq!(parse_library("library "), None);
        assert_eq!(parse_library("state hyrust=on booru=on"), None);
    }

    #[test]
    fn a_missing_drive_is_noticed_and_the_default_library_never_is() {
        let data = std::env::temp_dir().join(format!("hyrust-desktop-{}", std::process::id()));
        let s = Settings::defaults(&data);
        assert!(!library_missing(&s, &data), "the default library is made when missing");
        let away = Settings { library: data.join("no-such-drive").join("hyrust"), ..s };
        assert!(library_missing(&away, &data));
    }

    #[test]
    fn the_icon_is_32_square() {
        let _ = icon();
    }
}
