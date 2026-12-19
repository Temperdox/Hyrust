//! What the app remembers between runs: saved connections, which view was
//! shown, and how to host a server here. Kept in `app.toml` in the data
//! folder, beside the desktop app's own settings. A connection's
//! credential is not in that file where the system has a store for such
//! things (`vault`): the file names the server, the store holds the key.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::stream::Scope;
use crate::vault;

pub const API_PORT: u16 = 8787;
pub const BOORU_PORT: u16 = 8872;
pub const HYDRUS_PORT: u16 = 45869;

/// The two faces of a Hyrust. The app shows one at a time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum View {
    #[default]
    Hyrust,
    Booru,
}

/// One Hyrust somewhere. Either address may be missing: someone with only
/// booru access knows only the booru's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    pub name: String,
    /// The management API's address, `http://host:8787`.
    #[serde(default)]
    pub hyrust: String,
    /// The booru's address; empty for the same host on the usual port.
    #[serde(default)]
    pub booru: String,
    /// An access key or a session token; empty for none (a guest, or a
    /// server on this computer that asks for no sign-in). In memory only
    /// where there is a `vault`; written to the file where there is none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub credential: String,
    /// The same server's management API and booru on its own network, for
    /// the owner reaching it from further away (Tailscale, a domain): tried
    /// when the usual address does not answer. Found by asking the server
    /// (`/server/local`) and checked to be the same one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub local: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub local_booru: String,
    /// The key the server proves itself with (hex): `local` is asked to
    /// prove it holds it before the credential is sent there.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proof_key: String,
}

impl Connection {
    /// Where the booru is: as saved, or beside the management API.
    pub fn booru_address(&self) -> Option<String> {
        if !self.booru.is_empty() {
            Some(self.booru.clone())
        } else if !self.hyrust.is_empty() {
            Some(beside(&self.hyrust, BOORU_PORT))
        } else {
            None
        }
    }

    /// Where the management API is: as saved, or beside the booru.
    pub fn hyrust_address(&self) -> Option<String> {
        if !self.hyrust.is_empty() {
            Some(self.hyrust.clone())
        } else if !self.booru.is_empty() {
            Some(beside(&self.booru, API_PORT))
        } else {
            None
        }
    }
}

/// How a server hosted from this app runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Host {
    pub library: PathBuf,
    /// Reachable from other devices (binds 0.0.0.0, asks for keys and
    /// accounts) instead of this computer only (127.0.0.1, no sign-in).
    pub others: bool,
    pub api_port: u16,
    pub booru_port: u16,
    pub hydrus_port: u16,
    /// Start hosting when the app starts. Only ever the user's choice.
    pub on_start: bool,
    /// The question asked the first time "Host a server" is pressed (start
    /// it when the app opens? at sign-in?) was answered: not asked again.
    pub start_asked: bool,
    /// Stop the server when the window closes, instead of keeping it
    /// running from the tray icon.
    pub stop_on_close: bool,
    /// Serve HTTPS: with the certificate and key below, or a self-signed
    /// one the server makes once (kept in the library's `tls` folder),
    /// which this app trusts by its fingerprint and browsers warn about.
    pub https: bool,
    /// A certificate chain and its private key (PEM), both or neither.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tls_cert: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tls_key: String,
    /// Apps find the server by its name alone: the discovery listener
    /// says on `discovery_port` which ports it uses. Off: only those who
    /// know its ports find it.
    pub discovery: bool,
    pub discovery_port: u16,
}

impl Host {
    pub fn defaults(data: &Path) -> Self {
        Self {
            library: data.join("library"),
            others: false,
            api_port: API_PORT,
            booru_port: BOORU_PORT,
            hydrus_port: HYDRUS_PORT,
            on_start: false,
            start_asked: false,
            stop_on_close: false,
            https: false,
            tls_cert: String::new(),
            tls_key: String::new(),
            discovery: true,
            discovery_port: hyrust_api_types::DISCOVERY_PORT,
        }
    }

    pub fn scheme(&self) -> &'static str {
        if self.https { "https" } else { "http" }
    }

    pub fn bind_host(&self) -> &'static str {
        if self.others { "0.0.0.0" } else { "127.0.0.1" }
    }

    /// The hosted server as this computer reaches it.
    pub fn connection(&self, credential: &str) -> Connection {
        Connection {
            name: "Local Host".into(),
            hyrust: format!("{}://127.0.0.1:{}", self.scheme(), self.api_port),
            booru: format!("{}://127.0.0.1:{}", self.scheme(), self.booru_port),
            credential: credential.to_string(),
            ..Connection::default()
        }
    }
}

impl Default for Host {
    fn default() -> Self {
        Self::defaults(&data_dir())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub view: View,
    /// The management view's connection shows Nexus, the game library,
    /// in place of the file pages (the switch's third choice).
    pub nexus: bool,
    /// The management view's connection shows Vellum, the stories, in
    /// place of the file pages (the switch's third choice since
    /// 2026-12-15). Never on with `nexus`; a config from before it has
    /// none and reads as off.
    pub vellum: bool,
    /// It shows Control, the server's own pages (since 2026-12-17); at most
    /// one of the three is on.
    pub control: bool,
    /// The app is dark unless someone chooses light.
    pub dark: bool,
    /// The address of the server each view was last connected to: the one
    /// its list of saved connections puts first.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_hyrust: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_booru: String,
    /// The volume video and sound play at, 0 to 1.
    pub volume: f32,
    /// The window's size in points when the app last closed, and whether
    /// it filled the screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<[f32; 2]>,
    pub maximized: bool,
    /// What the booru was searching for.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub booru_query: String,
    pub host: Host,
    /// The management view's page as it was.
    pub page: crate::search::PageState,
    /// How the duplicates page was set: its bulk policy and toggles.
    pub duplicates: crate::duplicates::Kept,
    /// The pictures behind the app, if they were turned on.
    pub backdrop: crate::backdrop::Settings,
    /// The search box of a search page is folded to its one line.
    pub search_folded: bool,
    /// The rail's admin group is open (it is, the first time).
    pub rail_admin_open: bool,
    /// The booru's slideshow, as it was last set.
    pub slideshow: crate::slideshow::Settings,
    /// The booru grid's layout settings.
    #[serde(default)]
    pub booru_layout: crate::site::GridLayout,
    /// Vellum's authors page shows big picture cards (else the compact grid).
    pub vellum_authors_hero: bool,
    /// Stream mode: what is blurred or hidden on this screen, in the
    /// management view.
    pub stream: crate::stream::Mode,
    /// The booru view's own stream mode: its own profiles and switches,
    /// apart from the management view's. A file from before it was kept
    /// starts it as a copy of `stream`.
    pub booru_stream: Option<crate::stream::Mode>,
    /// Nexus's and Vellum's own, begun as copies of `stream` likewise (the
    /// status bar's pill was the management view's in them before).
    pub nexus_stream: Option<crate::stream::Mode>,
    pub vellum_stream: Option<crate::stream::Mode>,
    /// Which finished downloads have been looked at.
    pub downloads: crate::downloads::Acknowledged,
    /// Which of the game library's finished work has been looked at.
    #[serde(default, skip_serializing_if = "crate::downloads::Acknowledged::is_empty")]
    pub nexus_downloads: crate::downloads::Acknowledged,
    #[serde(rename = "connection")]
    pub connections: Vec<Connection>,
    /// The apps this one replaces whose settings were brought in (once
    /// each): `desktop` (hyrust-desktop) and `connect` (Hyrust Connect).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub migrated: Vec<String>,
}

/// hyrust-desktop's `desktop.toml`, in the same data folder as this app's.
#[derive(Deserialize)]
struct OldDesktop {
    library: Option<PathBuf>,
    host: Option<String>,
    api_port: Option<u16>,
    booru_port: Option<u16>,
    hydrus_port: Option<u16>,
    /// A Hyrust somewhere else: the desktop app started nothing here then.
    server: Option<String>,
    booru_server: Option<String>,
}

/// Hyrust Connect's `connections.toml`.
#[derive(Deserialize)]
struct OldConnect {
    active: Option<usize>,
    #[serde(default)]
    view: String,
    #[serde(default, rename = "connection")]
    connections: Vec<OldConnection>,
}

#[derive(Deserialize)]
struct OldConnection {
    #[serde(default)]
    name: String,
    #[serde(default)]
    hyrust: String,
    #[serde(default)]
    booru: String,
}

/// Hyrust Connect's data folder, where this app's is the usual one. Not
/// for tests or another data folder (`HYRUST_APP_DATA`, `--data-dir`):
/// those never read the real one. `HYRUST_CONNECT_DATA` names it outright.
fn connect_dir(data: &Path) -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("HYRUST_CONNECT_DATA").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    if !cfg!(windows) || std::env::var_os("HYRUST_APP_DATA").is_some_and(|d| !d.is_empty()) {
        return None;
    }
    let usual = std::env::var_os("APPDATA").map(PathBuf::from)?.join("Hyrust");
    (whole(data) == whole(&usual)).then(|| usual.with_file_name("Hyrust Connect"))
}

/// In `migrated`: starting the server with the app is only ever the
/// user's own choice (see [`Config::migrate`]).
const HOST_OPT_IN: &str = "host-opt-in";

impl Config {
    /// Bring in the settings of the apps this one replaces, the first time
    /// it meets each: hyrust-desktop's server settings (`desktop.toml`, in
    /// this same data folder; its `admin-key.txt` is read where it is) and
    /// Hyrust Connect's saved connections. Their files are only read.
    /// Server settings already changed here are kept; connections already
    /// saved are not added twice. Gives whether anything was brought in.
    fn migrate(&mut self, data: &Path, connect: Option<&Path>) -> bool {
        let mut changed = false;
        let file = data.join("desktop.toml");
        if !self.migrated.iter().any(|m| m == "desktop")
            && let Some(old) = std::fs::read_to_string(&file).ok().and_then(|t| toml::from_str::<OldDesktop>(&t).ok())
        {
            if self.host == Host::defaults(data) {
                let h = &mut self.host;
                if let Some(l) = old.library.filter(|l| !l.as_os_str().is_empty()) {
                    h.library = l;
                }
                if let Some(bind) = &old.host {
                    h.others = !bind.parse::<std::net::IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(bind == "localhost");
                }
                h.api_port = old.api_port.unwrap_or(h.api_port);
                h.booru_port = old.booru_port.unwrap_or(h.booru_port);
                h.hydrus_port = old.hydrus_port.unwrap_or(h.hydrus_port);
                // not `on_start`: the desktop app started its server
                // whenever it opened, but nobody chose that, so it stays
                // off until they tick it themselves
            }
            if let Some(server) = old.server.filter(|s| !s.trim().is_empty()) {
                let booru = old.booru_server.unwrap_or_default();
                self.bring(Connection { name: host_of(&server).to_string(), hyrust: server.clone(), booru, ..Connection::default() });
                if self.last_hyrust.is_empty() {
                    self.last_hyrust = server;
                }
            }
            self.migrated.push("desktop".into());
            // nothing for the step below to undo
            self.migrated.push(HOST_OPT_IN.into());
            changed = true;
        }
        // Before HOST_OPT_IN, bringing in desktop.toml switched on starting
        // the server with the app, unasked. Where that happened, switch it
        // off once; ticking it again afterwards is kept.
        if self.migrated.iter().any(|m| m == "desktop") && !self.migrated.iter().any(|m| m == HOST_OPT_IN) {
            self.host.on_start = false;
            self.migrated.push(HOST_OPT_IN.into());
            changed = true;
        }
        if !self.migrated.iter().any(|m| m == "connect")
            && let Some(dir) = connect
            && let Some(old) = std::fs::read_to_string(dir.join("connections.toml")).ok().and_then(|t| toml::from_str::<OldConnect>(&t).ok())
        {
            for c in &old.connections {
                if c.hyrust.trim().is_empty() && c.booru.trim().is_empty() {
                    continue;
                }
                let name = if c.name.trim().is_empty() { host_of(if c.hyrust.is_empty() { &c.booru } else { &c.hyrust }).to_string() } else { c.name.clone() };
                // Connect put the booru beside the management address when none was given
                let booru = if c.booru.is_empty() && !c.hyrust.is_empty() { beside(&c.hyrust, BOORU_PORT) } else { c.booru.clone() };
                self.bring(Connection { name, hyrust: c.hyrust.clone(), booru, ..Connection::default() });
            }
            if let Some(c) = old.active.and_then(|i| old.connections.get(i)) {
                if self.last_hyrust.is_empty() && !c.hyrust.is_empty() {
                    self.last_hyrust = c.hyrust.clone();
                }
                if self.last_booru.is_empty() {
                    self.last_booru = if c.booru.is_empty() && !c.hyrust.is_empty() { beside(&c.hyrust, BOORU_PORT) } else { c.booru.clone() };
                }
            }
            if old.view == "booru" && self.connections.len() == old.connections.len() {
                // nothing of this app's own yet: open where Connect was
                self.view = View::Booru;
            }
            self.migrated.push("connect".into());
            changed = true;
        }
        changed
    }

    /// Add a connection from an old app, unless one to the same place is saved.
    fn bring(&mut self, c: Connection) {
        let same = |a: &str, b: &str| a.trim().trim_end_matches('/').eq_ignore_ascii_case(b.trim().trim_end_matches('/'));
        if !self.connections.iter().any(|k| same(&k.hyrust, &c.hyrust) && (same(&k.booru, &c.booru) || c.booru.is_empty() || k.booru.is_empty())) {
            self.connections.push(c);
        }
    }
}

impl Config {
    /// The stream mode a view keeps: each view has its own.
    pub fn stream_of(&mut self, scope: Scope) -> &mut crate::stream::Mode {
        match scope {
            Scope::Files => &mut self.stream,
            Scope::Booru => self.booru_stream.get_or_insert_default(),
            Scope::Nexus => self.nexus_stream.get_or_insert_default(),
            Scope::Vellum => self.vellum_stream.get_or_insert_default(),
        }
    }

    /// The stream mode of the view that is open.
    pub fn stream_scope(&self) -> Scope {
        match self.view {
            View::Booru => Scope::Booru,
            View::Hyrust if self.vellum => Scope::Vellum,
            View::Hyrust if self.nexus => Scope::Nexus,
            View::Hyrust => Scope::Files,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self { view: View::default(), nexus: false, vellum: false, control: false, dark: true, last_hyrust: String::new(), last_booru: String::new(), volume: 1.0, window: None, maximized: false, booru_query: String::new(), host: Host::default(), page: crate::search::PageState::default(), downloads: crate::downloads::Acknowledged::default(), nexus_downloads: crate::downloads::Acknowledged::default(), duplicates: crate::duplicates::Kept::default(), backdrop: crate::backdrop::Settings::default(), stream: crate::stream::Mode::default(), booru_stream: None, nexus_stream: None, vellum_stream: None, search_folded: false, rail_admin_open: true, slideshow: crate::slideshow::Settings::default(), booru_layout: crate::site::GridLayout::default(), vellum_authors_hero: true, connections: Vec::new(), migrated: Vec::new() }
    }
}

impl Config {
    pub fn load(data: &Path) -> Config {
        let read = std::fs::read_to_string(data.join("app.toml")).ok().and_then(|s| toml::from_str::<Config>(&s).ok());
        let mut config = read.unwrap_or_else(|| Config { host: Host::defaults(data), ..Config::default() });
        for kept in [&mut config.booru_stream, &mut config.nexus_stream, &mut config.vellum_stream] {
            kept.get_or_insert_with(|| config.stream.clone());
        }
        if vault::AVAILABLE {
            let mut in_file = false;
            for c in &mut config.connections {
                if c.credential.is_empty() {
                    c.credential = vault::get(&vault_name(data, c)).unwrap_or_default();
                    // kept before under the folder as it was typed: moved to its full name
                    let old = typed_name(data, c);
                    if c.credential.is_empty()
                        && old != vault_name(data, c)
                        && let Some(found) = vault::get(&old)
                    {
                        if vault::put(&vault_name(data, c), &found) {
                            vault::forget(&old);
                        }
                        c.credential = found;
                    }
                } else {
                    in_file = true;
                }
            }
            if in_file {
                // a file from before the store was used: saving moves its
                // credentials into the store and out of the file
                let _ = config.save(data);
            }
        }
        // someone coming from hyrust-desktop or Hyrust Connect: their
        // library, server settings and connections, brought in once
        if config.migrate(data, connect_dir(data).as_deref()) {
            let _ = config.save(data);
        }
        config
    }

    pub fn save(&self, data: &Path) -> Result<()> {
        std::fs::create_dir_all(data).with_context(|| format!("could not make {}", data.display()))?;
        let mut file = self.clone();
        if vault::AVAILABLE {
            for c in &mut file.connections {
                // an empty credential is not a reason to remove a kept one:
                // it may only have failed to be read this time. Forgetting
                // is done on purpose only (`forget`, signing out)
                if !c.credential.is_empty() && vault::put(&vault_name(data, c), &c.credential) {
                    c.credential.clear();
                }
                // not kept by the store: it stays in the file, as before
            }
        }
        let path = data.join("app.toml");
        std::fs::write(&path, toml::to_string(&file)?).with_context(|| format!("could not write {}", path.display()))
    }

    /// Forget a saved connection, and its credential with it.
    pub fn forget(&mut self, at: usize, data: &Path) {
        if at < self.connections.len() {
            let c = self.connections.remove(at);
            vault::forget(&vault_name(data, &c));
            vault::forget(&typed_name(data, &c));
        }
    }

    /// Keep a connection: one to the same place replaces the old one.
    /// Gives its position.
    /// Where `c` is among the saved connections: the same place by either
    /// face, as saved or as it is worked out from the other (one server is
    /// one connection, not a row for the management view and another for
    /// the booru), or the same name (found again where it moved: another
    /// port, or the booru at an address of its own, as a Tailscale sidecar
    /// has).
    pub fn find(&self, c: &Connection) -> Option<usize> {
        let same = |o: &Connection| (!c.hyrust.is_empty() && o.hyrust_address().as_deref() == Some(c.hyrust.as_str())) || (!c.booru.is_empty() && o.booru_address().as_deref() == Some(c.booru.as_str()));
        let moved = |o: &Connection| !c.name.is_empty() && o.name == c.name;
        self.connections.iter().position(same).or_else(|| self.connections.iter().position(moved))
    }

    pub fn keep(&mut self, c: Connection) -> usize {
        match self.find(&c) {
            Some(i) => {
                let old = &self.connections[i];
                let merged = Connection {
                    name: c.name,
                    hyrust: if c.hyrust.is_empty() { old.hyrust.clone() } else { c.hyrust },
                    booru: if c.booru.is_empty() { old.booru.clone() } else { c.booru },
                    // coming back without one (a guest on the booru) does
                    // not lose the key or session kept for the server
                    credential: if c.credential.is_empty() { old.credential.clone() } else { c.credential },
                    // away from home the local address cannot be checked:
                    // the one found before is kept
                    local: if c.local.is_empty() { old.local.clone() } else { c.local },
                    local_booru: if c.local_booru.is_empty() { old.local_booru.clone() } else { c.local_booru },
                    proof_key: if c.proof_key.is_empty() { old.proof_key.clone() } else { c.proof_key },
                };
                self.connections[i] = merged;
                i
            }
            None => {
                self.connections.push(c);
                self.connections.len() - 1
            }
        }
    }
}

/// What a connection's credential is kept under in the system's store:
/// the data folder is part of it, so a test's folder never touches the
/// real one's entries. The folder's full path, however it was given: a
/// folder named relatively, or from elsewhere, once lost its key here.
fn vault_name(data: &Path, c: &Connection) -> String {
    typed_name(&whole(data), c)
}

/// The name as it was before 2026-12-09, with the folder as given.
fn typed_name(data: &Path, c: &Connection) -> String {
    format!("Hyrust:{}|{}", data.display(), if c.hyrust.is_empty() { &c.booru } else { &c.hyrust })
}

/// A folder's full path, the same however it is spelled.
fn whole(data: &Path) -> PathBuf {
    let full = std::fs::canonicalize(data).or_else(|_| std::path::absolute(data)).unwrap_or_else(|_| data.to_path_buf());
    // Windows' canonical form starts `\\?\`, which nothing else writes
    match full.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => full,
    }
}

/// The folder `--data-dir` named, for everything that asks [`data_dir`].
static DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Keep everything in `dir` (`--data-dir`): settings, Nexus's games folder,
/// what the app writes beside them. Set once, before anything reads it.
pub fn use_data_dir(dir: PathBuf) {
    let _ = DATA_DIR.set(dir);
}

/// The data folder, shared with the desktop app. `HYRUST_APP_DATA` or
/// `--data-dir` puts it elsewhere (tests never use the real one).
pub fn data_dir() -> PathBuf {
    match DATA_DIR.get() {
        Some(d) => d.clone(),
        None => usual_data_dir(),
    }
}

/// The data folder when no `--data-dir` is given.
pub fn usual_data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("HYRUST_APP_DATA").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(home).join("Hyrust")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Hyrust")
    } else {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("hyrust")
    }
}

/// Whether `address` is this computer: `localhost`, a loopback address,
/// or one of the computer's own (one a socket can be bound to). Asked
/// once an address; the answer is kept.
pub fn is_this_computer(address: &str) -> bool {
    static KNOWN: std::sync::Mutex<Option<std::collections::HashMap<String, bool>>> = std::sync::Mutex::new(None);
    let host = host_of(address).trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    *known.get_or_insert_with(Default::default).entry(host.clone()).or_insert_with(|| {
        host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback() || (!ip.is_unspecified() && std::net::UdpSocket::bind((ip, 0)).is_ok()))
    })
}

/// The port an address names, if it names one.
pub fn port_of(address: &str) -> Option<u16> {
    let rest = address.split_once("://").map_or(address, |(_, r)| r);
    let rest = rest.split('/').next().unwrap_or(rest);
    rest.strip_prefix(host_of(address))?.strip_prefix(':')?.parse().ok()
}

pub fn host_of(address: &str) -> &str {
    let rest = address.split_once("://").map_or(address, |(_, r)| r);
    let rest = rest.split('/').next().unwrap_or(rest);
    // an IPv6 host is in brackets, and its colons are not a port
    if let Some(end) = rest.find(']') {
        return &rest[..=end];
    }
    match rest.rsplit_once(':') {
        Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => rest,
    }
}

/// The same host as `address`, on another port.
pub fn beside(address: &str, port: u16) -> String {
    let scheme = address.split_once("://").map_or("http", |(s, _)| s);
    format!("{scheme}://{}:{port}", host_of(address))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each view keeps its own stream mode; the booru's has a default.
    #[test]
    fn each_view_keeps_its_own_stream_mode() {
        let mut config = Config::default();
        config.stream_of(Scope::Files).enabled = true;
        assert!(!config.stream_of(Scope::Booru).enabled && !config.stream_of(Scope::Nexus).enabled && !config.stream_of(Scope::Vellum).enabled);
        config.stream_of(Scope::Nexus).hide_enabled = true;
        assert!(!config.stream_of(Scope::Vellum).hide_enabled && !config.stream.hide_enabled);
        config.stream_of(Scope::Booru).strength = 50;
        assert_eq!((config.stream.strength, config.booru_stream.as_ref().map(|m| m.strength)), (28, Some(50)));
    }

    /// The view that is open says whose stream mode is in force.
    #[test]
    fn the_open_view_says_whose_stream_mode() {
        let mut c = Config { view: View::Hyrust, ..Config::default() };
        assert_eq!(c.stream_scope(), Scope::Files);
        c.nexus = true;
        assert_eq!(c.stream_scope(), Scope::Nexus);
        (c.nexus, c.vellum) = (false, true);
        assert_eq!(c.stream_scope(), Scope::Vellum);
        c.view = View::Booru;
        assert_eq!(c.stream_scope(), Scope::Booru);
    }

    #[test]
    fn this_computer_is_known_by_its_names() {
        assert!(is_this_computer("http://localhost:8787"));
        assert!(is_this_computer("http://127.0.0.1:8787"));
        assert!(is_this_computer("http://[::1]:8787"));
        assert!(!is_this_computer("http://nas.invalid:8787"));
        assert_eq!(port_of("http://localhost:8787"), Some(8787));
        assert_eq!(port_of("https://[fe80::1]:9000/x"), Some(9000));
        assert_eq!(port_of("http://nas"), None);
    }

    #[test]
    fn each_side_is_beside_the_other_unless_said() {
        let c = Connection { hyrust: "http://192.168.1.5:8787".into(), ..Connection::default() };
        assert_eq!(c.booru_address().as_deref(), Some("http://192.168.1.5:8872"));
        let c = Connection { booru: "https://[fe80::1]:9000".into(), ..Connection::default() };
        assert_eq!(c.hyrust_address().as_deref(), Some("https://[fe80::1]:8787"));
        assert_eq!(c.booru_address().as_deref(), Some("https://[fe80::1]:9000"));
        assert_eq!(Connection::default().hyrust_address(), None);
    }

    #[test]
    fn keeping_the_same_place_twice_keeps_one() {
        let mut c = Config::default();
        let a = c.keep(Connection { name: "nas".into(), hyrust: "http://nas:8787".into(), credential: "one".into(), ..Connection::default() });
        let b = c.keep(Connection { name: "nas".into(), hyrust: "http://nas:8787".into(), credential: "two".into(), ..Connection::default() });
        assert_eq!((a, b, c.connections.len()), (0, 0, 1));
        assert_eq!(c.connections[0].credential, "two");
        // a booru-only connection, later given its management address
        let i = c.keep(Connection { name: "friend".into(), booru: "http://f:8872".into(), ..Connection::default() });
        let j = c.keep(Connection { name: "friend".into(), hyrust: "http://f:8787".into(), booru: "http://f:8872".into(), ..Connection::default() });
        assert_eq!((i, j, c.connections.len()), (1, 1, 2));
        assert_eq!(c.connections[1].hyrust, "http://f:8787");
        // the home network address found at home stays when connecting from
        // away, where it cannot be checked
        c.keep(Connection { name: "nas".into(), hyrust: "http://nas:8787".into(), local: "http://10.0.0.5:8787".into(), local_booru: "http://10.0.0.5:8872".into(), ..Connection::default() });
        c.keep(Connection { name: "nas".into(), hyrust: "http://nas:8787".into(), ..Connection::default() });
        assert_eq!((c.connections[0].local.as_str(), c.connections[0].local_booru.as_str()), ("http://10.0.0.5:8787", "http://10.0.0.5:8872"));
    }

    #[cfg(windows)]
    #[test]
    fn a_credential_is_kept_by_the_store_not_the_file() {
        // a folder of its own, so the store's entry is this test's alone
        let data = std::env::temp_dir().join(format!("hyrust-app-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        // (the booru's stream mode as loading fills it in)
        let mut c = Config { host: Host::defaults(&data), booru_stream: Some(Default::default()), nexus_stream: Some(Default::default()), vellum_stream: Some(Default::default()), ..Config::default() };
        c.keep(Connection { name: "a".into(), hyrust: "http://a.invalid:1".into(), credential: "not a real key".into(), ..Connection::default() });
        // the store's entry goes even if something below fails: a failed
        // run used to leave it in the Credential Manager
        struct Forget(String);
        impl Drop for Forget {
            fn drop(&mut self) {
                // until it is seen to be gone: now and then an entry was
                // still in the Credential Manager after a run that passed
                // (not yet explained; see docs/REFERENCE-PERSONAL.md)
                for _ in 0..20 {
                    vault::forget(&self.0);
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    if vault::get(&self.0).is_none() {
                        break;
                    }
                }
            }
        }
        let _tidy = Forget(vault_name(&data, &c.connections[0]));
        c.save(&data).unwrap();
        let file = std::fs::read_to_string(data.join("app.toml")).unwrap();
        assert!(!file.contains("not a real key") && !file.contains("credential"));
        let mut back = Config::load(&data);
        assert_eq!(back, c);
        // a save while the credential is missing from memory (a read that
        // failed) leaves the kept one alone
        let mut blank = back.clone();
        blank.connections[0].credential.clear();
        blank.save(&data).unwrap();
        assert_eq!(vault::get(&vault_name(&data, &c.connections[0])).as_deref(), Some("not a real key"));
        // forgetting the connection removes the entry too
        back.forget(0, &data);
        back.save(&data).unwrap();
        c.connections[0].credential.clear();
        assert_eq!(Config::load(&data).connections, Vec::new());
        assert_eq!(vault::get(&vault_name(&data, &c.connections[0])), None);
        std::fs::remove_file(data.join("app.toml")).unwrap();
        std::fs::remove_dir(&data).unwrap();
    }

    #[test]
    fn the_old_apps_settings_are_brought_in_once() {
        let dir = tempfile_dir("migrate");
        let (data, connect) = (dir.join("Hyrust"), dir.join("Hyrust Connect"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&connect).unwrap();
        let library = dir.join("my library");
        std::fs::write(data.join("desktop.toml"), format!("# Hyrust desktop settings.\nlibrary = '{}'\nhost = \"0.0.0.0\"\napi_port = 9787\nbooru_port = 9872\nhydrus_port = 45869\nbooru = true\nwindow = true\n", library.display())).unwrap();
        std::fs::write(connect.join("connections.toml"), "active = 1\nview = \"booru\"\n\n[[connection]]\nname = \"NAS\"\nhyrust = \"http://nas:8787\"\n\n[[connection]]\nname = \"Friend\"\nhyrust = \"http://friend:8787\"\nbooru = \"http://friend:9000\"\n").unwrap();
        let mut c = Config { host: Host::defaults(&data), ..Config::default() };
        assert!(c.migrate(&data, Some(&connect)));
        assert_eq!(c.host.library, library);
        // the old app always started its server; nobody chose that here
        assert!(c.host.others && !c.host.on_start);
        assert_eq!((c.host.api_port, c.host.booru_port), (9787, 9872));
        let places: Vec<_> = c.connections.iter().map(|k| (k.name.as_str(), k.hyrust.as_str(), k.booru.as_str())).collect();
        assert_eq!(places, [("NAS", "http://nas:8787", "http://nas:8872"), ("Friend", "http://friend:8787", "http://friend:9000")]);
        assert_eq!((c.last_hyrust.as_str(), c.last_booru.as_str(), c.view), ("http://friend:8787", "http://friend:9000", View::Booru));
        // once: a second run brings nothing, and a setting changed here stays
        c.host.api_port = 7000;
        assert!(!c.migrate(&data, Some(&connect)));
        assert_eq!((c.host.api_port, c.connections.len()), (7000, 2));
        // the old files are left as they were
        assert!(data.join("desktop.toml").exists() && connect.join("connections.toml").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_server_start_brought_in_unasked_is_switched_off_once() {
        let dir = tempfile_dir("migrate-optin");
        let data = dir.join("Hyrust");
        std::fs::create_dir_all(&data).unwrap();
        // what an earlier version left: desktop.toml brought in, on_start on
        let mut c = Config { host: Host::defaults(&data), migrated: vec!["desktop".into()], ..Config::default() };
        c.host.on_start = true;
        assert!(c.migrate(&data, None));
        assert!(!c.host.on_start);
        // ticked by the user afterwards: kept
        c.host.on_start = true;
        assert!(!c.migrate(&data, None));
        assert!(c.host.on_start);
        // never came from the desktop app: a tick is the user's own, kept
        let mut own = Config { host: Host::defaults(&data), ..Config::default() };
        own.host.on_start = true;
        own.migrate(&data, None);
        assert!(own.host.on_start);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_app_already_set_up_keeps_its_server_settings_and_gains_the_desktop_apps_server() {
        let dir = tempfile_dir("migrate-kept");
        let data = dir.join("Hyrust");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("desktop.toml"), "library = 'D:/elsewhere'\nhost = \"127.0.0.1\"\napi_port = 8787\nbooru_port = 8872\nhydrus_port = 45869\nserver = \"http://nas:8787\"\n").unwrap();
        let mut c = Config { host: Host::defaults(&data), ..Config::default() };
        c.host.https = true;
        c.connections.push(Connection { name: "NAS".into(), hyrust: "http://NAS:8787/".into(), ..Connection::default() });
        assert!(c.migrate(&data, None));
        assert_eq!(c.host.library, data.join("library"));
        assert_eq!(c.connections.len(), 1, "the same server is not saved twice");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A fresh folder of its own for one test.
    fn tempfile_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hyrust-app-{name}-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
        assert!(!dir.exists());
        dir
    }

    #[test]
    fn a_folder_has_one_name_however_it_is_spelled() {
        let c = Connection { hyrust: "http://a.invalid:1".into(), ..Connection::default() };
        let here = std::env::current_dir().unwrap();
        assert_eq!(vault_name(Path::new("src"), &c), vault_name(&here.join("src"), &c));
        assert_eq!(vault_name(Path::new("src"), &c), vault_name(&here.join("src").join("..").join("src"), &c));
        assert!(!vault_name(Path::new("src"), &c).contains(r"\\?\"));
    }

    #[test]
    fn a_saved_file_reads_back() {
        let mut c = Config { view: View::Booru, host: Host::defaults(Path::new("x")), ..Config::default() };
        c.keep(Connection { name: "a".into(), hyrust: "http://a:1".into(), ..Connection::default() });
        let back: Config = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
    }
}
