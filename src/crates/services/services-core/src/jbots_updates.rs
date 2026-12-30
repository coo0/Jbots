//! Local JBots updates. Only the signed catalog supplies download destinations.
mod download;
mod network;
pub use download::{
    native_download_client, native_response, prepare, prepare_with_commit, prepare_with_progress,
    Prepared,
};
use openbitfun_product_domains::jbots_updates::{
    verify_envelope, Catalog, Checkpoint, Decision, Error,
};
pub use openbitfun_product_domains::jbots_updates::{InstalledVersion, Target};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const SOURCE: &str = "https://raw.githubusercontent.com/coo0/Jbots/jbots-updates/v1/preview.json";
const DESKTOP_SOURCE: &str =
    "https://raw.githubusercontent.com/coo0/Jbots/jbots-updates/v1/desktop.json";
const LIMIT: usize = 64 * 1024;
const INTERVAL: u64 = 6 * 3600;

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub status: &'static str,
    pub checked_at: Option<u64>,
    pub version: Option<String>,
    pub build: Option<u64>,
    pub notes: Option<String>,
    pub url: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub interactive: bool,
    pub error: Option<&'static str>,
}

impl Report {
    pub fn failed(error: &'static str) -> Self {
        Self {
            status: "failed",
            error: Some(error),
            ..Self::default()
        }
    }
    pub fn disabled() -> Self {
        Self {
            status: "disabled",
            ..Self::default()
        }
    }
}

#[derive(Serialize, Deserialize)]
struct State {
    seed: [u8; 32],
    checkpoint: Checkpoint,
    checked_at: u64,
    envelope: String,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn reason(error: Error) -> &'static str {
    match error {
        Error::Time => "time",
        Error::Replay | Error::ChangedPackage(_) => "rollback",
        Error::InstalledVersion | Error::InstalledIdentity => "installed",
        Error::Signature | Error::UntrustedKey => "signature",
        _ => "catalog",
    }
}

async fn fetch() -> Result<String, &'static str> {
    fetch_envelope(SOURCE, "catalog", &|| {}).await
}

async fn fetch_envelope(
    url: &str,
    resource: &'static str,
    retrying: &(impl Fn() + Sync),
) -> Result<String, &'static str> {
    let client = network::client(resource, reqwest::redirect::Policy::none(), 25, 15).await?;
    let client = &client;
    let data = network::retry(resource, |attempt| async move {
        if attempt > 1 {
            retrying();
        }
        let mut response = network::get(client, url).await?;
        let mut data = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| network::Failure::transport("body", error, true))?
        {
            if chunk.len() > LIMIT - data.len() {
                return Ok(None);
            }
            data.extend_from_slice(&chunk);
        }
        Ok(Some(data))
    })
    .await?;
    String::from_utf8(data.ok_or("catalog")?).map_err(|_| "catalog")
}

pub fn configured() -> bool {
    !option_env!("JBOTS_CATALOG_URL")
        .unwrap_or_default()
        .is_empty()
        || !option_env!("JBOTS_CATALOG_PUBKEY")
            .unwrap_or_default()
            .is_empty()
}

#[derive(Debug)]
pub struct NativeOffer {
    pub report: Report,
    pub manifest: Vec<u8>,
    pub sha256: String,
    pub size: u64,
    _lock: File,
}

/// Forces a fresh preview check before fetching the desktop manifest. Keep the
/// offer alive through handoff, and match the manifest version and URL against
/// `report` before attempting a download.
pub async fn native_offer(
    dir: &Path,
    target: Target,
    local: InstalledVersion<'_>,
    expected_url: &str,
    retrying: impl Fn() + Send + Sync,
) -> Result<NativeOffer, &'static str> {
    let key = catalog_key()?;
    native_offer_from(
        dir,
        target,
        local,
        expected_url,
        key,
        fetch_envelope(SOURCE, "catalog", &retrying),
        fetch_envelope(DESKTOP_SOURCE, "desktop", &retrying),
    )
    .await
}

async fn native_offer_from(
    dir: &Path,
    target: Target,
    local: InstalledVersion<'_>,
    expected_url: &str,
    key: &str,
    preview: impl std::future::Future<Output = Result<String, &'static str>>,
    desktop: impl std::future::Future<Output = Result<String, &'static str>>,
) -> Result<NativeOffer, &'static str> {
    if matches!(target, Target::AndroidArm64 | Target::FnosX64) {
        return Err("installed");
    }
    let (catalog, seed, checked_at, lock) = load(dir, true, key, preview).await?;
    let report = report_for(&catalog, target, local, &seed, checked_at)?;
    if report.url.as_deref() != Some(expected_url) {
        return Err("changed");
    }
    if !report.interactive {
        return Err("manual");
    }
    let envelope = desktop.await?;
    let manifest = verify_envelope(envelope.as_bytes(), &[key]).map_err(reason)?;
    // Do not hand off an offer whose authorizing catalog expired while fetching.
    report_for(&catalog, target, local, &seed, checked_at)?;
    // Keep the original signed envelope, never a trusted deserialized offer.
    // Failure to cache must not invalidate an otherwise verified online update.
    if let Err(error) = cache_desktop(dir, &envelope) {
        log::warn!("Could not cache JBots desktop manifest: {error}");
    }
    Ok(offer_for(report, manifest, &catalog, target, lock))
}

fn cache_desktop(dir: &Path, envelope: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(envelope.as_bytes())?;
    temp.persist(dir.join("jbots-desktop.json"))?;
    Ok(())
}

/// Offline display only. Installation still requires a fresh native_offer.
pub fn cached_native_offer(
    dir: &Path,
    target: Target,
    local: InstalledVersion<'_>,
) -> Result<Option<NativeOffer>, &'static str> {
    cached_offer_from(dir, target, local, catalog_key()?)
}

fn cached_offer_from(
    dir: &Path,
    target: Target,
    local: InstalledVersion<'_>,
    key: &str,
) -> Result<Option<NativeOffer>, &'static str> {
    let path = dir.join("jbots-desktop.json");
    if !path.is_file() || matches!(target, Target::AndroidArm64 | Target::FnosX64) {
        return Ok(None);
    }
    let (state, lock) = read_locked(dir, false)?;
    let Some(state) = state else { return Ok(None) };
    let catalog = Catalog::verify(
        state.envelope.as_bytes(),
        &[key],
        now(),
        Some(&state.checkpoint),
    )
    .map_err(reason)?;
    let report = report_for(&catalog, target, local, &state.seed, state.checked_at)?;
    if !report.interactive {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(LIMIT as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| "storage")?;
    let manifest = verify_envelope(&bytes, &[key]).map_err(reason)?;
    Ok(Some(offer_for(report, manifest, &catalog, target, lock)))
}

fn offer_for(
    report: Report,
    manifest: Vec<u8>,
    catalog: &Catalog,
    target: Target,
    lock: File,
) -> NativeOffer {
    let asset = &catalog.assets()[target as usize];
    NativeOffer {
        report,
        manifest,
        sha256: asset.sha256(),
        size: asset.size(),
        _lock: lock,
    }
}

fn catalog_key() -> Result<&'static str, &'static str> {
    let key = option_env!("JBOTS_CATALOG_PUBKEY").unwrap_or_default();
    if option_env!("JBOTS_CATALOG_URL") == Some(SOURCE) && !key.is_empty() {
        Ok(key)
    } else {
        Err("configuration")
    }
}

pub async fn check(dir: &Path, target: Target, local: InstalledVersion<'_>, force: bool) -> Report {
    if !configured() {
        return Report::disabled();
    }
    let key = match catalog_key() {
        Ok(key) => key,
        Err(error) => return Report::failed(error),
    };
    discover(dir, target, local, force, key, fetch())
        .await
        .unwrap_or_else(Report::failed)
}

async fn discover(
    dir: &Path,
    target: Target,
    local: InstalledVersion<'_>,
    force: bool,
    key: &str,
    request: impl std::future::Future<Output = Result<String, &'static str>>,
) -> Result<Report, &'static str> {
    let (catalog, seed, checked_at, _lock) = match load(dir, force, key, request).await {
        Err("busy") => {
            return Ok(Report {
                status: "busy",
                ..Report::default()
            })
        }
        other => other?,
    };
    report_for(&catalog, target, local, &seed, checked_at)
}

fn read_locked(dir: &Path, create: bool) -> Result<(Option<State>, File), &'static str> {
    if create {
        fs::create_dir_all(dir).map_err(|_| "storage")?;
    }
    // A separate inode keeps the lock across atomic replacement and process exits.
    let lock = File::options()
        .create(create)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("jbots-preview.lock"))
        .map_err(|_| "storage")?;
    match lock.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) => return Err("busy"),
        Err(_) => return Err("storage"),
    }
    let path = dir.join("jbots-preview.json");
    let state: Option<State> = match File::open(&path) {
        Ok(file) => {
            Some(serde_json::from_reader(file.take(2 * LIMIT as u64)).map_err(|_| "storage")?)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        Err(_) => return Err("storage"),
    };
    Ok((state, lock))
}

async fn load(
    dir: &Path,
    force: bool,
    key: &str,
    request: impl std::future::Future<Output = Result<String, &'static str>>,
) -> Result<(Catalog, [u8; 32], u64, File), &'static str> {
    let (state, lock) = read_locked(dir, true)?;
    let path = dir.join("jbots-preview.json");
    let previous = state.as_ref().map(|s| &s.checkpoint);
    let seed = state.as_ref().map(|s| s.seed).unwrap_or_else(rand::random);
    let cached = state
        .as_ref()
        .filter(|s| {
            !force
                && now()
                    .checked_sub(s.checked_at)
                    .is_some_and(|age| age < INTERVAL)
        })
        .and_then(|s| {
            Catalog::verify(s.envelope.as_bytes(), &[key], now(), previous)
                .ok()
                .map(|c| (c, s.checked_at))
        });
    let (catalog, checked_at) = if let Some(hit) = cached {
        hit
    } else {
        let envelope = request.await?;
        let checked_at = now();
        let catalog =
            Catalog::verify(envelope.as_bytes(), &[key], checked_at, previous).map_err(reason)?;
        let next = State {
            seed,
            checkpoint: catalog.checkpoint().clone(),
            checked_at,
            envelope,
        };
        let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| "storage")?;
        serde_json::to_writer(&mut temp, &next).map_err(|_| "storage")?;
        temp.as_file().sync_all().map_err(|_| "storage")?;
        temp.persist(path).map_err(|_| "storage")?;
        (catalog, checked_at)
    };
    Ok((catalog, seed, checked_at, lock))
}

fn report_for(
    catalog: &Catalog,
    target: Target,
    local: InstalledVersion<'_>,
    seed: &[u8; 32],
    checked_at: u64,
) -> Result<Report, &'static str> {
    let mut result = Report {
        checked_at: Some(checked_at),
        ..Report::default()
    };
    result.status = match catalog
        .select(target, target.identity(), local, seed, now())
        .map_err(reason)?
    {
        Decision::Current => "current",
        Decision::Paused => "paused",
        Decision::OutsideRollout => "outsideRollout",
        Decision::Manual { asset, url } => {
            result.version = Some(asset.version().to_string());
            result.build = (asset.build() != 0).then(|| asset.build());
            result.notes = Some(catalog.notes().to_owned());
            result.url = Some(url);
            result.interactive = asset.interactive();
            "manual"
        }
    };
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use InstalledVersion::{AndroidBuild, Semver};
    use Target::{AndroidArm64, FnosX64, LinuxX64};

    #[test]
    fn disabled_does_not_create_state() {
        if configured() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unused");
        let report = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(check(&path, LinuxX64, Semver("2.0.0"), true));
        assert_eq!(report.status, "disabled");
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn busy_and_damaged_checkpoint_never_fetch() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let lock = File::create(root.join("jbots-preview.lock")).unwrap();
        lock.try_lock().unwrap();
        let run = || {
            discover(root, FnosX64, Semver("2.0.15"), true, "", async {
                panic!("unexpected request")
            })
        };
        assert_eq!(run().await.unwrap().status, "busy");
        drop(lock);
        let path = root.join("jbots-preview.json");
        fs::write(&path, "broken").unwrap();
        assert_eq!(run().await.unwrap_err(), "storage");
        assert_eq!(fs::read_to_string(path).unwrap(), "broken");
    }

    #[tokio::test]
    async fn native_offer_never_fetches_desktop_without_an_authorized_preview() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let unexpected = || async { panic!("unexpected request") };
        let url = "https://example.invalid/asset";
        let offer = |target, local| {
            native_offer_from(root, target, local, url, "", unexpected(), unexpected())
        };
        assert_eq!(
            offer(AndroidArm64, AndroidBuild(16)).await.unwrap_err(),
            "installed"
        );
        assert_eq!(
            offer(FnosX64, Semver("2.0.0")).await.unwrap_err(),
            "installed"
        );

        let lock = File::create(root.join("jbots-preview.lock")).unwrap();
        lock.try_lock().unwrap();
        assert_eq!(offer(LinuxX64, Semver("2.0.0")).await.unwrap_err(), "busy");
        drop(lock);
        assert_eq!(
            native_offer_from(
                root,
                LinuxX64,
                Semver("2.0.0"),
                url,
                "",
                async { Ok("{}".into()) },
                unexpected()
            )
            .await
            .unwrap_err(),
            "catalog"
        );
    }

    #[tokio::test]
    #[ignore = "requires JBOTS_INTERACTIVE_FIXTURE and JBOTS_TEST_DESKTOP_CATALOG"]
    async fn native_offer_verifies_manifest_and_holds_preview_lock() {
        let fixture =
            std::path::PathBuf::from(std::env::var_os("JBOTS_INTERACTIVE_FIXTURE").unwrap());
        let key = fs::read_to_string(fixture.join("interactive.pub")).unwrap();
        let key = key.trim();
        let preview = fs::read_to_string(fixture.join("interactive.json")).unwrap();
        let envelope =
            fs::read_to_string(std::env::var_os("JBOTS_TEST_DESKTOP_CATALOG").unwrap()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let local = Semver("1.0.0");
        let target = LinuxX64;
        let catalog = Catalog::verify(preview.as_bytes(), &[key], now(), None).unwrap();
        let report = report_for(&catalog, target, local, &[0; 32], now()).unwrap();
        let url = report.url.as_deref().unwrap();
        let changed = native_offer_from(
            root,
            target,
            local,
            "",
            key,
            async { Ok(preview.clone()) },
            async { panic!("mismatched confirmation must not fetch the desktop manifest") },
        )
        .await
        .unwrap_err();
        assert_eq!(changed, "changed");
        let offer = native_offer_from(
            root,
            target,
            local,
            url,
            key,
            async { Ok(preview.clone()) },
            async { Ok(envelope.clone()) },
        )
        .await
        .unwrap();
        let manifest: serde_json::Value = serde_json::from_slice(&offer.manifest).unwrap();
        assert!(manifest["platforms"].is_object());
        assert!(offer.report.interactive);
        let asset = &catalog.assets()[target as usize];
        assert_eq!(offer.sha256, asset.sha256());
        assert_eq!(offer.size, asset.size());
        let reload = || load(root, true, key, async { Ok(preview.clone()) });
        assert_eq!(reload().await.err(), Some("busy"));
        let cached = || cached_offer_from(root, target, local, key);
        assert_eq!(cached().unwrap_err(), "busy");
        drop(offer);
        let restored = cached().unwrap().unwrap();
        assert_eq!(restored.report.url.as_deref(), Some(url));
        assert_eq!(restored.sha256, asset.sha256());
        drop(restored);
        assert!(cached_offer_from(root, target, Semver("99.0.0"), key)
            .unwrap()
            .is_none());
        fs::write(root.join("jbots-desktop.json"), b"{}").unwrap();
        assert!(cached().is_err());
        assert!(reload().await.is_ok());
    }

    #[tokio::test]
    async fn bad_catalog_does_not_advance_checkpoint() {
        let root = tempfile::tempdir().unwrap();
        let run = |result| {
            discover(
                root.path(),
                LinuxX64,
                Semver("2.0.0"),
                false,
                "",
                std::future::ready(result),
            )
        };
        assert_eq!(run(Err("network")).await.unwrap_err(), "network");
        assert_eq!(run(Ok("{}".into())).await.unwrap_err(), "catalog");
        assert!(!root.path().join("jbots-preview.json").exists());
    }

    #[tokio::test]
    #[ignore = "requires the live GitHub preview catalog to offer an update for Linux 2.0.1"]
    async fn live_public_catalog_discovers_update_from_2_0_1() {
        struct NetworkLog;
        impl log::Log for NetworkLog {
            fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
                metadata.target().strip_suffix("::network")
                    == module_path!().strip_suffix("::tests")
                    && metadata.level() <= log::Level::Warn
            }

            fn log(&self, record: &log::Record<'_>) {
                if self.enabled(record.metadata()) {
                    eprintln!("{}", record.args());
                }
            }

            fn flush(&self) {}
        }
        // module_path!() inside this test includes ::tests; use the sibling module's target.
        static LOGGER: NetworkLog = NetworkLog;
        log::set_logger(&LOGGER).expect("run this diagnostic test by itself");
        log::set_max_level(log::LevelFilter::Warn);

        let dir = tempfile::tempdir().unwrap();
        let key = include_str!("../../../../../products/jbots/preview.pub").trim();
        let report = discover(dir.path(), LinuxX64, Semver("2.0.1"), true, key, fetch())
            .await
            .expect("public catalog could not be fetched or verified");
        assert_eq!(
            report.status, "manual",
            "no eligible update for Linux 2.0.1"
        );
        assert!(report.version.is_some() && report.url.is_some());
        assert!(dir.path().join("jbots-preview.json").is_file());
        eprintln!("Verified public Linux update: {}", report.version.unwrap());
    }

    #[tokio::test]
    #[ignore = "requires signed successor and repack fixtures from the release scripts"]
    async fn retired_checkpoint_rejects_repack_and_accepts_signed_successor() {
        let historical = include_str!("../../../../../scripts/jbots/release/preview-2.0.17.json");
        let old_key = include_str!("../../../../../products/jbots/preview.pub").trim();
        let issued = 1_798_212_226;
        let old = Catalog::verify(historical.as_bytes(), &[old_key], issued, None).unwrap();
        let state = State {
            seed: [42; 32],
            checkpoint: old.checkpoint().clone(),
            checked_at: issued,
            envelope: historical.to_owned(),
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jbots-preview.json");
        let before = serde_json::to_vec(&state).unwrap();
        fs::write(&path, &before).unwrap();
        let key = std::env::var("JBOTS_TEST_PUBKEY").unwrap();
        let run = |target, local, fixture| {
            let envelope = fs::read_to_string(std::env::var(fixture).unwrap()).unwrap();
            discover(dir.path(), target, local, true, &key, async {
                Ok(envelope)
            })
        };
        assert_eq!(
            run(LinuxX64, Semver("2.0.1"), "JBOTS_TEST_REPACK")
                .await
                .unwrap_err(),
            "rollback"
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        for (target, local) in [
            (LinuxX64, Semver("2.0.1")),
            (AndroidArm64, AndroidBuild(17)),
        ] {
            let report = run(target, local, "JBOTS_TEST_SUCCESSOR").await.unwrap();
            assert_eq!(report.status, "manual");
            assert_eq!(report.version.as_deref(), Some("2.0.2"));
            assert_eq!(report.build, (target == AndroidArm64).then_some(18));
            assert!(report.url.unwrap().contains("/jbots-v2.0.2/"));
        }
        let after: State = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_ne!(after.checkpoint, state.checkpoint);
        assert_eq!(after.seed, state.seed);
    }

    #[tokio::test]
    #[ignore = "requires the signed seven-package Node dry-run fixture"]
    async fn signed_three_platform_discovery() {
        let key = std::env::var("JBOTS_TEST_PUBKEY").unwrap();
        let envelope = fs::read_to_string(std::env::var("JBOTS_TEST_CATALOG").unwrap()).unwrap();
        let catalog = Catalog::verify(envelope.as_bytes(), &[&key], now(), None).unwrap();
        let android = &catalog.assets()[AndroidArm64 as usize];
        let build = android.build();
        let linux = catalog.assets()[LinuxX64 as usize].version().to_string();
        let fnos = catalog.assets()[FnosX64 as usize].version().to_string();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let previous = AndroidBuild(build - 1);
        let first = discover(root, AndroidArm64, previous, true, &key, async {
            Ok(envelope)
        })
        .await
        .unwrap();
        assert_eq!(first.status, "manual");
        assert_eq!(first.build, Some(build));
        assert_eq!(first.version, Some(android.version().to_string()));
        assert!(first.url.unwrap().ends_with(".apk"));
        let path = root.join("jbots-preview.json");
        let before = fs::read(&path).unwrap();
        for (target, local, suffix) in [
            (LinuxX64, Semver(&linux), None),
            (AndroidArm64, AndroidBuild(build), None),
            (FnosX64, Semver(&fnos), None),
            (FnosX64, Semver("1.0.0"), Some(".fpk")),
            (LinuxX64, Semver("1.0.0"), Some(".AppImage")),
        ] {
            let report = discover(root, target, local, false, &key, async {
                panic!("should hit cache")
            })
            .await
            .unwrap();
            if let Some(extension) = suffix {
                let asset = &catalog.assets()[target as usize];
                assert_eq!(report.status, "manual");
                assert_eq!(report.version, Some(asset.version().to_string()));
                assert!(report.url.unwrap().ends_with(extension));
            } else {
                assert_eq!(report.status, "current");
                assert!(report.url.is_none());
            }
        }
        assert_eq!(
            discover(root, LinuxX64, Semver(&linux), true, &key, async {
                Err("network")
            })
            .await
            .unwrap_err(),
            "network"
        );
        assert_eq!(fs::read(path).unwrap(), before);
    }
}
