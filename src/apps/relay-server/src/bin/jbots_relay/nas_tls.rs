//! NAS relay TLS and separate LAN-only HTTP management. Do not expose
//! management through a proxy or port forward: the allowlist checks the
//! direct TCP peer, not the original client behind a proxy.

use anyhow::{ensure, Context};
use axum::{extract::ConnectInfo, Extension, Router};
use hyper::{rt, server::conn::http1};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use std::{
    fs,
    io::{self, Write},
    net::IpAddr,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    task::{Context as TaskContext, Poll},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::{
    rustls::{
        self,
        pki_types::{pem::PemObject, CertificateDer, PrivatePkcs8KeyDer},
    },
    TlsAcceptor,
};

const RELAY_TLS_DIR: &str = "relay-tls";
const CERT_FILE: &str = "cert.pem";
const KEY_FILE: &str = "key.pem";
const MAX_ADMIN_CONNECTIONS: usize = 32;
const MAX_RELAY_CONNECTIONS: usize = 128;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const BOOTSTRAP_TIMEOUT: Duration = Duration::from_secs(15);
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(120);

pub async fn serve_relay(
    listener: TcpListener,
    app: Router,
    root: PathBuf,
    identity_db: PathBuf,
) -> anyhow::Result<()> {
    let local = listener.local_addr()?;
    let (acceptor, _, cert) = tokio::task::spawn_blocking(move || {
        tls_acceptor(&root, RELAY_TLS_DIR, || Ok(vec!["localhost".into()]))
    })
    .await
    .context("Join NAS relay TLS initialization")??;
    eprintln!("NAS relay TLS and bootstrap listening on {local}");

    let cert = Arc::new(cert);
    let slots = Arc::new(Semaphore::new(MAX_RELAY_CONNECTIONS));
    loop {
        let (stream, peer) = listener
            .accept()
            .await
            .context("Accept NAS relay connection")?;
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let acceptor = acceptor.clone();
        let app = app.clone();
        let cert = cert.clone();
        let identity_db = identity_db.clone();
        tokio::spawn(async move {
            let mut first = [0];
            match timeout(HANDSHAKE_TIMEOUT, stream.peek(&mut first)).await {
                Ok(Ok(1)) if first[0] == b'J' => {
                    let _ = timeout(
                        BOOTSTRAP_TIMEOUT,
                        openbitfun_relay_service::jbots::bootstrap(
                            stream,
                            cert.as_ref().clone(),
                            identity_db,
                        ),
                    )
                    .await;
                    drop(permit);
                    return;
                }
                Ok(Ok(1)) => {}
                _ => return,
            }
            let Ok(Ok(stream)) = timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await else {
                return;
            };
            let app = app.layer(Extension(ConnectInfo(peer)));
            // Hyper moves the I/O into the upgraded WebSocket. Keep the permit
            // there so active upgrades still count against the admission limit.
            let io = RelayIo {
                inner: TokioIo::new(stream),
                _permit: permit,
            };
            let connection = http1_builder()
                .serve_connection(io, TowerToHyperService::new(app))
                .with_upgrades();
            let _ = timeout(CONNECTION_TIMEOUT, connection).await;
        });
    }
}

struct RelayIo<I> {
    inner: I,
    _permit: OwnedSemaphorePermit,
}

impl<I: rt::Read + Unpin> rt::Read for RelayIo<I> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: rt::ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}

impl<I: rt::Write + Unpin> rt::Write for RelayIo<I> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

fn http1_builder() -> http1::Builder {
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT);
    http
}

pub async fn serve(listener: TcpListener, app: Router) -> anyhow::Result<()> {
    let local = listener.local_addr()?;
    let bind_ip = local.ip().to_canonical();
    ensure!(
        bind_ip.is_unspecified() || allowed_peer(bind_ip),
        "NAS admin listener requires a loopback, private, or wildcard bind address"
    );
    eprintln!(
        "NAS admin HTTP listening on {local}. Credentials and sessions are sent in cleartext. Use only on a trusted LAN; do not expose through a proxy or port forward."
    );

    let mut connections = JoinSet::new();
    loop {
        let (stream, peer) = listener
            .accept()
            .await
            .context("Accept NAS admin connection")?;
        while connections.try_join_next().is_some() {}
        // Enforce admission before HTTP parsing; never trust forwarded IP headers.
        if !allowed_peer(peer.ip()) || connections.len() >= MAX_ADMIN_CONNECTIONS {
            continue;
        }
        let app = app.clone().layer(Extension(ConnectInfo(peer)));
        connections.spawn(async move {
            let connection = http1_builder()
                .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app));
            // Bound connection lifetime as well, including slow bodies and responses.
            let _ = timeout(CONNECTION_TIMEOUT, connection).await;
        });
    }
}

fn allowed_peer(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
    }
}

fn tls_acceptor(
    root: &Path,
    tls_dir: &str,
    hosts: impl FnOnce() -> anyhow::Result<Vec<String>>,
) -> anyhow::Result<(TlsAcceptor, PathBuf, Vec<u8>)> {
    ensure!(cfg!(unix), "NAS TLS requires Unix private file permissions");
    check_private(root, true).context("Check NAS state directory")?;
    let dir = root.join(tls_dir);
    match fs::symlink_metadata(&dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            persist_identity(root, &dir, hosts()?)?;
        }
        Err(err) => return Err(err).with_context(|| format!("Inspect {tls_dir} directory")),
        Ok(_) => {}
    }
    check_private(&dir, true).with_context(|| format!("Check {tls_dir} directory"))?;
    let cert_path = dir.join(CERT_FILE);
    let key_path = dir.join(KEY_FILE);
    check_private(&cert_path, false)
        .with_context(|| format!("Check {tls_dir} certificate file"))?;
    check_private(&key_path, false).with_context(|| format!("Check {tls_dir} private key file"))?;
    let cert = CertificateDer::from_pem_file(&cert_path)
        .with_context(|| format!("Read {tls_dir} certificate"))?;
    let cert_der = cert.as_ref().to_vec();
    let key = PrivatePkcs8KeyDer::from_pem_file(&key_path)
        .with_context(|| format!("Read {tls_dir} private key"))?;
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_no_client_auth()
    .with_single_cert(vec![cert], key.into())
    .with_context(|| format!("Configure {tls_dir} identity"))?;
    Ok((TlsAcceptor::from(Arc::new(config)), cert_path, cert_der))
}

fn persist_identity(root: &Path, dir: &Path, hosts: Vec<String>) -> anyhow::Result<()> {
    let mut params = rcgen::CertificateParams::new(hosts)?;
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let key = rcgen::KeyPair::generate()?;
    let cert = params.self_signed(&key)?;

    let mut builder = tempfile::Builder::new();
    builder.prefix(".jbots-tls-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let staging = builder.tempdir_in(root).context("Stage NAS TLS identity")?;
    write_private(&staging.path().join(CERT_FILE), cert.pem().as_bytes())?;
    write_private(
        &staging.path().join(KEY_FILE),
        key.serialize_pem().as_bytes(),
    )?;
    fs::File::open(staging.path())?.sync_all()?;
    // Publish the pair together. A competing start can only install a complete,
    // nonempty directory; rename cannot overwrite it.
    match fs::rename(staging.path(), dir) {
        Ok(()) => fs::File::open(root)?.sync_all()?,
        Err(_) if dir.is_dir() => {} // The caller still checks type, mode and contents.
        Err(err) => return Err(err).context("Install NAS admin TLS identity"),
    }
    Ok(())
}

fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn check_private(path: &Path, directory: bool) -> anyhow::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        if directory {
            metadata.is_dir()
        } else {
            metadata.is_file()
        },
        "Expected a private directory or regular file, not a symlink"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "Insecure NAS admin TLS path permissions"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_and_private_tcp_peers_are_allowed() {
        for addr in [
            "127.0.0.1",
            "10.0.0.1",
            "172.31.255.254",
            "192.168.1.2",
            "::1",
            "fd00::1",
            "::ffff:192.168.1.2",
        ] {
            assert!(allowed_peer(addr.parse().unwrap()), "{addr}");
        }
        for addr in [
            "0.0.0.0",
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "169.254.1.2",
            "2001:4860::1",
            "::ffff:8.8.8.8",
        ] {
            assert!(!allowed_peer(addr.parse().unwrap()), "{addr}");
        }
    }

    #[tokio::test]
    async fn admin_serves_http_without_touching_legacy_identity() -> anyhow::Result<()> {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpStream,
        };

        let root = tempfile::tempdir()?;
        let legacy = root.path().join("nas-tls");
        fs::create_dir(&legacy)?;
        let cert = legacy.join(CERT_FILE);
        let key = legacy.join(KEY_FILE);
        fs::write(&cert, b"old certificate")?;
        fs::write(&key, b"old key")?;

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = Router::new().route(
            "/admin/",
            axum::routing::get(
                |ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>| async move {
                    peer.ip().to_string()
                },
            ),
        );
        let server = tokio::spawn(serve(listener, app));
        let response = timeout(Duration::from_secs(5), async {
            let mut stream = TcpStream::connect(addr).await?;
            stream
                .write_all(b"GET /admin/ HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 8.8.8.8\r\nConnection: close\r\n\r\n")
                .await?;
            let mut response = String::new();
            stream.read_to_string(&mut response).await?;
            Ok::<_, io::Error>(response)
        })
        .await;
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());

        let response = response??;
        assert!(response.starts_with("HTTP/1.1 200 "));
        assert_eq!(response.split_once("\r\n\r\n").unwrap().1, "127.0.0.1");
        assert_eq!(fs::read(cert)?.as_slice(), b"old certificate");
        assert_eq!(fs::read(key)?.as_slice(), b"old key");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn relay_identity_is_reused_and_missing_key_fails_closed() -> anyhow::Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let dir = root.path().join(RELAY_TLS_DIR);
        let (_, cert_path, relay_der) =
            tls_acceptor(root.path(), RELAY_TLS_DIR, || Ok(vec!["localhost".into()]))?;
        let relay = || tls_acceptor(root.path(), RELAY_TLS_DIR, || panic!("Replaced relay cert"));
        assert_eq!(cert_path, dir.join(CERT_FILE));
        let fingerprint_input = fs::read(&cert_path)?;
        assert_eq!(relay()?.2, relay_der);
        let key_path = dir.join(KEY_FILE);
        assert_eq!(fs::metadata(&key_path)?.permissions().mode() & 0o077, 0);
        assert_eq!(fs::read(cert_path)?, fingerprint_input);
        fs::remove_file(&key_path)?;
        assert!(relay().is_err());
        assert!(!key_path.exists());
        Ok(())
    }
}
