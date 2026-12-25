//! Explicit user-initiated transfers. No installation or process execution here.
use super::*;
use std::{io::Write, path::PathBuf};

pub struct Prepared {
    pub path: PathBuf,
    pub report: Report,
    pub sha256: String,
    pub interactive: bool,
    _lock: File,
}

fn asset_redirect(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("release-assets.githubusercontent.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.path().starts_with("/github-production-release-asset/")
}

async fn transfer(
    dir: &Path,
    url: &str,
    size: u64,
) -> Result<tempfile::NamedTempFile, &'static str> {
    let client = reqwest::Client::builder()
        .tls_backend_preconfigured(crate::tls_provider::bundled_tls_client_config(&[
            b"http/1.1",
        ]))
        .https_only(true)
        .referer(false)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() == 1 && asset_redirect(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .timeout(Duration::from_secs(900))
        .build()
        .map_err(|_| "network")?;
    let mut response = client.get(url).send().await.map_err(|_| "network")?;
    if response.status() != reqwest::StatusCode::OK
        || response.content_length().is_some_and(|len| len != size)
    {
        return Err("network");
    }
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| "storage")?;
    let mut remaining = size;
    while let Some(chunk) = response.chunk().await.map_err(|_| "network")? {
        remaining = remaining.checked_sub(chunk.len() as u64).ok_or("package")?;
        temp.write_all(&chunk).map_err(|_| "storage")?;
    }
    if remaining != 0 {
        return Err("package");
    }
    temp.as_file().sync_all().map_err(|_| "storage")?;
    Ok(temp)
}

fn verify(catalog: &Catalog, target: Target, path: &Path) -> Result<(), &'static str> {
    let meta = path.symlink_metadata().map_err(|_| "storage")?;
    if !meta.is_file() || meta.len() != catalog.assets()[target as usize].size() {
        return Err("package");
    }
    let mut file = File::open(path).map_err(|_| "storage")?;
    let mut buf = vec![0; 128 * 1024];
    let chunks = std::iter::from_fn(|| match file.read(&mut buf) {
        Ok(0) => None,
        Ok(n) => Some(Ok(buf[..n].to_vec())),
        Err(err) => Some(Err(err)),
    });
    catalog
        .verify_package(target, chunks)
        .map_err(|_| "package")
}

/// `expected_url` is only a confirmation token, never used as a destination.
/// Keep the returned guard alive through the platform-specific handoff.
pub async fn prepare(
    dir: &Path,
    target: Target,
    local: InstalledVersion<'_>,
    expected_url: &str,
    install: bool,
) -> Result<Prepared, &'static str> {
    let key = option_env!("JBOTS_CATALOG_PUBKEY").unwrap_or_default();
    if option_env!("JBOTS_CATALOG_URL") != Some(SOURCE) || key.is_empty() {
        return Err("configuration");
    }
    let loaded = load(dir, true, key, fetch()).await?;
    stage(dir, target, local, expected_url, install, loaded, transfer).await
}

async fn stage(
    dir: &Path,
    target: Target,
    local: InstalledVersion<'_>,
    expected_url: &str,
    install: bool,
    (catalog, seed, checked_at, lock): (Catalog, [u8; 32], u64, File),
    download: impl AsyncFnOnce(&Path, &str, u64) -> Result<tempfile::NamedTempFile, &'static str>,
) -> Result<Prepared, &'static str> {
    let report = report_for(&catalog, target, local, &seed, checked_at)?;
    let url = report
        .url
        .as_deref()
        .filter(|s| *s == expected_url)
        .ok_or("changed")?;
    let asset = &catalog.assets()[target as usize];
    let interactive = asset.interactive();
    if install && !interactive {
        return Err("manual");
    }
    let sha256 = asset.sha256();
    let path = dir.join(asset.name());
    let temp = if install {
        None
    } else {
        Some(download(dir, url, asset.size()).await?)
    };
    let candidate = temp
        .as_ref()
        .map_or(path.as_path(), |t| t.path())
        .to_owned();
    let (catalog, lock) = tokio::task::spawn_blocking(move || {
        verify(&catalog, target, &candidate)?;
        Ok::<_, &'static str>((catalog, lock))
    })
    .await
    .map_err(|_| "storage")??;
    // A large download may outlive the validity of its signed catalog.
    report_for(&catalog, target, local, &seed, checked_at)?;
    if let Some(temp) = temp {
        temp.persist(&path).map_err(|_| "storage")?;
    }
    Ok(Prepared {
        path,
        report,
        sha256,
        interactive,
        _lock: lock,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use InstalledVersion::Semver;
    use Target::LinuxX64;

    #[test]
    fn restrict_asset_redirects() {
        let good = "https://release-assets.githubusercontent.com/github-production-release-asset/1/example?sig=test";
        assert!(asset_redirect(&good.parse().unwrap()));
        for bad in [
            good.replace("https:", "http:"),
            good.replace(".com/", ".com.example/"),
            good.replace("://", "://user@"),
            good.replace(".com/", ".com:8443/"),
            good.replace("/github-production-release-asset/", "/other/"),
        ] {
            assert!(!asset_redirect(&bad.parse().unwrap()));
        }
    }

    #[tokio::test]
    async fn disabled_transfer_leaves_no_files() {
        if configured() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            prepare(
                tmp.path(),
                LinuxX64,
                Semver("1.0.0"),
                "https://example.org",
                false
            )
            .await
            .err(),
            Some("configuration")
        );
        assert_eq!(tmp.path().read_dir().unwrap().count(), 0);
    }

    #[tokio::test]
    #[ignore = "requires signed interactive dry-run and package directory"]
    async fn staged_install_recovers_from_interruption_and_rejects_changes() {
        let fixture = PathBuf::from(std::env::var("JBOTS_INTERACTIVE_FIXTURE").unwrap());
        let key = fs::read_to_string(fixture.join("interactive.pub")).unwrap();
        let data = fs::read_to_string(fixture.join("interactive.json")).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let read = || load(root, true, &key, async { Ok(data.clone()) });
        let local = Semver("1.0.0");
        let loaded = read().await.unwrap();
        let url = report_for(&loaded.0, LinuxX64, local, &loaded.1, loaded.2)
            .unwrap()
            .url
            .unwrap();
        let bytes = fs::read(
            fixture
                .join("jbots-release")
                .join(url.rsplit('/').next().unwrap()),
        )
        .unwrap();
        let no_request =
            async |_: &Path, _: &str, _: u64| -> Result<tempfile::NamedTempFile, &'static str> {
                panic!("unexpected request")
            };
        assert_eq!(
            stage(
                root,
                LinuxX64,
                local,
                "https://example.org/",
                false,
                loaded,
                no_request
            )
            .await
            .err(),
            Some("changed")
        );
        let download = async |dir: &Path, _: &str, size: u64| {
            assert_eq!(size, bytes.len() as u64);
            let mut out = tempfile::NamedTempFile::new_in(dir).unwrap();
            out.write_all(&bytes).unwrap();
            Ok(out)
        };
        let guard = stage(
            root,
            LinuxX64,
            local,
            &url,
            false,
            read().await.unwrap(),
            download,
        )
        .await
        .unwrap();
        assert!(guard.interactive);
        assert_eq!(read().await.err(), Some("busy"));
        let path = guard.path.clone();
        drop(guard);
        let broken =
            async |dir: &Path, _: &str, _: u64| Ok(tempfile::NamedTempFile::new_in(dir).unwrap());
        assert_eq!(
            stage(
                root,
                LinuxX64,
                local,
                &url,
                false,
                read().await.unwrap(),
                broken
            )
            .await
            .err(),
            Some("package")
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        stage(
            root,
            LinuxX64,
            local,
            &url,
            true,
            read().await.unwrap(),
            no_request,
        )
        .await
        .unwrap();
        let mut changed = bytes;
        changed[0] ^= 1;
        fs::write(path, changed).unwrap();
        assert_eq!(
            stage(
                root,
                LinuxX64,
                local,
                &url,
                true,
                read().await.unwrap(),
                no_request
            )
            .await
            .err(),
            Some("package")
        );
    }
}
