//! The saved connections and which one is in use.

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// The port a Hyrust serves its booru on unless told otherwise.
const BOORU_PORT: u16 = 8872;

/// One Hyrust somewhere: a name to know it by and where it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    pub name: String,
    /// The management app's address, `http://host:8787`.
    pub hyrust: String,
    /// The booru's address; empty for the same host on the usual port.
    #[serde(default)]
    pub booru: String,
}

impl Connection {
    /// Where this connection's booru is.
    pub fn booru_address(&self) -> String {
        if self.booru.is_empty() { booru_beside(&self.hyrust) } else { self.booru.clone() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// The connection in use, by position.
    #[serde(default)]
    pub active: Option<usize>,
    /// `hyrust` or `booru`: which of the two is shown.
    #[serde(default)]
    pub view: String,
    #[serde(default, rename = "connection")]
    pub connections: Vec<Connection>,
}

impl Config {
    pub fn load(path: &Path) -> Config {
        let mut c: Config = std::fs::read_to_string(path).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default();
        if c.active.is_some_and(|i| i >= c.connections.len()) {
            c.active = None;
        }
        c
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("could not make {}", dir.display()))?;
        }
        std::fs::write(path, toml::to_string(self)?).with_context(|| format!("could not write {}", path.display()))
    }

    pub fn booru_shown(&self) -> bool {
        self.view == "booru"
    }

    pub fn current(&self) -> Option<&Connection> {
        self.active.and_then(|i| self.connections.get(i))
    }

    /// Add a connection (`at` is `None`) or change the one at `at`. Gives
    /// its position, or what is wrong with it.
    pub fn put(&mut self, at: Option<usize>, name: &str, hyrust: &str, booru: &str) -> std::result::Result<usize, String> {
        let hyrust = tidy_address(hyrust).ok_or("the Hyrust address is missing")?;
        let booru = tidy_address(booru).unwrap_or_default();
        let name = match name.trim() {
            "" => host_of(&hyrust).to_string(),
            n => n.chars().take(40).collect(),
        };
        let made = Connection { name, hyrust, booru };
        match at {
            Some(i) => {
                *self.connections.get_mut(i).ok_or("no such connection")? = made;
                Ok(i)
            }
            None => {
                self.connections.push(made);
                Ok(self.connections.len() - 1)
            }
        }
    }

    /// Forget the connection at `at`. The one in use stays in use; if it
    /// was the one forgotten, none is.
    pub fn remove(&mut self, at: usize) {
        if at >= self.connections.len() {
            return;
        }
        self.connections.remove(at);
        self.active = match self.active {
            Some(a) if a == at => None,
            Some(a) if a > at => Some(a - 1),
            other => other,
        };
    }
}

/// An address as typed, made whole: `nas:8787` is `http://nas:8787`.
/// `None` for nothing typed.
pub fn tidy_address(typed: &str) -> Option<String> {
    let t = typed.trim().trim_end_matches('/');
    if t.is_empty() {
        return None;
    }
    Some(if t.contains("://") { t.to_string() } else { format!("http://{t}") })
}

fn host_of(address: &str) -> &str {
    let rest = address.split_once("://").map_or(address, |(_, r)| r);
    let rest = rest.split('/').next().unwrap_or(rest);
    // an IPv6 host is in brackets, and its colons are not a port
    if let Some(end) = rest.find(']') {
        return &rest[..=end];
    }
    rest.rsplit_once(':').map_or(rest, |(h, _)| h)
}

/// The booru of a Hyrust at `address`: the same host, the booru's port.
fn booru_beside(address: &str) -> String {
    let scheme = address.split_once("://").map_or("http", |(s, _)| s);
    format!("{scheme}://{}:{BOORU_PORT}", host_of(address))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_made_whole() {
        assert_eq!(tidy_address("  nas:8787/ "), Some("http://nas:8787".into()));
        assert_eq!(tidy_address("https://h.example/"), Some("https://h.example".into()));
        assert_eq!(tidy_address("   "), None);
    }

    #[test]
    fn the_booru_is_beside_the_app_unless_said() {
        let mut c = Config::default();
        let i = c.put(None, "", "192.168.1.5:8787", "").unwrap();
        assert_eq!(c.connections[i].name, "192.168.1.5");
        assert_eq!(c.connections[i].booru_address(), "http://192.168.1.5:8872");
        let i = c.put(None, "home", "https://[fe80::1]:8787", "booru.example").unwrap();
        assert_eq!(c.connections[i].booru_address(), "http://booru.example");
        c.put(Some(i), "home", "https://[fe80::1]:8787", "").unwrap();
        assert_eq!(c.connections[i].booru_address(), "https://[fe80::1]:8872");
        assert!(c.put(None, "x", " ", "").is_err());
    }

    #[test]
    fn forgetting_keeps_the_one_in_use() {
        let mut c = Config::default();
        for n in ["a", "b", "c"] {
            c.put(None, n, &format!("{n}:1"), "").unwrap();
        }
        c.active = Some(2);
        c.remove(0);
        assert_eq!(c.current().map(|x| x.name.as_str()), Some("c"));
        c.remove(1);
        assert_eq!(c.active, None);
    }

    #[test]
    fn a_saved_file_reads_back() {
        let mut c = Config { view: "booru".into(), ..Config::default() };
        c.put(None, "a", "a:1", "").unwrap();
        c.active = Some(0);
        let back: Config = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
    }
}
