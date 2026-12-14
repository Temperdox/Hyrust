//! Finding a server from what someone typed. A bare name (`nas`,
//! `hyrust.example.ts.net`, an IP) needs no `http://`, `https://` or
//! port: the server's discovery listener (port 8780) is asked where its
//! management API and booru are (`/api/v1/ports`), and the usual places are
//! tried besides: the default port over HTTP and HTTPS, and HTTPS on 443,
//! where a Tailscale sidecar or a reverse proxy serves it. The first that
//! answers as what is wanted (a management API, or a booru) is the one.
//! A port typed is kept (over HTTP or HTTPS, whichever answers); an
//! address typed with its scheme is taken as written.

use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use hyrust_client::booru::Booru;
use hyrust_client::{Client, ClientError};

use crate::config::{self, View};

/// The addresses to try for `typed`, the likelier first, and whether the
/// discovery listener should be asked first (a bare name only).
fn candidates(typed: &str, view: View) -> (Vec<String>, Option<String>) {
    let t = typed.trim().trim_end_matches('/');
    if t.is_empty() {
        return (Vec::new(), None);
    }
    if t.contains("://") {
        return (vec![t.to_string()], None);
    }
    let port = match view {
        View::Hyrust => config::API_PORT,
        View::Booru => config::BOORU_PORT,
    };
    let host = config::host_of(t);
    let path = t.split_once('/').map_or("", |(_, p)| p);
    let rest = if path.is_empty() { String::new() } else { format!("/{path}") };
    if host != t.split('/').next().unwrap_or(t) {
        // a port typed: that port, either scheme
        let hp = t.split('/').next().unwrap_or(t);
        return (vec![format!("http://{hp}{rest}"), format!("https://{hp}{rest}")], None);
    }
    let tailscale = host.to_ascii_lowercase().ends_with(".ts.net");
    let mut out = Vec::new();
    if tailscale {
        out.push(format!("https://{host}{rest}"));
    }
    out.extend([format!("http://{host}:{port}{rest}"), format!("https://{host}:{port}{rest}")]);
    if !tailscale {
        out.push(format!("https://{host}{rest}"));
    }
    (out, (rest.is_empty()).then(|| host.to_string()))
}

/// Where the server named `host` says its listener for `view` is: asked
/// on its discovery port, then of its management API where a proxy or a
/// Tailscale sidecar serves it (HTTPS on 443) or on the usual port.
fn discovered(host: &str, view: View) -> Option<String> {
    let asks = [format!("http://{host}:{}", hyrust_api_types::DISCOVERY_PORT), format!("https://{host}"), format!("http://{host}:{}", config::API_PORT)];
    asks.iter().find_map(|at| ports_at(at)).and_then(|(ports, _)| reached(&places(&ports, host, view), view))
}

/// The first of `places` that answers as `view`'s kind of server.
fn reached(places: &[String], view: View) -> Option<String> {
    places.iter().find(|p| answers(p, view)).cloned()
}

/// The server's ports, asked at `at` (`/api/v1/ports`), and `at`.
fn ports_at(at: &str) -> Option<(hyrust_api_types::Ports, String)> {
    if !listens(at) {
        return None;
    }
    Client::new(at, None).ok()?.ports().ok().map(|p| (p, at.to_string()))
}

/// Where `view`'s listener may be, by what the server said: `host` (the
/// name it was reached by) on its port, then the public address the owner
/// gave. The name first: at home `nas` answers on its port, and a public
/// address behind Tailscale would not reach a device that is not on it.
/// But where `host` is itself one of the public names, the server was
/// reached through them: the public address first, since a Tailscale
/// sidecar serves one face per name and refuses the other's port (slowly:
/// two seconds each, which made the owner's booru take five to connect).
fn places(ports: &hyrust_api_types::Ports, host: &str, view: View) -> Vec<String> {
    let (url, port) = match view {
        View::Hyrust => (&ports.hyrust_url, ports.hyrust),
        View::Booru => (&ports.booru_url, ports.booru),
    };
    let public = [&ports.hyrust_url, &ports.booru_url].into_iter().flatten().any(|u| config::host_of(u).eq_ignore_ascii_case(host));
    let mut out: Vec<String> = port.map(|p| format!("{}://{host}:{p}", if ports.https { "https" } else { "http" })).into_iter().collect();
    if let Some(u) = url.as_ref().filter(|u| !out.contains(u)) {
        if public {
            out.insert(0, u.clone());
        } else {
            out.push(u.clone());
        }
    }
    out
}

/// The booru of the server whose management API is at `hyrust`, as the
/// server says; `None` where it does not say (an older server).
pub fn booru_beside(hyrust: &str) -> Option<String> {
    let (ports, _) = ports_at(hyrust)?;
    reached(&places(&ports, config::host_of(hyrust), View::Booru), View::Booru)
}

/// Where the management API is beside a booru: the booru says (its
/// `/api/v1/ports`), with its public address where it has one.
pub fn hyrust_beside(booru: &str) -> Option<String> {
    let (ports, _) = ports_at(booru)?;
    reached(&places(&ports, config::host_of(booru), View::Hyrust), View::Hyrust)
}

/// Whether something takes a connection at `address` within two seconds.
fn listens(address: &str) -> bool {
    let Some((scheme, rest)) = address.split_once("://") else { return false };
    let hostport = rest.split('/').next().unwrap_or_default();
    let host = config::host_of(address);
    let target = if hostport.len() > host.len() { hostport.to_string() } else { format!("{host}:{}", if scheme == "https" { 443 } else { 80 }) };
    target.to_socket_addrs().map(|mut all| all.any(|a| TcpStream::connect_timeout(&a, Duration::from_secs(2)).is_ok())).unwrap_or(false)
}

/// Whether `address` answers as `view`'s kind of server.
fn answers(address: &str, view: View) -> bool {
    if !listens(address) {
        return false;
    }
    match view {
        View::Hyrust => Client::new(address, None).and_then(|c| c.version()).is_ok(),
        // the booru says who a guest is, or that a sign-in is wanted
        View::Booru => match Booru::new(address, None).and_then(|b| b.me()) {
            Ok(_) => true,
            Err(ClientError::Api { status, .. }) => status == 401 || status == 403,
            Err(_) => false,
        },
    }
}

/// The address `typed` means for `view`: the first place that answers as
/// that kind of server, else the likeliest (whose error is the one to
/// show). `None` for nothing typed. Blocks while it asks: call it away
/// from the interface.
pub fn find(typed: &str, view: View) -> Option<String> {
    let (mut list, bare) = candidates(typed, view);
    let first = list.first().cloned()?;
    if list.len() == 1 {
        return Some(first);
    }
    if let Some(found) = bare.as_deref().and_then(|h| discovered(h, view)) {
        list.retain(|c| *c != found);
        list.insert(0, found);
    }
    Some(list.iter().find(|c| answers(c, view)).cloned().unwrap_or(first))
}

/// Whether anything was typed.
pub fn typed(text: &str) -> bool {
    !text.trim().trim_end_matches('/').is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_typed_address_may_mean() {
        let (l, bare) = candidates("nas", View::Hyrust);
        assert_eq!(l, ["http://nas:8787", "https://nas:8787", "https://nas"]);
        assert_eq!(bare.as_deref(), Some("nas"));
        let (l, _) = candidates(" hyrust.example.ts.net/ ", View::Hyrust);
        assert_eq!(l, ["https://hyrust.example.ts.net", "http://hyrust.example.ts.net:8787", "https://hyrust.example.ts.net:8787"]);
        let (l, _) = candidates("nas", View::Booru);
        assert_eq!(l[0], "http://nas:8872");
        // a port typed is kept, either scheme
        let (l, bare) = candidates("nas:9000", View::Hyrust);
        assert_eq!((l, bare), (vec!["http://nas:9000".to_string(), "https://nas:9000".to_string()], None));
        // a scheme typed is as written
        assert_eq!(candidates("https://h.example", View::Hyrust).0, ["https://h.example"]);
        assert_eq!(candidates("[::1]", View::Hyrust).0[0], "http://[::1]:8787");
        // a path is kept; no discovery for it
        assert_eq!(candidates("nas/hyrust", View::Hyrust), (vec!["http://nas:8787/hyrust".to_string(), "https://nas:8787/hyrust".to_string(), "https://nas/hyrust".to_string()], None));
        assert!(candidates("  ", View::Hyrust).0.is_empty());
    }

    #[test]
    fn the_name_given_is_tried_before_the_public_address() {
        let mut p = hyrust_api_types::Ports { api_version: 1, hyrust: Some(8787), booru: Some(8872), hydrus: None, https: false, hyrust_url: None, booru_url: None };
        assert_eq!(places(&p, "nas", View::Booru), ["http://nas:8872"]);
        // the name it was reached by first, then the owner's public address
        p.booru_url = Some("https://hybooru.example.ts.net".into());
        assert_eq!(places(&p, "nas", View::Booru), ["http://nas:8872", "https://hybooru.example.ts.net"]);
        // reached by a public name: the public address first
        p.hyrust_url = Some("https://hyrust.example.ts.net".into());
        assert_eq!(places(&p, "hyrust.example.ts.net", View::Booru), ["https://hybooru.example.ts.net", "http://hyrust.example.ts.net:8872"]);
        assert_eq!(places(&p, "nas", View::Booru), ["http://nas:8872", "https://hybooru.example.ts.net"]);
        p.hyrust_url = None;
        p.https = true;
        assert_eq!(places(&p, "nas", View::Hyrust), ["https://nas:8787"]);
        p.hyrust = None;
        assert!(places(&p, "nas", View::Hyrust).is_empty());
    }

    #[test]
    fn something_listening_is_told_from_nothing() {
        let here = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(listens(&format!("http://127.0.0.1:{}", here.local_addr().unwrap().port())));
        assert!(!listens("http://127.0.0.1:1"));
    }
}
