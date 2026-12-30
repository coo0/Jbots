//! Explicit user-initiated transfers. No installation or process execution here.
use super::*;
use std::{
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

fn report_intermediate(remaining: u64, elapsed: Duration) -> bool {
    remaining != 0 && elapsed >= PROGRESS_INTERVAL
}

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

/// Uses HTTPS and allows at most one redirect to the release asset CDN.
/// The caller must supply a URL already matched against the signed offer.
pub async fn native_download_client() -> Result<reqwest::Client, &'static str> {
    let redirects = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() == 1 && asset_redirect(attempt.url()) {
            attempt.follow()
        } else {
            attempt.stop()
        }
    });
    network::client("asset", redirects, 900, 45).await
}

/// Starts a download from a validated offer URL, retrying transient failures
/// before returning the response. The caller owns body streaming and validation.
pub async fn native_response(
    url: &str,
    retrying: impl Fn() + Send,
) -> Result<reqwest::Response, &'static str> {
    let client = native_download_client().await?;
    network::retry("asset", |attempt| {
        if attempt > 1 {
            retrying();
        }
        network::get(&client, url)
    })
    .await
}

async fn transfer(
    dir: &Path,
    url: &str,
    size: u64,
    progress: &(impl Fn(u64, u64) + Sync),
) -> Result<tempfile::NamedTempFile, &'static str> {
    let client = native_download_client().await?;
    transfer_from(&client, dir, url, size, progress).await
}

async fn transfer_from(
    client: &reqwest::Client,
    dir: &Path,
    url: &str,
    size: u64,
    progress: &(impl Fn(u64, u64) + Sync),
) -> Result<tempfile::NamedTempFile, &'static str> {
    progress(0, size);
    let mut last_report = Instant::now();
    // Retry from the signed URL only before writing any bytes. This also
    // obtains a fresh asset redirect rather than replaying a CDN URL.
    let (mut response, mut chunk, attempt) = network::retry("asset", |attempt| async move {
        let mut response = network::get(client, url).await?;
        if response.content_length().is_some_and(|len| len != size) {
            return Err(network::Failure::length_mismatch());
        }
        let first = response
            .chunk()
            .await
            .map_err(|error| network::Failure::transport("body", error, true))?;
        Ok((response, first, attempt))
    })
    .await?;
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| "storage")?;
    let mut remaining = size;
    while let Some(data) = chunk {
        remaining = remaining.checked_sub(data.len() as u64).ok_or("package")?;
        temp.write_all(&data).map_err(|_| "storage")?;
        if !data.is_empty() && report_intermediate(remaining, last_report.elapsed()) {
            progress(size - remaining, size);
            last_report = Instant::now();
        }
        chunk = response.chunk().await.map_err(|error| {
            network::Failure::transport("body", error, false).report("asset", attempt, false)
        })?;
    }
    if remaining != 0 {
        return Err("package");
    }
    temp.as_file().sync_all().map_err(|_| "storage")?;
    progress(size, size);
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
    prepare_with_progress(dir, target, local, expected_url, install, |_, _| {}).await
}

/// Like [`prepare`], with `(bytes_written, signed_total_bytes)` notifications.
/// Reports `(0, total)` before the asset request, then at most once per 100 ms
/// for intermediate writes. `(total, total)` is sent after the complete body is
/// written, before package verification and persistence; await the result.
/// `install == true` re-verifies a staged file without reporting progress.
/// The callback runs inline and should return promptly.
pub async fn prepare_with_progress(
    dir: &Path,
    target: Target,
    local: InstalledVersion<'_>,
    expected_url: &str,
    install: bool,
    progress: impl Fn(u64, u64) + Send + Sync,
) -> Result<Prepared, &'static str> {
    prepare_with_commit(dir, target, local, expected_url, install, progress, || {
        Ok(())
    })
    .await
}

/// Like [`prepare_with_progress`], but allow the host to veto persistence after
/// verification. Rechecking an existing installation never invokes the callback.
pub async fn prepare_with_commit(
    dir: &Path,
    target: Target,
    local: InstalledVersion<'_>,
    expected_url: &str,
    install: bool,
    progress: impl Fn(u64, u64) + Send + Sync,
    before_persist: impl FnOnce() -> Result<(), &'static str> + Send,
) -> Result<Prepared, &'static str> {
    let key = catalog_key()?;
    let loaded = load(dir, true, key, fetch()).await?;
    stage(
        dir,
        target,
        local,
        expected_url,
        install,
        loaded,
        |url: String, size| async move { transfer(dir, &url, size, &progress).await },
        before_persist,
    )
    .await
}

async fn stage<F: std::future::Future<Output = Result<tempfile::NamedTempFile, &'static str>>>(
    dir: &Path,
    target: Target,
    local: InstalledVersion<'_>,
    expected_url: &str,
    install: bool,
    (catalog, seed, checked_at, lock): (Catalog, [u8; 32], u64, File),
    download: impl FnOnce(String, u64) -> F,
    before_persist: impl FnOnce() -> Result<(), &'static str>,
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
        Some(download(url.to_owned(), asset.size()).await?)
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
        persist_download(temp, &path, before_persist)?;
    }
    Ok(Prepared {
        path,
        report,
        sha256,
        interactive,
        _lock: lock,
    })
}

fn persist_download(
    temp: tempfile::NamedTempFile,
    path: &Path,
    before_persist: impl FnOnce() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    before_persist()?;
    temp.persist(path).map_err(|_| "storage")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        sync::Mutex,
        time::Duration,
    };
    use InstalledVersion::Semver;
    use Target::LinuxX64;

    #[test]
    fn cancelled_download_never_replaces_the_previous_package() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package");
        fs::write(&path, b"previous").unwrap();
        let mut temp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        temp.write_all(b"replacement").unwrap();
        let partial = temp.path().to_owned();
        assert_eq!(
            persist_download(temp, &path, || Err("cancelled")),
            Err("cancelled")
        );
        assert!(!partial.exists());
        assert_eq!(fs::read(&path).unwrap(), b"previous");
    }

    // Exercise the HTTP transfer without changing the production HTTPS policy.
    fn serve(responses: &'static [&'static str]) -> (String, std::thread::JoinHandle<()>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/asset", server.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            for response in responses {
                let (mut socket, _) = server.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&socket);
                let mut line = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                drop(reader);
                socket.write_all(response.as_bytes()).unwrap();
            }
        });
        (url, worker)
    }

    #[tokio::test]
    #[ignore = "downloads the signed public Linux AppImage into a temporary directory"]
    async fn live_linux_native_download() {
        let dir = tempfile::tempdir().unwrap();
        let key = include_str!("../../../../../../products/jbots/preview.pub").trim();
        let preview = fetch().await.unwrap();
        let catalog = Catalog::verify(preview.as_bytes(), &[key], now(), None).unwrap();
        let target = Target::LinuxX64;
        let local = InstalledVersion::Semver("2.0.5");
        let report = report_for(&catalog, target, local, &[0; 32], now()).unwrap();
        let url = report.url.as_deref().unwrap();
        let offer = native_offer_from(
            dir.path(),
            target,
            local,
            url,
            key,
            async { Ok(preview) },
            fetch_envelope(DESKTOP_SOURCE, "desktop", &|| {}),
        )
        .await
        .unwrap();
        let mut response = native_response(url, || eprintln!("Retrying asset"))
            .await
            .unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        while let Some(chunk) = response.chunk().await.unwrap() {
            assert!(file.as_file().metadata().unwrap().len() + chunk.len() as u64 <= offer.size);
            file.write_all(&chunk).unwrap();
        }
        verify(&catalog, target, file.path()).unwrap();
        eprintln!(
            "Verified Linux {} ({} bytes)",
            report.version.unwrap(),
            offer.size
        );
    }

    fn test_client() -> reqwest::Client {
        crate::tls_provider::ensure_ring_crypto_provider();
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn transient_failure_then_reports_bytes_using_the_signed_total() {
        let (url, worker) = serve(&[
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n2\r\nab\r\n3\r\ncde\r\n0\r\n\r\n",
        ]);
        let dir = tempfile::tempdir().unwrap();
        let updates = Mutex::new(Vec::new());
        let temp = transfer_from(&test_client(), dir.path(), &url, 5, &|written, total| {
            updates.lock().unwrap().push((written, total));
        })
        .await
        .unwrap();
        worker.join().unwrap();
        assert_eq!(fs::read(temp.path()).unwrap(), b"abcde");
        let updates = updates.into_inner().unwrap();
        assert_eq!(updates.first(), Some(&(0, 5)));
        assert_eq!(updates.last(), Some(&(5, 5)));
        assert!(updates
            .iter()
            .all(|&(written, total)| total == 5 && written <= total));
        assert!(updates.windows(2).all(|pair| pair[0].0 < pair[1].0));
    }

    #[test]
    fn intermediate_progress_requires_100_ms_and_never_reports_completion() {
        assert!(!report_intermediate(1, Duration::from_millis(99)));
        assert!(report_intermediate(1, Duration::from_millis(100)));
        assert!(!report_intermediate(0, Duration::from_secs(1)));
    }

    #[tokio::test]
    async fn rejects_a_wrong_content_length_after_only_the_start_notification() {
        let (url, worker) =
            serve(&["HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nabcde"]);
        let dir = tempfile::tempdir().unwrap();
        let updates = Mutex::new(Vec::new());
        assert_eq!(
            transfer_from(&test_client(), dir.path(), &url, 4, &|written, total| {
                updates.lock().unwrap().push((written, total));
            })
            .await
            .err(),
            Some("network")
        );
        worker.join().unwrap();
        assert_eq!(updates.into_inner().unwrap(), [(0, 4)]);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[tokio::test]
    async fn rejects_an_oversized_chunked_download_and_cleans_up() {
        let (url, worker) = serve(&[
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\nabcd\r\n1\r\ne\r\n0\r\n\r\n",
        ]);
        let dir = tempfile::tempdir().unwrap();
        let updates = Mutex::new(Vec::new());
        assert_eq!(
            transfer_from(&test_client(), dir.path(), &url, 4, &|written, total| {
                updates.lock().unwrap().push((written, total));
            })
            .await
            .err(),
            Some("package")
        );
        worker.join().unwrap();
        assert!(updates
            .into_inner()
            .unwrap()
            .iter()
            .all(|&(written, total)| written < total && total == 4));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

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
            async |_: String, _: u64| -> Result<tempfile::NamedTempFile, &'static str> {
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
                no_request,
                || panic!("unexpected persistence"),
            )
            .await
            .err(),
            Some("changed")
        );
        let download = async |_: String, size: u64| {
            assert_eq!(size, bytes.len() as u64);
            let mut out = tempfile::NamedTempFile::new_in(root).unwrap();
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
            || Ok(()),
        )
        .await
        .unwrap();
        assert!(guard.interactive);
        assert_eq!(read().await.err(), Some("busy"));
        let path = guard.path.clone();
        drop(guard);
        let broken = async |_: String, _: u64| Ok(tempfile::NamedTempFile::new_in(root).unwrap());
        assert_eq!(
            stage(
                root,
                LinuxX64,
                local,
                &url,
                false,
                read().await.unwrap(),
                broken,
                || panic!("unexpected persistence"),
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
            || panic!("unexpected persistence"),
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
                no_request,
                || panic!("unexpected persistence"),
            )
            .await
            .err(),
            Some("package")
        );
    }
}
