//! Hosting a server from the app: `hyrustd` as a child process, the way the
//! desktop app runs it. It is started with `--control-stdin`, so when this
//! app goes away the daemon's stdin closes and it stops too.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::config::Host;

/// Which listeners the daemon says are up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Up {
    pub hyrust: bool,
    pub booru: bool,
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

/// `tls <sha256>`: the certificate the server answers HTTPS with.
fn parse_tls(line: &str) -> Option<String> {
    let fp = line.trim().strip_prefix("tls ")?.trim();
    (fp.len() == 64 && fp.bytes().all(|b| b.is_ascii_hexdigit())).then(|| fp.to_ascii_lowercase())
}

/// How long a stop may take before the server is ended by force: its own
/// limits are 5 s for requests under way and 25 s for running jobs to
/// reach a safe point, so this is only for one that hangs.
const STOP_WAIT: Duration = Duration::from_secs(60);

fn is_key(line: &str) -> bool {
    line.len() == 64 && line.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The last admin key written to the key file, if any.
fn saved_key(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    text.lines().map(str::trim).rfind(|l| is_key(l)).map(str::to_string)
}

/// Where `hyrustd` is: `HYRUSTD` if set, else beside this program.
pub fn daemon_exe() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("HYRUSTD").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    let dir = std::env::current_exe()?.parent().map(Path::to_path_buf).unwrap_or_default();
    let exe = dir.join(format!("hyrustd{}", std::env::consts::EXE_SUFFIX));
    if !exe.exists() {
        bail!("{} is missing: the server program has to sit beside this app", exe.display());
    }
    Ok(exe)
}

pub struct Daemon {
    child: Child,
    stdin: ChildStdin,
    up: Arc<Mutex<Option<Up>>>,
    key: Arc<Mutex<Option<String>>>,
    tls: Arc<Mutex<Option<String>>>,
}

impl Daemon {
    /// Start the server and wait until its management API is up. Blocks for
    /// as long as that takes (opening a large library is not instant), so
    /// call it away from the interface.
    pub fn start(host: &Host, data: &Path) -> Result<Self> {
        let exe = daemon_exe()?;
        std::fs::create_dir_all(data).with_context(|| format!("could not make {}", data.display()))?;
        let log = std::fs::OpenOptions::new().create(true).append(true).open(data.join("hyrustd.log"))?;
        let key_file = data.join("admin-key.txt");
        let bind = host.bind_host();
        let mut cmd = Command::new(&exe);
        cmd.arg("--root")
            .arg(&host.library)
            .arg("--init")
            .args(["--bind", &format!("{bind}:{}", host.api_port)])
            .args(["--hydrus-bind", &format!("{bind}:{}", host.hydrus_port)])
            .args(["--booru-bind", &format!("{bind}:{}", host.booru_port)])
            .arg("--control-stdin");
        // The web app, for browsers on other devices: beside the exe
        // (Windows, Linux) or in the app bundle's Resources (macOS).
        let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        if let Some(web) = [dir.join("web"), dir.join("../Resources/web")].into_iter().find(|w| w.join("index.html").exists()) {
            cmd.arg("--web-dir").arg(&web);
        }
        let key = Arc::new(Mutex::new(None));
        if !host.others {
            // Only this computer can connect: no keys or sign-in needed.
            cmd.arg("--no-auth");
        } else if saved_key(&key_file).is_none() {
            // Reachable from other devices: make the first admin key once.
            cmd.args(["--create-key", "app"]);
        } else {
            *key.lock().expect("key lock") = saved_key(&key_file);
            cmd.args(["--create-key-if-none", "app"]);
        }
        if host.discovery {
            cmd.args(["--discovery-port", &host.discovery_port.to_string()]);
        } else {
            cmd.arg("--no-discovery");
        }
        if host.https {
            match (host.tls_cert.trim(), host.tls_key.trim()) {
                ("", "") => {
                    cmd.arg("--tls");
                    // the names a self-signed certificate covers, beyond
                    // localhost and this computer's name, are not asked
                    // for: this app trusts it by its fingerprint
                }
                ("", _) | (_, "") => bail!("HTTPS with your own certificate needs both the certificate and its key"),
                (cert, key) => {
                    cmd.arg("--tls-cert").arg(cert).arg("--tls-key").arg(key);
                }
            }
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
        let tls = Arc::new(Mutex::new(None));
        let (seen, made, library, cert) = (Arc::clone(&up), Arc::clone(&key), host.library.clone(), Arc::clone(&tls));
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
                if let Some(u) = parse_state(&line) {
                    *seen.lock().expect("state lock") = Some(u);
                } else if let Some(fp) = parse_tls(&line) {
                    *cert.lock().expect("tls lock") = Some(fp);
                } else if is_key(line.trim()) {
                    // A new key is printed once; keep it for the owner,
                    // under the library it opens.
                    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&key_file) {
                        let _ = writeln!(f, "# admin key for the library at {}", library.display());
                        let _ = writeln!(f, "{}", line.trim());
                    }
                    *made.lock().expect("key lock") = Some(line.trim().to_string());
                }
            }
            // stdout closed: the daemon has exited
            *seen.lock().expect("state lock") = Some(Up::default());
        });
        let mut daemon = Self { child, stdin, up, key, tls };
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            if !daemon.running() {
                bail!("the server stopped as it started (is another Hyrust using this library or these ports?); see {}", data.join("hyrustd.log").display());
            }
            if daemon.up().is_some_and(|u| u.hyrust) {
                return Ok(daemon);
            }
            if Instant::now() > deadline {
                daemon.quit();
                bail!("the server did not come up in two minutes; see {}", data.join("hyrustd.log").display());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The admin key of a server that asks for one.
    pub fn key(&self) -> Option<String> {
        self.key.lock().expect("key lock").clone()
    }

    /// The SHA-256 of the certificate it answers HTTPS with, if it does.
    pub fn fingerprint(&self) -> Option<String> {
        self.tls.lock().expect("tls lock").clone()
    }

    pub fn up(&self) -> Option<Up> {
        *self.up.lock().expect("state lock")
    }

    pub fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Ask it to stop, and wait while it stops safely: requests under way
    /// finish, running jobs stop at a safe point and are queued again,
    /// and nothing is written half. Ended by force only if it hangs past
    /// `STOP_WAIT`.
    pub fn quit(mut self) {
        let _ = writeln!(self.stdin, "quit");
        let _ = self.stdin.flush();
        drop(self.stdin);
        let deadline = Instant::now() + STOP_WAIT;
        while Instant::now() < deadline {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_lines() {
        assert_eq!(parse_state("state hyrust=on booru=off"), Some(Up { hyrust: true, booru: false }));
        assert_eq!(parse_state("library C:\\x"), None);
    }

    #[test]
    fn the_certificate_line() {
        let fp = "AB".repeat(32);
        assert_eq!(parse_tls(&format!("tls {fp}
")), Some("ab".repeat(32)));
        assert_eq!(parse_tls("tls nope"), None);
        assert_eq!(parse_tls("state hyrust=on"), None);
    }

    #[test]
    fn keys_are_64_hex_digits() {
        assert!(is_key(&"a1".repeat(32)));
        assert!(!is_key("state hyrust=on"));
    }
}
