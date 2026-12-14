//! HTTPS end to end: a daemon with a self-signed certificate, and clients
//! that pin it, pin the wrong one, pin nothing, or speak plain HTTP.

use std::io::{Read, Write};
use std::sync::Arc;

use hyrust_client::Client;
use hyrust_core::Permission;
use hyrust_library::Library;

fn daemon() -> (tempfile::TempDir, std::net::SocketAddr, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::init(dir.path()).unwrap();
    let key = lib
        .create_access_key("tls", &Permission::ALL, hyrust_core::Role::Admin)
        .unwrap();
    let tls = hyrust_api::tls::load(&hyrust_api::tls::TlsOptions::default(), dir.path()).unwrap();
    let fingerprint = tls.fingerprint.clone();
    let library = Arc::new(lib);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let fetcher = Arc::new(hyrust_net::Fetcher::new(hyrust_net::NetConfig::default()).unwrap());
            let jobs = hyrust_jobs::Runner::new(Arc::clone(&library), fetcher, 1);
            let nexus = hyrust_api::nexus_for(&library, &jobs);
            let state = Arc::new(hyrust_api::AppState {
                library,
                config: hyrust_api::ApiConfig { no_auth: false, ..Default::default() },
                jobs,
                hydrus: hyrust_api::hydrus::HydrusState::new(),
                metrics: Default::default(),
                setup: Default::default(),
                backup: Default::default(),
                guard: Default::default(),
                nexus,
            });
            hyrust_api::serve(state, addr, None, Some(&tls)).await.unwrap();
        });
    });
    for _ in 0..100 {
        if std::net::TcpStream::connect(addr).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    (dir, addr, key, fingerprint)
}

#[test]
fn https_with_a_pinned_self_signed_certificate() {
    let (_dir, addr, key, fp) = daemon();
    let url = format!("https://{addr}");

    // The right fingerprint: a working, authenticated client.
    let c = Client::with_fingerprint(&url, Some(&key), Some(&fp)).unwrap();
    assert!(c.verify().unwrap().permissions.len() > 1);
    // Colons and capitals are fine.
    let colons: Vec<String> = fp.as_bytes().chunks(2).map(|p| String::from_utf8_lossy(p).to_uppercase()).collect();
    let c = Client::with_fingerprint(&url, Some(&key), Some(&colons.join(":"))).unwrap();
    assert!(c.version().is_ok());

    // Another certificate's fingerprint: refused.
    let wrong = "00".repeat(32);
    let c = Client::with_fingerprint(&url, Some(&key), Some(&wrong)).unwrap();
    assert!(c.version().is_err());

    // No pin: the self-signed certificate is not trusted.
    let c = Client::with_fingerprint(&url, Some(&key), None).unwrap();
    assert!(c.version().is_err());

    // Plain HTTP to the HTTPS port gets no HTTP answer.
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    s.write_all(b"GET /api/v1/version HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut buf = [0u8; 64];
    let n = s.read(&mut buf).unwrap_or(0);
    assert!(!buf[..n].starts_with(b"HTTP/"), "{:?}", String::from_utf8_lossy(&buf[..n]));
}
