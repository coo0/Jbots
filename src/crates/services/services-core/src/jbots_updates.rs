//! Local JBots updates. Only the signed catalog supplies download destinations.
mod download;
pub use download::{prepare, Prepared};
use openbitfun_product_domains::jbots_updates::{Catalog, Checkpoint, Decision, Error};
pub use openbitfun_product_domains::jbots_updates::{InstalledVersion, Target};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const SOURCE: &str = "https://raw.githubusercontent.com/coo0/Jbots/jbots-updates/v1/preview.json";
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
    let tls = crate::tls_provider::bundled_tls_client_config(&[b"http/1.1"]);
    let client = reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "network")?;
    let mut response = client.get(SOURCE).send().await.map_err(|_| "network")?;
    if response.status() != reqwest::StatusCode::OK {
        return Err("network");
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "network")? {
        if data.len() + chunk.len() > LIMIT {
            return Err("catalog");
        }
        data.extend_from_slice(&chunk);
    }
    String::from_utf8(data).map_err(|_| "catalog")
}

pub fn configured() -> bool {
    !option_env!("JBOTS_CATALOG_URL")
        .unwrap_or_default()
        .is_empty()
        || !option_env!("JBOTS_CATALOG_PUBKEY")
            .unwrap_or_default()
            .is_empty()
}

pub async fn check(dir: &Path, target: Target, local: InstalledVersion<'_>, force: bool) -> Report {
    if !configured() {
        return Report::disabled();
    }
    let key = option_env!("JBOTS_CATALOG_PUBKEY").unwrap_or_default();
    if option_env!("JBOTS_CATALOG_URL") != Some(SOURCE) || key.is_empty() {
        return Report::failed("configuration");
    }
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

async fn load(
    dir: &Path,
    force: bool,
    key: &str,
    request: impl std::future::Future<Output = Result<String, &'static str>>,
) -> Result<(Catalog, [u8; 32], u64, File), &'static str> {
    fs::create_dir_all(dir).map_err(|_| "storage")?;
    // A separate inode keeps the lock across atomic replacement and process exits.
    let lock = File::options()
        .create(true)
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
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let first = discover(root, AndroidArm64, AndroidBuild(15), true, &key, async {
            Ok(envelope)
        })
        .await
        .unwrap();
        assert_eq!(first.status, "manual");
        assert_eq!(first.build, Some(16));
        assert!(first.url.unwrap().ends_with(".apk"));
        let path = root.join("jbots-preview.json");
        let before = fs::read(&path).unwrap();
        for (target, local, suffix) in [
            (LinuxX64, Semver("2.0.0"), None),
            (AndroidArm64, AndroidBuild(16), None),
            (FnosX64, Semver("2.0.15"), Some(".fpk")),
            (LinuxX64, Semver("1.0.0"), Some(".AppImage")),
        ] {
            let report = discover(root, target, local, false, &key, async {
                panic!("should hit cache")
            })
            .await
            .unwrap();
            if let Some(extension) = suffix {
                assert!(report.url.unwrap().ends_with(extension));
            } else {
                assert_eq!(report.status, "current");
                assert!(report.url.is_none());
            }
        }
        assert_eq!(
            discover(root, LinuxX64, Semver("2.0.0"), true, &key, async {
                Err("network")
            })
            .await
            .unwrap_err(),
            "network"
        );
        assert_eq!(fs::read(path).unwrap(), before);
    }
}
