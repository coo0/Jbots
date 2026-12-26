//! Only the local fnOS gateway may supply the trusted user headers.
use anyhow::{ensure, Context};
use axum::{
    http::{header, HeaderValue, StatusCode},
    middleware, Router,
};
use openbitfun_relay_service::{jbots, jbots_admin};
use std::path::{Path, PathBuf};

pub(super) async fn initialize(root: &Path) -> anyhow::Result<()> {
    use std::io::Read;
    ensure!(cfg!(unix), "The fnOS gateway requires Unix");
    let issuer = root.join("issuer.key");
    let identity = root.join("identity.sqlite");
    let key = root.join("gateway.key");
    if !issuer.try_exists()? {
        for name in [
            "admin.json",
            "identity.sqlite",
            "directory.sqlite",
            "gateway.key",
            "join.pub",
            "relay-tls",
        ] {
            ensure!(
                !root.join(name).try_exists()?,
                "Missing issuer.key; restore the original state"
            );
        }
        super::create_private(&issuer, jbots::new_issuer_seed()?.as_bytes())?;
    }
    super::read_key(issuer.to_str().context("Expected UTF-8 state directory")?)?;
    if !key.try_exists()? {
        ensure!(
            !identity.try_exists()? || !jbots::has_gateway_bindings(&identity).await?,
            "Missing gateway.key; restore the original state"
        );
        let mut bytes = [0; 32];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        super::create_private(&key, &bytes)?;
    }
    Ok(())
}

pub(super) fn console(dist: PathBuf, api: Router) -> Router {
    super::console("/app/jbots-relay", dist, api)
        .layer(middleware::from_fn(
            |req: axum::extract::Request, next: middleware::Next| async move {
                jbots_admin::check_gateway_identity(req.headers())?;
                let mut response = next.run(req).await;
                response
                    .headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                Ok::<_, StatusCode>(response)
            },
        ))
        .route("/healthz", axum::routing::get(|| async { StatusCode::OK }))
}

#[cfg(unix)]
async fn bind(path: &Path) -> anyhow::Result<tokio::net::UnixListener> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use tokio::net::{UnixListener, UnixStream};
    let parent = path
        .parent()
        .context("Missing gateway directory")?
        .metadata()?;
    ensure!(
        parent.mode() & 0o022 == 0,
        "Gateway directory must not be writable by other users"
    );
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.file_type().is_socket() && meta.uid() == parent.uid(),
                "Unexpected gateway socket owner or type"
            );
            match UnixStream::connect(path).await {
                Err(err) if err.kind() == std::io::ErrorKind::ConnectionRefused => {
                    std::fs::remove_file(path)?
                }
                _ => anyhow::bail!("Gateway socket in use or inaccessible"),
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
        Err(err) => return Err(err.into()),
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

#[cfg(unix)]
pub(super) async fn serve(path: PathBuf, app: Router) -> anyhow::Result<()> {
    use hyper_util::{rt::TokioIo, service::TowerToHyperService};
    let listener = bind(&path).await.context("Bind fnOS gateway socket")?;
    let mut connections = tokio::task::JoinSet::new();
    loop {
        let (stream, _) = listener.accept().await?;
        while connections.try_join_next().is_some() {}
        if connections.len() >= 32 {
            continue;
        }
        let service = TowerToHyperService::new(app.clone());
        connections.spawn(async move {
            let connection =
                super::nas_tls::http1_builder().serve_connection(TokioIo::new(stream), service);
            let _ = tokio::time::timeout(std::time::Duration::from_secs(120), connection).await;
        });
    }
}

#[cfg(not(unix))]
pub(super) async fn serve(_: PathBuf, _: Router) -> anyhow::Result<()> {
    anyhow::bail!("The fnOS gateway requires Unix")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[tokio::test]
    async fn gateway_checks_html_assets_and_api_on_the_socket() -> anyhow::Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let root = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let path = root.path().join("app.sock");
        let dist = root.path().join("admin");
        std::fs::create_dir_all(dist.join("assets"))?;
        std::fs::write(dist.join("index.html"), "admin page")?;
        std::fs::write(dist.join("assets/app.js"), "admin asset")?;
        initialize(root.path()).await?;
        let api = jbots_admin::gateway_router(root.path().join("identity.sqlite"), 35730, None)?;
        let task = tokio::spawn(serve(path.clone(), console(dist, api)));
        for _ in 0..100 {
            if path.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        for target in [
            "/healthz",
            "/app/jbots-relay/",
            "/app/jbots-relay/assets/app.js",
            "/app/jbots-relay/api/groups",
        ] {
            for (headers, status) in [
                ("", 401),
                ("X-Trim-Userid: 1\r\nX-Trim-Isadmin: false\r\n", 403),
                ("X-Trim-Userid: 1\r\nX-Trim-Isadmin: true\r\n", 200),
            ] {
                let mut stream = tokio::net::UnixStream::connect(&path).await?;
                stream.write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n{headers}Connection: close\r\n\r\n").as_bytes()).await?;
                let mut response = String::new();
                stream.read_to_string(&mut response).await?;
                let expected = if target == "/healthz" { 200 } else { status };
                assert!(
                    response.starts_with(&format!("HTTP/1.1 {expected} ")),
                    "{target}: {:?}",
                    response.lines().next()
                );
                if status == 200 && target != "/healthz" {
                    assert!(response.contains("frame-ancestors 'self'"));
                    assert!(response.contains("cache-control: no-store"));
                }
            }
        }
        task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn private_socket_only_replaces_stale_socket() -> anyhow::Result<()> {
        let root = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let path = root.path().join("app.sock");
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o770))?;
        assert!(bind(&path).await.is_err());
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
        let listener = bind(&path).await?;
        assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
        assert!(bind(&path).await.is_err());
        drop(listener);
        drop(bind(&path).await?);
        let link = root.path().join("link");
        symlink(&path, &link)?;
        assert!(bind(&link).await.is_err());
        assert!(link.is_symlink());
        Ok(())
    }

    #[tokio::test]
    async fn initialization_preserves_existing_identity() -> anyhow::Result<()> {
        let root = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let key = root.path().join("gateway.key");
        let issuer = root.path().join("issuer.key");
        initialize(root.path()).await?;
        let original = std::fs::read(&key)?;
        assert_eq!(original.len(), 32);
        initialize(root.path()).await?;
        assert_eq!(original, std::fs::read(key)?);
        std::fs::remove_file(&issuer)?;
        assert!(initialize(root.path()).await.is_err());
        assert!(!issuer.exists());
        Ok(())
    }
}
