//! HTTPS for the daemon's listeners.
//!
//! Off unless asked for: a LAN or Tailscale setup keeps plain HTTP, and the
//! daemon warns when it listens beyond localhost without TLS. When on, every
//! listener (native API, web app, Hydrus-compatible API) serves HTTPS only.
//! The certificate comes from files the user points at (certbot, `tailscale
//! cert`, a router), or, with none given, from a self-signed one the daemon
//! makes once and keeps in the library. Self-signed certificates carry no
//! trust of their own, so clients pin them by their SHA-256 fingerprint,
//! which the daemon logs at startup.
//!
//! rustls runs on the RustCrypto provider and the certificate is built with
//! RustCrypto crates: nothing here compiles C.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

/// Where the certificate comes from.
#[derive(Clone, Debug, Default)]
pub struct TlsOptions {
    /// PEM certificate chain and private key. Both or neither.
    pub cert: Option<PathBuf>,
    pub key: Option<PathBuf>,
    /// Extra host names and addresses for a self-signed certificate.
    pub names: Vec<String>,
}

/// A loaded certificate, ready to serve.
#[derive(Clone)]
pub struct Tls {
    pub config: Arc<rustls::ServerConfig>,
    /// SHA-256 of the leaf certificate, lowercase hex.
    pub fingerprint: String,
    pub self_signed: bool,
    /// The certificate file it was read from.
    pub cert_path: PathBuf,
}

impl std::fmt::Debug for Tls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tls")
            .field("fingerprint", &self.fingerprint)
            .field("self_signed", &self.self_signed)
            .field("cert_path", &self.cert_path)
            .finish()
    }
}

pub fn fingerprint(cert: &[u8]) -> String {
    Sha256::digest(cert).iter().map(|b| format!("{b:02x}")).collect()
}

/// The certificate the options ask for. A self-signed one lives in
/// `<library>/tls/` and is made on first use.
pub fn load(opts: &TlsOptions, library_root: &Path) -> Result<Tls, String> {
    let (cert_path, key_path, self_signed) = match (&opts.cert, &opts.key) {
        (Some(c), Some(k)) => (c.clone(), k.clone(), false),
        (None, None) => {
            let dir = library_root.join("tls");
            let (c, k) = (dir.join("self-signed.crt"), dir.join("self-signed.key"));
            if !c.exists() || !k.exists() {
                make_self_signed(&dir, &c, &k, &opts.names)?;
            }
            (c, k, true)
        }
        _ => return Err("--tls-cert and --tls-key go together".into()),
    };
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(&cert_path)
        .and_then(|it| it.collect::<Result<_, _>>())
        .map_err(|e| format!("certificate {}: {e}", cert_path.display()))?;
    let leaf = chain
        .first()
        .ok_or_else(|| format!("certificate {}: no certificate in it", cert_path.display()))?;
    let fingerprint = fingerprint(leaf.as_ref());
    let key = PrivateKeyDer::from_pem_file(&key_path)
        .map_err(|e| format!("private key {}: {e}", key_path.display()))?;
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|e| format!("certificate and key: {e}"))?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Tls {
        config: Arc::new(config),
        fingerprint,
        self_signed,
        cert_path,
    })
}

/// The names a self-signed certificate covers: localhost, this machine's
/// name and whatever the user adds. Clients that pin the fingerprint do not
/// check names; browsers warn about a self-signed certificate either way.
fn san_names(extra: &[String]) -> Vec<String> {
    let mut names = vec!["localhost".to_string(), "127.0.0.1".to_string(), "::1".to_string()];
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty());
    names.extend(host);
    for n in extra {
        let n = n.trim().to_ascii_lowercase();
        if !n.is_empty() && !names.contains(&n) {
            names.push(n);
        }
    }
    names
}

fn make_self_signed(dir: &Path, cert_path: &Path, key_path: &Path, extra: &[String]) -> Result<(), String> {
    use p256::ecdsa::{DerSignature, SigningKey};
    use p256::pkcs8::{EncodePrivateKey, LineEnding};
    use x509_cert::builder::{Builder, CertificateBuilder};
    use x509_cert::der::EncodePem;
    use x509_cert::der::asn1::{Ia5String, OctetString};
    use x509_cert::ext::pkix::name::GeneralName;
    use x509_cert::name::Name;
    use x509_cert::serial_number::SerialNumber;
    use x509_cert::spki::SubjectPublicKeyInfoOwned;
    use x509_cert::time::Validity;

    use p256::elliptic_curve::Generate;
    let signing_key = SigningKey::try_generate_from_rng(&mut getrandom::SysRng).map_err(|e| e.to_string())?;
    let mut serial = [0u8; 16];
    getrandom::fill(&mut serial).map_err(|e| e.to_string())?;
    serial[0] &= 0x7f; // positive
    let serial = SerialNumber::new(&serial).map_err(|e| e.to_string())?;
    let validity = Validity::from_now(Duration::from_secs(10 * 365 * 86_400)).map_err(|e| e.to_string())?;
    let subject = Name::from_str("CN=Hyrust self-signed").map_err(|e| e.to_string())?;
    let mut alt = Vec::new();
    for n in san_names(extra) {
        alt.push(match n.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => GeneralName::IpAddress(OctetString::new(ip.octets()).map_err(|e| e.to_string())?),
            Ok(IpAddr::V6(ip)) => GeneralName::IpAddress(OctetString::new(ip.octets()).map_err(|e| e.to_string())?),
            Err(_) => GeneralName::DnsName(Ia5String::new(&n).map_err(|e| format!("name {n:?}: {e}"))?),
        });
    }
    let spki = SubjectPublicKeyInfoOwned::from_key(signing_key.verifying_key()).map_err(|e| e.to_string())?;
    let profile = SelfSigned { subject, alt };
    let cert = CertificateBuilder::new(profile, serial, validity, spki)
        .map_err(|e| e.to_string())?
        .build::<_, DerSignature>(&signing_key)
        .map_err(|e| e.to_string())?;
    let cert_pem = cert.to_pem(LineEnding::LF).map_err(|e| e.to_string())?;
    let key_pem = signing_key.to_pkcs8_pem(LineEnding::LF).map_err(|e| e.to_string())?;

    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    write_private(key_path, key_pem.as_bytes()).map_err(|e| format!("{}: {e}", key_path.display()))?;
    std::fs::write(cert_path, cert_pem).map_err(|e| format!("{}: {e}", cert_path.display()))?;
    Ok(())
}

/// The key file, readable by its owner only.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(bytes)
}

/// An end-entity certificate that signs itself: not a CA, for server
/// authentication, valid for the names given.
struct SelfSigned {
    subject: x509_cert::name::Name,
    alt: Vec<x509_cert::ext::pkix::name::GeneralName>,
}

impl x509_cert::builder::profile::BuilderProfile for SelfSigned {
    fn get_issuer(&self, subject: &x509_cert::name::Name) -> x509_cert::name::Name {
        subject.clone()
    }

    fn get_subject(&self) -> x509_cert::name::Name {
        self.subject.clone()
    }

    fn build_extensions(
        &self,
        spk: x509_cert::spki::SubjectPublicKeyInfoRef<'_>,
        _issuer_spk: x509_cert::spki::SubjectPublicKeyInfoRef<'_>,
        tbs: &x509_cert::certificate::TbsCertificate,
    ) -> x509_cert::builder::Result<Vec<x509_cert::ext::Extension>> {
        use x509_cert::ext::ToExtension;
        use x509_cert::ext::pkix::{
            BasicConstraints, ExtendedKeyUsage, KeyUsage, KeyUsages, SubjectAltName, SubjectKeyIdentifier,
        };
        let mut ext = Vec::new();
        ext.push(
            BasicConstraints {
                ca: false,
                path_len_constraint: None,
            }
            .to_extension(tbs.subject(), &ext)?,
        );
        ext.push(KeyUsage(KeyUsages::DigitalSignature.into()).to_extension(tbs.subject(), &ext)?);
        ext.push(
            ExtendedKeyUsage(vec![x509_cert::der::oid::db::rfc5280::ID_KP_SERVER_AUTH])
                .to_extension(tbs.subject(), &ext)?,
        );
        ext.push(SubjectKeyIdentifier::try_from(spk)?.to_extension(tbs.subject(), &ext)?);
        ext.push(SubjectAltName(self.alt.clone()).to_extension(tbs.subject(), &ext)?);
        Ok(ext)
    }
}

/// A TCP listener that hands axum TLS streams. Handshakes run on their own
/// tasks with a deadline, so a client that connects and stalls holds up
/// nobody else.
pub struct TlsListener {
    rx: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
    local: SocketAddr,
}

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

impl TlsListener {
    pub fn new(tcp: TcpListener, config: Arc<rustls::ServerConfig>) -> std::io::Result<Self> {
        let local = tcp.local_addr()?;
        let acceptor = TlsAcceptor::from(config);
        let (tx, rx) = mpsc::channel(64);
        tokio::spawn(async move {
            loop {
                let (stream, addr) = tokio::select! {
                    _ = tx.closed() => break,
                    res = tcp.accept() => match res {
                        Ok(c) => c,
                        Err(e) => {
                            // Out of file descriptors and the like: wait, retry.
                            tracing::debug!("accept: {e}");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            continue;
                        }
                    }
                };
                let (acceptor, ready) = (acceptor.clone(), tx.clone());
                tokio::spawn(async move {
                    match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
                        Ok(Ok(tls)) => {
                            let _ = ready.send((tls, addr)).await;
                        }
                        Ok(Err(e)) => tracing::debug!("tls handshake with {addr}: {e}"),
                        Err(_) => tracing::debug!("tls handshake with {addr}: timed out"),
                    }
                });
            }
        });
        Ok(Self { rx, local })
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.rx.recv().await {
            Some(c) => c,
            // The accept loop only ends when this listener is gone.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(self.local)
    }
}

/// Who connected: handed to requests as `ConnectInfo<PeerAddr>`, so the
/// trusted-proxy check knows the address a request came from. (axum only
/// records `SocketAddr` for its own TCP listener; this covers both.)
#[derive(Clone, Copy, Debug)]
pub struct PeerAddr(pub SocketAddr);

impl<'a> axum::extract::connect_info::Connected<axum::serve::IncomingStream<'a, TlsListener>> for PeerAddr {
    fn connect_info(s: axum::serve::IncomingStream<'a, TlsListener>) -> Self {
        PeerAddr(*s.remote_addr())
    }
}

impl<'a> axum::extract::connect_info::Connected<axum::serve::IncomingStream<'a, TcpListener>> for PeerAddr {
    fn connect_info(s: axum::serve::IncomingStream<'a, TcpListener>) -> Self {
        PeerAddr(*s.remote_addr())
    }
}

/// How long a stop waits for requests under way.
pub const STOP_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Serves `app` on `addr`, over TLS when given, until `shutdown`, then for
/// at most `STOP_GRACE` more. `label` names the listener in the log.
pub async fn serve_on(
    addr: SocketAddr,
    app: axum::Router,
    tls: Option<&Tls>,
    label: &str,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let tcp = TcpListener::bind(addr).await?;
    let local = tcp.local_addr()?;
    // a stop lets requests under way finish, for a while: the live event
    // streams (`/events`) never end by themselves and would hold it open
    let (fired, heard) = tokio::sync::oneshot::channel::<()>();
    let shutdown = async move {
        shutdown.await;
        let _ = fired.send(());
    };
    let overdue = async move {
        if heard.await.is_ok() {
            tokio::time::sleep(STOP_GRACE).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    match tls {
        Some(t) => {
            tracing::info!("{label} listening on https://{local}");
            let listener = TlsListener::new(tcp, Arc::clone(&t.config))?;
            let serve = axum::serve(listener, app.into_make_service_with_connect_info::<PeerAddr>()).with_graceful_shutdown(shutdown);
            tokio::select! {
                r = std::future::IntoFuture::into_future(serve) => r,
                () = overdue => {
                    tracing::info!("{label}: closing the connections still open");
                    Ok(())
                }
            }
        }
        None => {
            tracing::info!("{label} listening on http://{local}");
            // discovery says only port numbers: nothing to keep secret
            if !local.ip().is_loopback() && label != "discovery" {
                tracing::warn!(
                    "{label} serves plain HTTP on {local}: access keys and files cross the network \
                     unencrypted. Fine on a trusted LAN or over Tailscale; before forwarding this \
                     port to the internet, turn on --tls (see docs: HTTPS)"
                );
            }
            let serve = axum::serve(tcp, app.into_make_service_with_connect_info::<PeerAddr>()).with_graceful_shutdown(shutdown);
            tokio::select! {
                r = std::future::IntoFuture::into_future(serve) => r,
                () = overdue => {
                    tracing::info!("{label}: closing the connections still open");
                    Ok(())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_signed_is_made_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let opts = TlsOptions {
            names: vec!["nas.example".into(), "10.1.2.3".into()],
            ..Default::default()
        };
        let a = load(&opts, dir.path()).unwrap();
        assert!(a.self_signed);
        assert_eq!(a.fingerprint.len(), 64);
        let b = load(&opts, dir.path()).unwrap();
        assert_eq!(a.fingerprint, b.fingerprint, "reused, not remade");
        // the files it wrote serve as a user-supplied pair too
        let c = load(
            &TlsOptions {
                cert: Some(dir.path().join("tls/self-signed.crt")),
                key: Some(dir.path().join("tls/self-signed.key")),
                names: vec![],
            },
            dir.path(),
        )
        .unwrap();
        assert!(!c.self_signed);
        assert_eq!(c.fingerprint, a.fingerprint);
        assert!(load(&TlsOptions { cert: Some("x".into()), ..Default::default() }, dir.path()).is_err());
    }
}
