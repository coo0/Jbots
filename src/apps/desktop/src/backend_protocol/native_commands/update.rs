//! In-app updates of the native (NSH) desktop.
//!
//! The native app keeps OpenBitFun's own update channel instead of NSH's
//! package updater: the same release manifests (`latest-v1.json` on GitHub,
//! mirrored on openbitfun.com), the same minisign release key, the same
//! staged-download semantics (download never installs; `pending.json` is
//! committed last; an unreadable record is kept, never deleted) and the same
//! command and event shapes, so the UI's update menu works unchanged.
//!
//! The native bundle is its own installation format: it reads the manifest's
//! `<os>-<arch>-nsh` platform entry (for example `darwin-aarch64-nsh`), keeps
//! its cache apart from the Tauri build's (`app-updates-nsh`), and only an
//! archive that carries the native runner and UI can replace it. The feed can
//! serve a signed macOS bundle, Windows installer or portable ZIP, and Linux
//! portable tarball under their respective native platform keys.

use crate::jbots::updates::Report as JBotsUpdateReport;
use crate::jbots::{enabled as jbots_build, updates as jbots_updates};
use std::path::PathBuf;
use std::sync::Arc;

use openbitfun_core::service::fleet::FleetDigestProducer;
use openbitfun_product_domains::fleet::{FleetPeerUpdateCheckResponse, FleetPeerUpdatePhase};
use openbitfun_services_core::product_storage::{
    home_override, is_upstream_product, user_root_override,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{arg_or_default, DispatchFuture};
use crate::api::update_api::{
    self, DownloadCancellation, InstallPendingUpdateRequest, PendingUpdateRecord, PROGRESS_EVENT,
    UPDATE,
};
use crate::host::NativeHost;

const WINDOWS_SETUP_KIND: &str = "nsh-setup";

/// `package_kind` of a staged native bundle.
fn package_kind() -> Result<&'static str, String> {
    #[cfg(windows)]
    if crate::update_maintenance::windows_setup_managed()? {
        return Ok(WINDOWS_SETUP_KIND);
    }
    Ok(match std::env::consts::OS {
        "windows" => "nsh-zip",
        "linux" if cfg!(target_env = "ohos") => "hap",
        "linux" if jbots_build() => "jbots-appimage",
        "linux" => "nsh-tar",
        _ => "nsh-app",
    })
}

fn in_place_update_supported() -> bool {
    !jbots_build()
        && is_upstream_product()
        && cfg!(any(
            target_os = "macos",
            windows,
            all(target_os = "linux", not(target_env = "ohos"))
        ))
}

pub(crate) fn start_automatic_updates(host: &Arc<NativeHost>) {
    let enabled = if jbots_build() {
        jbots_updates::configured()
    } else {
        in_place_update_supported() && release_pubkey().is_some()
    };
    if !enabled {
        return;
    }
    let host = Arc::downgrade(host);
    tokio::spawn(async move {
        use std::time::Duration;
        if jbots_build() {
            if let Some(host) = host.upgrade() {
                // Recovery is display-only, including when auto-check is off.
                initialize_jbots_status(&host).await;
            }
        }
        let mut delay = Duration::from_secs(5);
        loop {
            tokio::time::sleep(delay).await;
            let Some(host) = host.upgrade() else { return };
            // Discovery records availability for a shell that attaches after startup.
            delay = match check_automatic_update(&host).await {
                Ok(true) => Duration::from_secs(6 * 60 * 60),
                Ok(false) => Duration::from_secs(60),
                Err(error) => {
                    log::warn!("Automatic desktop update check failed: {error}");
                    Duration::from_secs(30 * 60)
                }
            };
        }
    });
}

async fn check_automatic_update(host: &NativeHost) -> Result<bool, String> {
    let state = host.command_state::<crate::api::app_state::AppState>("automatic update")?;
    let enabled: bool = state
        .config_service
        .get_config(Some("app.auto_update"))
        .await
        .map_err(|error| error.to_string())?;
    if !enabled {
        return Ok(false);
    }
    if jbots_build() {
        let report = jbots_check(host, false).await;
        if report.status == "busy" {
            return Ok(false);
        }
        if report.status == "failed" {
            return Err("JBots update discovery failed".into());
        }
        return Ok(true);
    }
    discover_controller_update().await?;
    let _ = host.emit("update://availability", Value::Null);
    Ok(true)
}

/// The release key the build was signed for. Packaging passes the public key
/// the Tauri build injects into its updater config (`TAURI_UPDATER_PUBKEY`).
fn release_pubkey() -> Option<&'static str> {
    if jbots_build() {
        return None;
    }
    option_env!("OPENBITFUN_NATIVE_UPDATER_PUBKEY")
        .or(option_env!("TAURI_UPDATER_PUBKEY"))
        .map(str::trim)
        .filter(|key| !key.is_empty())
}

fn unavailable_message() -> String {
    if jbots_build() {
        return UNSUPPORTED_IN_PLACE_UPDATE.into();
    }
    NO_RELEASE_KEY.into()
}

const NO_RELEASE_KEY: &str = "In-app updates are not available in this build: it was not packaged with the release signing key. Download the latest version from openbitfun.com";

/// The manifest platform entry of the native bundle on this machine.
fn platform_key() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" if cfg!(target_env = "ohos") => "harmonyos",
        other => other,
    };
    format!("{os}-{}-nsh", std::env::consts::ARCH)
}

/// Manifest URLs in the order they are tried. Development builds may point at
/// a local manifest with `OPENBITFUN_NATIVE_UPDATER_ENDPOINT`.
fn endpoints() -> Vec<String> {
    if jbots_build() {
        return Vec::new();
    }
    if cfg!(any(debug_assertions, feature = "devtools")) {
        if let Ok(endpoint) = std::env::var("OPENBITFUN_NATIVE_UPDATER_ENDPOINT") {
            if !endpoint.trim().is_empty() {
                return vec![endpoint.trim().to_string()];
            }
        }
    }
    vec![
        crate::api::system_api::GITHUB_UPDATER_ENDPOINT.to_string(),
        crate::api::system_api::OPENBITFUN_UPDATER_ENDPOINT.to_string(),
    ]
}

fn current_version() -> Result<semver::Version, String> {
    semver::Version::parse(crate::VERSION).map_err(|error| error.to_string())
}

fn cache_dir(kind: &str) -> Result<PathBuf, String> {
    let cache_name = if kind == WINDOWS_SETUP_KIND {
        "app-updates-nsh-setup"
    } else {
        "app-updates-nsh"
    };
    let has_user_override = user_root_override().is_some();
    let e2e = crate::e2e_storage_guard_enabled();
    if e2e || has_user_override || home_override().is_some() || !is_upstream_product() {
        let paths = openbitfun_core::infrastructure::try_get_path_manager_arc()
            .map_err(|error| error.to_string())?;
        let root = if !e2e && !has_user_override && home_override().is_some() {
            paths.product_home_dir().join("cache")
        } else {
            paths.user_data_dir()
        };
        return Ok(root.join(cache_name));
    }
    dirs::cache_dir()
        .map(|dir| dir.join("com.openbitfun.desktop").join(cache_name))
        .ok_or_else(|| "The cache directory of this user is unavailable".to_string())
}

#[derive(Debug, Clone, Deserialize)]
struct DownloadAsset {
    url: String,
    signature: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    sha256: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ManifestPlatform {
    #[serde(flatten)]
    primary: DownloadAsset,
    #[serde(default)]
    setup: Option<DownloadAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
    #[serde(default)]
    platforms: std::collections::HashMap<String, ManifestPlatform>,
}

/// A newer native release, as the manifest describes it.
#[derive(Debug, Clone)]
struct Release {
    version: semver::Version,
    notes: Option<String>,
    date: Option<String>,
    platform: Option<DownloadAsset>,
}

/// Reads `manifest` for `platform`: `None` when it is not newer than
/// `current`.
fn release_from_manifest(
    manifest: Manifest,
    current: &semver::Version,
    platform: &str,
    kind: &str,
) -> Result<Option<Release>, String> {
    let version = semver::Version::parse(manifest.version.trim_start_matches('v'))
        .map_err(|error| format!("The update manifest has an invalid version: {error}"))?;
    if version <= *current {
        return Ok(None);
    }
    Ok(Some(Release {
        version,
        notes: manifest.notes,
        date: manifest.pub_date,
        platform: manifest.platforms.get(platform).and_then(|entry| {
            if kind == WINDOWS_SETUP_KIND {
                entry.setup.clone()
            } else if kind == "nsh-zip"
                && entry
                    .setup
                    .as_ref()
                    .is_some_and(|setup| setup.url == entry.primary.url)
            {
                None
            } else {
                Some(entry.primary.clone())
            }
        }),
    }))
}

fn http_client() -> Result<reqwest::Client, String> {
    crate::ensure_rustls_crypto_provider();
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(20))
        .read_timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|error| error.to_string())
}

/// Asks the endpoints in order; like Tauri's updater, only an unreachable
/// endpoint or an HTTP error falls through to the next one.
async fn latest_release(client: &reqwest::Client, kind: &str) -> Result<Option<Release>, String> {
    let current = current_version()?;
    let platform = platform_key();
    let mut last_error = String::from("no update endpoint is configured");
    for endpoint in endpoints() {
        let response = match client
            .get(&endpoint)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
        {
            Ok(response) => response,
            Err(error) => {
                log::warn!(
                    "Native updater endpoint unavailable: endpoint={}, error={}",
                    endpoint,
                    error
                );
                last_error = error.to_string();
                continue;
            }
        };
        let manifest: Manifest = response
            .json()
            .await
            .map_err(|error| format!("The update manifest could not be read: {error}"))?;
        return release_from_manifest(manifest, &current, &platform, kind);
    }
    Err(format!("Could not reach the update service: {last_error}"))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckResponse {
    update_available: bool,
    current_version: String,
    latest_version: Option<String>,
    release_notes: Option<String>,
    release_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    jbots_update: Option<JBotsUpdateReport>,
    #[serde(skip)]
    package_unavailable: bool,
}

fn check_response(release: Option<&Release>) -> CheckResponse {
    match release {
        Some(release) if release.platform.is_some() => CheckResponse {
            update_available: true,
            current_version: crate::VERSION.to_string(),
            latest_version: Some(release.version.to_string()),
            release_notes: release.notes.clone(),
            release_date: release.date.clone(),
            jbots_update: None,
            package_unavailable: false,
        },
        _ => CheckResponse {
            update_available: false,
            current_version: crate::VERSION.to_string(),
            latest_version: None,
            release_notes: None,
            release_date: None,
            jbots_update: None,
            package_unavailable: release.is_some(),
        },
    }
}

fn jbots_check_response(report: JBotsUpdateReport) -> Result<Value, String> {
    // Legacy clients must never treat a manual offer as an in-app update.
    let mut value =
        serde_json::to_value(check_response(None)).map_err(|error| error.to_string())?;
    value["jbotsUpdate"] = jbots_report_json(report);
    Ok(value)
}

static AVAILABLE_UPDATE: std::sync::Mutex<Option<CheckResponse>> = std::sync::Mutex::new(None);
static CONTROLLER_CHECKED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(crate) fn refresh_peers_after_local_check(host: &Arc<openbitfun_obp::fleet::host::FleetHost>) {
    if !jbots_build() && CONTROLLER_CHECKED.load(std::sync::atomic::Ordering::Relaxed) {
        host.refresh_peer_updates();
    }
}

async fn discover_controller_update() -> Result<CheckResponse, String> {
    let response = discover_update().await?;
    CONTROLLER_CHECKED.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(host) = crate::fleet::current() {
        host.refresh_peer_updates();
    }
    Ok(response)
}

pub(crate) async fn check_peer_update(
    host: &NativeHost,
) -> Result<FleetPeerUpdateCheckResponse, String> {
    if !in_place_update_supported() {
        return Err(UNSUPPORTED_IN_PLACE_UPDATE.to_string());
    }
    if release_pubkey().is_none() {
        return Err(unavailable_message());
    }
    let response = discover_update().await?;
    let _ = host.emit("update://availability", Value::Null);
    if response.package_unavailable {
        return Err("The newer release has no in-app update package for this installation".into());
    }
    Ok(FleetPeerUpdateCheckResponse {
        current_version: response.current_version,
        latest_version: response.latest_version,
    })
}

pub(crate) async fn publish_peer_update(digest: &FleetDigestProducer) {
    if jbots_build() {
        return;
    }
    let version = AVAILABLE_UPDATE
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
        .and_then(|availability| availability.latest_version.clone());
    digest.offer_peer_update(version).await;
}

async fn discover_update() -> Result<CheckResponse, String> {
    if jbots_build() || !is_upstream_product() {
        return Err("No in-app update channel is configured for this product".into());
    }
    static CHECK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _check = CHECK.lock().await;
    let release = latest_release(&http_client()?, package_kind()?).await?;
    if let Some(release) = release
        .as_ref()
        .filter(|release| release.platform.is_none())
    {
        log::info!(
            "A newer release has no native desktop package yet: version={}, platform={}",
            release.version,
            platform_key()
        );
    }
    let response = check_response(release.as_ref());
    *AVAILABLE_UPDATE
        .lock()
        .unwrap_or_else(|error| error.into_inner()) =
        response.update_available.then(|| response.clone());
    if let Some(digest) = crate::fleet::account_digest() {
        digest
            .offer_peer_update(response.latest_version.clone())
            .await;
    }
    Ok(response)
}

pub(crate) async fn start_peer_update(
    host: &Arc<NativeHost>,
    digest: Arc<FleetDigestProducer>,
    version: String,
) -> Result<(), String> {
    if !in_place_update_supported() || release_pubkey().is_none() {
        return Err(UNSUPPORTED_IN_PLACE_UPDATE.to_string());
    }
    if !host.shell().offers(update_shell_operation()) {
        return Err("The attached desktop shell cannot restart for an update".into());
    }
    digest.begin_peer_update(&version).await?;
    let host = Arc::clone(host);
    tokio::spawn(async move {
        if let Err(error) = apply_peer_update(&host, &digest, &version).await {
            log::warn!("Desktop peer update to {version} failed: {error}");
            digest
                .peer_update_phase(&version, FleetPeerUpdatePhase::Failed)
                .await;
        }
    });
    Ok(())
}

async fn apply_peer_update(
    host: &NativeHost,
    digest: &FleetDigestProducer,
    version: &str,
) -> Result<(), String> {
    let transfer = download(
        host,
        update_api::DownloadUpdateRequest {
            expected_version: Some(version.to_string()),
            ..Default::default()
        },
    );
    tokio::pin!(transfer);
    let mut progress = tokio::time::interval(std::time::Duration::from_secs(1));
    let pending = loop {
        tokio::select! {
            result = &mut transfer => break result?,
            _ = progress.tick() => {
                let activity = download_progress().clone();
                let percent = activity.filter(|activity| activity.version == version)
                    .and_then(|activity| activity.total.filter(|total| *total > 0)
                        .map(|total| (activity.downloaded.saturating_mul(100) / total).min(100) as u8));
                digest.peer_update_phase(version, FleetPeerUpdatePhase::Downloading { percent }).await;
            }
        }
    };
    if pending.version != version {
        return Err("The downloaded desktop version changed during the update".into());
    }
    digest
        .peer_update_phase(
            version,
            FleetPeerUpdatePhase::restarting_at(openbitfun_obp::now_ms()),
        )
        .await;
    // Give the fleet a chance to read the new state before the shell exits.
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    install(host, pending.version).await
}

fn available_after(
    available: Option<CheckResponse>,
    pending: Option<&str>,
) -> Option<CheckResponse> {
    let available = available?;
    let latest = semver::Version::parse(available.latest_version.as_deref()?).ok()?;
    if pending
        .and_then(|version| semver::Version::parse(version).ok())
        .is_some_and(|version| version >= latest)
    {
        return None;
    }
    Some(available)
}

pub(in crate::backend_protocol) fn check_for_updates(
    host: &Arc<NativeHost>,
    args: Value,
) -> DispatchFuture<'_> {
    let _ = args;
    Box::pin(async move {
        if jbots_build() {
            return jbots_check_response(jbots_check(host, true).await);
        }
        if release_pubkey().is_none() {
            return Err(unavailable_message());
        }
        serde_json::to_value(discover_controller_update().await?).map_err(|error| error.to_string())
    })
}

#[derive(Clone, Default)]
struct JbotsStatus {
    report: Option<JBotsUpdateReport>,
    pending: Option<update_api::PendingUpdateResponse>,
    download: Option<DownloadProgress>,
}

static JBOTS_STATUS: std::sync::Mutex<JbotsStatus> = std::sync::Mutex::new(JbotsStatus {
    report: None,
    pending: None,
    download: None,
});

fn jbots_status() -> std::sync::MutexGuard<'static, JbotsStatus> {
    JBOTS_STATUS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

fn jbots_install_supported(host: &NativeHost) -> bool {
    !cfg!(target_env = "ohos")
        && crate::update_maintenance::jbots::supported()
        && host.shell().offers(update_shell_operation())
}

fn jbots_display_report(mut report: JBotsUpdateReport, supported: bool) -> JBotsUpdateReport {
    if !supported && report.interactive && matches!(report.status, "manual" | "ready") {
        report.status = "manual";
        report.interactive = false;
        report.error = Some("manual");
    }
    report
}

fn jbots_status_response(include_download: bool, supported: bool) -> Value {
    let mut status = jbots_status().clone();
    if !jbots_updates::configured() {
        status.report = Some(JBotsUpdateReport::disabled());
    }
    if !include_download {
        // Legacy callers never get a JBots offer they could try to install.
        return Value::Null;
    }
    jbots_snapshot(status, supported)
}

fn jbots_snapshot(status: JbotsStatus, supported: bool) -> Value {
    let report = status
        .report
        .map(|report| jbots_report_json(jbots_display_report(report, supported)));
    let pending = if status.download.is_some() {
        None
    } else {
        status.pending
    };
    json!({"jbotsUpdate": report, "pending": pending, "download": status.download, "available": null})
}

fn local_jbots_status() -> Result<JbotsStatus, &'static str> {
    let Some(offer) = jbots_updates::cached_native_offer()? else {
        return Ok(JbotsStatus::default());
    };
    let kind = package_kind().map_err(|_| "installed")?;
    let version = offer.report.version.as_deref().ok_or("changed")?;
    let asset = jbots_asset(
        &offer.manifest,
        version,
        offer.report.url.as_deref().ok_or("changed")?,
        &offer.sha256,
        offer.size,
        &platform_key(),
        kind,
    )?;
    let dir = cache_dir(kind).map_err(|_| "storage")?;
    let result = verified_jbots_record(&dir, kind, version, &asset).and_then(|record| {
        record
            .map(|record| jbots_pending_response(&dir, record))
            .transpose()
    });
    let mut report = offer.report;
    let pending = match result {
        Ok(pending) => {
            if pending.is_some() {
                report.status = "ready";
            }
            pending
        }
        Err(code) => {
            report.error = Some(code);
            None
        }
    };
    Ok(JbotsStatus {
        report: Some(report),
        pending,
        download: None,
    })
}

async fn recover_jbots_status() -> JbotsStatus {
    match tokio::task::spawn_blocking(local_jbots_status).await {
        Ok(Ok(status)) => status,
        Ok(Err("time" | "busy")) => JbotsStatus::default(),
        result => {
            let code = match result {
                Ok(Err(code)) => code,
                _ => "storage",
            };
            JbotsStatus {
                report: Some(JBotsUpdateReport::failed(code)),
                ..Default::default()
            }
        }
    }
}

fn jbots_checked_status(mut report: JBotsUpdateReport, recovered: JbotsStatus) -> JbotsStatus {
    let mut pending = None;
    if report.status == "manual" && report.interactive {
        if let Some(cached) = recovered.report {
            if cached.url == report.url && cached.version == report.version {
                report.error = cached.error;
                pending = recovered.pending;
            }
        }
    }
    if pending.is_some() {
        report.status = "ready";
    }
    JbotsStatus {
        report: Some(report),
        pending,
        download: None,
    }
}

async fn jbots_check(host: &NativeHost, manual: bool) -> JBotsUpdateReport {
    let Ok(_operation) = UPDATE.get_or_init(Default::default).try_lock() else {
        return JBotsUpdateReport {
            status: "busy",
            ..Default::default()
        };
    };
    let report = jbots_updates::check().await;
    if report.status == "busy" {
        return report;
    }
    // Discovery failures never revoke a verified offer. Both download and
    // install still require fresh authorization; keep the retry schedule.
    if report.error == Some("network")
        && jbots_status()
            .report
            .as_ref()
            .is_some_and(|r| matches!(r.status, "manual" | "ready"))
    {
        return report;
    }
    let offline_fallback = !manual && report.error == Some("network");
    let recovered = if (report.status == "manual" && report.interactive) || offline_fallback {
        recover_jbots_status().await
    } else {
        JbotsStatus::default()
    };
    let status = if offline_fallback
        && recovered
            .report
            .as_ref()
            .is_some_and(|report| report.status != "failed")
    {
        recovered
    } else {
        jbots_checked_status(report.clone(), recovered)
    };
    let displayed = status.report.clone().unwrap_or_else(|| report.clone());
    *jbots_status() = status;
    if !manual {
        // Publish only after committing the snapshot, while still owning UPDATE.
        let _ = host.emit("update://availability", Value::Null);
    }
    if offline_fallback {
        // Keep the network retry schedule even when the offline report is usable.
        return report;
    }
    jbots_display_report(displayed, jbots_install_supported(host))
}

async fn initialize_jbots_status(host: &NativeHost) {
    if !jbots_updates::configured() || jbots_status().report.is_some() {
        return;
    }
    let Ok(_operation) = UPDATE.get_or_init(Default::default).try_lock() else {
        return;
    };
    if jbots_status().report.is_none() {
        let recovered = recover_jbots_status().await;
        if recovered.report.is_some() {
            *jbots_status() = recovered;
            let _ = host.emit("update://availability", Value::Null);
        }
    }
}

pub(in crate::backend_protocol) fn get_pending_update(
    host: &Arc<NativeHost>,
    args: Value,
) -> DispatchFuture<'_> {
    Box::pin(async move {
        #[derive(Default, Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct StatusRequest {
            #[serde(default)]
            include_download: bool,
        }
        let request: StatusRequest = arg_or_default(&args, "request", "get_pending_update")?;
        if jbots_build() {
            if request.include_download {
                initialize_jbots_status(host).await;
            }
            return Ok(jbots_status_response(
                request.include_download,
                jbots_install_supported(host),
            ));
        }
        if request.include_download {
            let active = download_progress().clone();
            if active.is_some() {
                return Ok(json!({ "pending": null, "download": active }));
            }
        }
        let kind = package_kind()?;
        let dir = cache_dir(kind)?;
        let current = current_version()?;
        let pending = tokio::task::spawn_blocking(move || {
            update_api::read_record_for_kind(&dir, &current, &update_api::platform(), kind)?
                .map(|record| update_api::pending_response(&dir, record))
                .transpose()
        })
        .await
        .map_err(|error| error.to_string())??;
        if request.include_download {
            let available = AVAILABLE_UPDATE
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
            let available = available_after(
                available,
                pending.as_ref().map(|record| record.version.as_str()),
            );
            Ok(json!({ "pending": pending, "download": null, "available": available }))
        } else {
            serde_json::to_value(pending).map_err(|error| error.to_string())
        }
    })
}

const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
const PROGRESS_EMIT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);
const UNSUPPORTED_IN_PLACE_UPDATE: &str = "This installation does not support in-place updates; download the new version from GitHub Releases";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadProgress {
    version: String,
    phase: DownloadPhase,
    downloaded: u64,
    total: Option<u64>,
    fraction: Option<f64>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
enum DownloadPhase {
    Downloading,
    Retrying,
    Verifying,
}

fn download_progress() -> std::sync::MutexGuard<'static, Option<DownloadProgress>> {
    static PROGRESS: std::sync::Mutex<Option<DownloadProgress>> = std::sync::Mutex::new(None);
    PROGRESS.lock().unwrap_or_else(|error| error.into_inner())
}

struct DownloadActivity<'a> {
    host: &'a NativeHost,
    version: String,
    jbots: bool,
}

impl DownloadActivity<'_> {
    fn report(&self, phase: DownloadPhase, downloaded: u64, total: Option<u64>) {
        let progress = DownloadProgress {
            version: self.version.clone(),
            phase,
            downloaded,
            total,
            fraction: total
                .filter(|total| *total > 0)
                .map(|total| downloaded.min(total) as f64 / total as f64),
        };
        if self.jbots {
            jbots_status().download = Some(progress.clone());
        } else {
            *download_progress() = Some(progress.clone());
        }
        let _ = self.host.emit(PROGRESS_EVENT, progress);
    }
}

impl Drop for DownloadActivity<'_> {
    fn drop(&mut self) {
        if self.jbots {
            jbots_status().download = None;
        } else {
            *download_progress() = None;
        }
    }
}

async fn download(
    host: &NativeHost,
    request: update_api::DownloadUpdateRequest,
) -> Result<update_api::PendingUpdateResponse, String> {
    let current = current_version()?;
    if !in_place_update_supported() {
        return Err(UNSUPPORTED_IN_PLACE_UPDATE.to_string());
    }
    let pubkey = release_pubkey().ok_or_else(unavailable_message)?;
    let _operation = UPDATE.get_or_init(Default::default).lock().await;
    let kind = package_kind()?;
    let dir = cache_dir(kind)?;
    // A second request may have waited for the first download to finish.
    // Reuse the staged version even if the feed advances or goes offline.
    let expected = request
        .expected_version
        .as_deref()
        .and_then(|value| semver::Version::parse(value).ok());
    let cached = tokio::task::spawn_blocking({
        let dir = dir.clone();
        move || {
            let record =
                update_api::read_record_for_kind(&dir, &current, &update_api::platform(), kind)?;
            if let Some(record) = &record {
                update_api::verify_package_file(&dir.join(record.package_name()?), record, pubkey)?;
            }
            Ok::<_, String>(record)
        }
    })
    .await
    .map_err(|error| error.to_string())?;
    // A requested download replaces an unreadable record only after verification.
    let cached = cached.ok().flatten();
    if let (Some(record), Some(expected)) = (&cached, &expected) {
        if staged_version_satisfies(record, expected) {
            return Ok(record.response());
        }
    }
    let release = latest_release(&http_client()?, kind)
        .await?
        .ok_or_else(|| "No update available".to_string())?;
    request.validate_version(&release.version)?;
    let version = release.version.to_string();
    if let Some(record) = cached {
        if staged_version_satisfies(&record, &release.version) {
            return Ok(record.response());
        }
    }
    let platform = release.platform.ok_or_else(|| {
        format!("Version {version} has no package for this installation format yet")
    })?;
    let activity = DownloadActivity {
        host,
        version,
        jbots: false,
    };
    let cancellation = DownloadCancellation::start()?;
    activity.report(DownloadPhase::Downloading, 0, None);
    let result = stage_download(&activity, platform, dir, pubkey, kind, cancellation).await;
    let version = activity.version.clone();
    drop(activity);
    match &result {
        Ok(pending) => {
            let _ = host.emit("openbitfun-update-ready", pending);
        }
        Err(error) => {
            let _ = host.emit(
                "openbitfun-update-failed",
                json!({ "version": version, "error": error }),
            );
        }
    }
    result
}

fn staged_version_satisfies(record: &PendingUpdateRecord, expected: &semver::Version) -> bool {
    semver::Version::parse(&record.version).is_ok_and(|pending| pending >= *expected)
}

async fn stage_download(
    activity: &DownloadActivity<'_>,
    platform: DownloadAsset,
    dir: PathBuf,
    pubkey: &str,
    kind: &'static str,
    (cancellation, cancel_rx): (DownloadCancellation, tokio::sync::oneshot::Receiver<()>),
) -> Result<update_api::PendingUpdateResponse, String> {
    let transfer_dir = dir.clone();
    let transfer = async {
        use futures::StreamExt;
        use tokio::io::AsyncWriteExt;

        let response = if jbots_build() {
            openbitfun_services_core::jbots_updates::native_response(&platform.url, || {
                activity.report(DownloadPhase::Retrying, 0, None)
            })
            .await
            .map_err(str::to_owned)?
        } else {
            http_client()?
                .get(&platform.url)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|error| format!("The update download failed: {error}"))?
        };
        let mut total = response.content_length();
        if jbots_build() {
            if total.is_some() && total != platform.size {
                return Err("package".into());
            }
            total = platform.size;
        }
        if let Some(len) = total {
            if len > MAX_ARCHIVE_BYTES {
                return Err(format!(
                    "Update archive exceeds maximum size limit ({} MiB)",
                    MAX_ARCHIVE_BYTES / (1024 * 1024)
                ));
            }
        }
        activity.report(DownloadPhase::Downloading, 0, total);
        // Stream directly to a temporary file inside the update cache directory
        // so large archives never sit in RAM.
        let temp_file = tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&transfer_dir).map_err(|e| e.to_string())?;
            tempfile::NamedTempFile::new_in(&transfer_dir).map_err(|e| e.to_string())
        })
        .await
        .map_err(|error| error.to_string())??;
        let async_file = temp_file
            .as_file()
            .try_clone()
            .map_err(|error| format!("Failed to prepare update temp file: {error}"))?;
        let mut writer =
            tokio::io::BufWriter::with_capacity(64 * 1024, tokio::fs::File::from_std(async_file));
        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;
        let mut last_emit = std::time::Instant::now()
            .checked_sub(PROGRESS_EMIT_INTERVAL)
            .unwrap_or_else(std::time::Instant::now);
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| format!("The update download failed: {error}"))?;
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > MAX_ARCHIVE_BYTES || (jbots_build() && Some(downloaded) > total) {
                return Err(format!(
                    "Update archive exceeds maximum size limit ({} MiB)",
                    MAX_ARCHIVE_BYTES / (1024 * 1024)
                ));
            }
            hasher.update(&chunk);
            writer
                .write_all(&chunk)
                .await
                .map_err(|error| format!("Failed to write update archive: {error}"))?;
            if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                last_emit = std::time::Instant::now();
                activity.report(DownloadPhase::Downloading, downloaded, total);
            }
        }
        writer
            .flush()
            .await
            .map_err(|error| format!("Failed to flush update archive: {error}"))?;
        drop(writer);
        activity.report(DownloadPhase::Verifying, downloaded, total);
        let sha256 = format!("{:x}", hasher.finalize());
        if jbots_build() && (Some(downloaded) != total || platform.sha256.as_ref() != Some(&sha256))
        {
            return Err("package".into());
        }
        Ok::<_, String>((temp_file, sha256))
    };
    let (temp_file, sha256) = tokio::select! {
        biased;
        _ = cancel_rx => return Err("Update download canceled".into()),
        result = transfer => result?,
    };
    // Finalization cannot be canceled midway through committing pending.json.
    cancellation
        .finish()
        .map_err(|_| "Update download canceled")?;
    let record = PendingUpdateRecord {
        version: activity.version.clone(),
        platform: update_api::platform(),
        signature: platform.signature,
        sha256,
        package_kind: Some(kind.to_string()),
    };
    let pubkey = pubkey.to_string();
    let jbots = activity.jbots;
    tokio::task::spawn_blocking(move || {
        // Verify before anything is committed: a bad signature leaves no record.
        update_api::verify_package_file(temp_file.path(), &record, &pubkey)?;
        #[cfg(target_os = "macos")]
        validate_native_archive_reader(std::io::BufReader::new(
            temp_file.reopen().map_err(|error| error.to_string())?,
        ))?;
        #[cfg(windows)]
        if kind == WINDOWS_SETUP_KIND {
            crate::update_maintenance::validate_windows_setup(temp_file.path())?;
        } else {
            crate::update_maintenance::validate_portable_update(temp_file.path())?;
        }
        #[cfg(target_os = "linux")]
        if kind != "jbots-appimage" {
            crate::update_maintenance::validate_portable_update(temp_file.path())?;
        }
        update_api::commit_package_file(&dir, &record, temp_file)?;
        if jbots {
            jbots_pending_response(&dir, record).map_err(str::to_owned)
        } else {
            Ok(record.response())
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The archive must hold exactly one application bundle with the native
/// runner in it, so a Tauri package can never be staged for this install.
#[cfg(test)]
fn validate_native_archive(bytes: &[u8]) -> Result<(), String> {
    validate_native_archive_reader(bytes)
}

#[cfg(any(target_os = "macos", test))]
fn validate_native_archive_reader<R: std::io::Read>(reader: R) -> Result<(), String> {
    let runner = std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "openbitfun-nsh".to_string());
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(reader));
    let mut bundles = std::collections::HashSet::new();
    let mut has_runner = false;
    let mut has_ui_bundle = false;
    for entry in archive.entries().map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry
            .path()
            .map_err(|error| error.to_string())?
            .into_owned();
        let parts: Vec<String> = path
            .components()
            .filter_map(|part| match part {
                std::path::Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
                std::path::Component::CurDir => None,
                _ => Some(String::from("..")),
            })
            .collect();
        if parts.iter().any(|part| part == "..") {
            return Err("The update archive has an invalid path".to_string());
        }
        if let Some(bundle) = parts.first().filter(|part| part.ends_with(".app")) {
            bundles.insert(bundle.clone());
            if parts.len() == 4
                && parts[1] == "Contents"
                && parts[2] == "MacOS"
                && parts[3] == runner
            {
                has_runner = true;
            }
            // The NSH UI bundle tells a native bundle from a Tauri one, whose
            // executable may carry the same name.
            if parts.len() == 5
                && parts[1] == "Contents"
                && parts[2] == "Resources"
                && parts[3] == "nsh"
                && parts[4] == "bundle.nshc"
            {
                has_ui_bundle = true;
            }
        }
    }
    if bundles.len() != 1 {
        return Err("The update archive must contain one application bundle".to_string());
    }
    if !has_runner || !has_ui_bundle {
        return Err(format!(
            "The update archive is not a native desktop bundle (it needs Contents/MacOS/{runner} and Contents/Resources/nsh/bundle.nshc)"
        ));
    }
    Ok(())
}

fn jbots_confirmation(report: Option<&JBotsUpdateReport>, url: &str, install: bool) -> bool {
    report.is_some_and(|offer| {
        !url.is_empty()
            && offer.url.as_deref() == Some(url)
            && offer.version.is_some()
            && if install {
                offer.status == "ready" && offer.interactive
            } else {
                offer.status == "manual"
            }
    })
}

// The seven-package catalog owns rollout and consent. Only its exact release
// may supply a native package; macOS uses the companion archive, not the DMG.
fn jbots_asset(
    bytes: &[u8],
    version: &str,
    url: &str,
    digest: &str,
    size: u64,
    platform: &str,
    kind: &str,
) -> Result<DownloadAsset, &'static str> {
    let manifest: Manifest = serde_json::from_slice(bytes).map_err(|_| "catalog")?;
    if manifest.version != version {
        return Err("changed");
    }
    let asset = release_from_manifest(
        manifest,
        &current_version().map_err(|_| "installed")?,
        platform,
        kind,
    )
    .map_err(|_| "catalog")?
    .and_then(|release| release.platform)
    .ok_or("changed")?;
    if !matches!(asset.size, Some(1..=MAX_ARCHIVE_BYTES))
        || !asset
            .sha256
            .as_ref()
            .is_some_and(|sha| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
        || asset.signature.is_empty()
    {
        return Err("catalog");
    }
    if platform.starts_with("darwin-") {
        let prefix = url.strip_suffix(".dmg").ok_or("changed")?;
        if asset.url != format!("{prefix}.app.tar.gz") {
            return Err("changed");
        }
    } else if asset.url != url
        || asset.sha256.as_deref() != Some(digest)
        || asset.size != Some(size)
    {
        return Err("changed");
    }
    Ok(asset)
}

fn jbots_package_key() -> Result<String, &'static str> {
    use base64::Engine;
    let key = option_env!("JBOTS_CATALOG_PUBKEY")
        .filter(|key| !key.is_empty())
        .ok_or("configuration")?;
    Ok(base64::engine::general_purpose::STANDARD
        .encode(format!("untrusted comment: JBots\n{key}\n")))
}

fn matches_jbots_record(
    record: &PendingUpdateRecord,
    kind: &str,
    version: &str,
    digest: &str,
    signature: &str,
) -> bool {
    record.package_kind.as_deref() == Some(kind)
        && record.version == version
        && record.sha256 == digest
        && record.signature == signature
}

fn verified_jbots_record(
    dir: &std::path::Path,
    kind: &str,
    version: &str,
    asset: &DownloadAsset,
) -> Result<Option<PendingUpdateRecord>, &'static str> {
    let digest = asset.sha256.as_deref().ok_or("catalog")?;
    let size = asset.size.ok_or("catalog")?;
    let current = current_version().map_err(|_| "installed")?;
    let Some(record) =
        update_api::read_record_for_kind(dir, &current, &update_api::platform(), kind)
            .map_err(|_| "storage")?
    else {
        return Ok(None);
    };
    if !matches_jbots_record(&record, kind, version, digest, &asset.signature) {
        return Ok(None);
    }
    let path = dir.join(record.package_name().map_err(|_| "package")?);
    let meta = path.symlink_metadata().map_err(|_| "storage")?;
    if !meta.is_file() || meta.len() != size || size > MAX_ARCHIVE_BYTES {
        return Err("package");
    }
    update_api::verify_package_file(&path, &record, &jbots_package_key()?)
        .map_err(|_| "package")?;
    Ok(Some(record))
}

fn jbots_pending_response(
    dir: &std::path::Path,
    record: PendingUpdateRecord,
) -> Result<update_api::PendingUpdateResponse, &'static str> {
    update_api::pending_response(dir, record).map_err(|error| {
        log::warn!("JBots pending installation receipt unavailable: {error}");
        "storage"
    })
}

async fn jbots_native_transfer(
    activity: &DownloadActivity<'_>,
    url: &str,
    install: bool,
) -> Result<(JBotsUpdateReport, Option<update_api::PendingUpdateResponse>), &'static str> {
    use crate::update_maintenance::jbots as maintenance;
    let host = activity.host;
    // Reuse package bytes, never authorization. Installation always uses a fresh
    // dual-catalog offer and verifies the cached file against its exact asset.
    let mut cancellation = (!install).then(DownloadCancellation::start).transpose()?;
    let mut offer = if let Some((_, cancel_rx)) = &mut cancellation {
        activity.report(DownloadPhase::Downloading, 0, None);
        tokio::select! {
            biased;
            _ = cancel_rx => Err("cancelled"),
            result = jbots_updates::native_offer(url, || activity.report(DownloadPhase::Retrying, 0, None)) => result,
        }
    } else {
        jbots_updates::native_offer(url, || {}).await
    }
    .map_err(|code| if code == "manual" { "changed" } else { code })?;
    let version = activity.version.as_str();
    if offer.report.version.as_deref() != Some(version) {
        return Err("changed");
    }
    let kind = package_kind().map_err(|_| "installed")?;
    let asset = jbots_asset(
        &offer.manifest,
        version,
        url,
        &offer.sha256,
        offer.size,
        &platform_key(),
        kind,
    )?;
    let dir = cache_dir(kind).map_err(|_| "storage")?;
    let cached = tokio::task::spawn_blocking({
        let dir = dir.clone();
        let version = version.to_owned();
        let asset = asset.clone();
        move || {
            let record = verified_jbots_record(&dir, kind, &version, &asset)?;
            Ok::<_, &'static str>(record.map(|record| {
                let path = dir.join(record.package_name().map_err(|_| "package")?);
                jbots_pending_response(&dir, record).map(|response| (path, response))
            }))
        }
    })
    .await
    .map_err(|_| "storage")?;
    if !jbots_install_supported(host) {
        return Err("manual");
    }
    // Keep UPDATE held until the blocking cache reader has actually stopped.
    let pending = if let Some(cancellation) = cancellation {
        let response = if let Ok(Some(entry)) = cached {
            let (guard, _) = cancellation;
            guard.finish()?;
            entry?.1
        } else {
            activity.report(DownloadPhase::Downloading, 0, None);
            let result = stage_download(
                activity,
                asset,
                dir,
                &jbots_package_key()?,
                kind,
                cancellation,
            )
            .await;
            result.map_err(|error| match error.as_str() {
                "Update download canceled" => "cancelled",
                "network" => "network",
                "storage" => "storage",
                _ if error.starts_with("The update download failed") => "network",
                _ => "package",
            })?
        };
        offer.report.status = "ready";
        Some(response)
    } else {
        let (path, pending) = cached?.ok_or("changed")??;
        if pending.reboot_required == Some(true) {
            return Err("rebootRequired");
        }
        jbots_updates::ensure_idle(host).await?;
        let operation = update_shell_operation();
        if !host.shell().offers(operation) {
            return Err("shell");
        }
        maintenance::install(&path, version, asset.sha256.as_deref().ok_or("catalog")?)
            .await
            .map_err(|error| {
                log::warn!("JBots installation failed: {error}");
                "install"
            })?;
        if host
            .shell_request(
                operation,
                Value::Null,
                crate::host::shell::SHELL_REQUEST_TIMEOUT,
            )
            .await
            .is_err()
        {
            if let Err(error) = maintenance::cancel_handoff() {
                log::warn!("Could not cancel JBots installation handoff: {error}");
            }
            return Err("restart");
        }
        offer.report.status = "submitted";
        None
    };
    Ok((offer.report, pending))
}

async fn jbots_transfer(
    activity: &DownloadActivity<'_>,
    url: &str,
    install: bool,
    offer: JBotsUpdateReport,
) -> Result<(JBotsUpdateReport, Option<update_api::PendingUpdateResponse>), &'static str> {
    if offer.interactive {
        return jbots_native_transfer(activity, url, install).await;
    }
    // Historical signed manual offers never authorize an installation.
    let mut package = {
        let (cancellation, cancel_rx) = DownloadCancellation::start()?;
        activity.report(DownloadPhase::Downloading, 0, None);
        let progress = |downloaded, total| {
            let phase = if downloaded == total {
                DownloadPhase::Verifying
            } else {
                DownloadPhase::Downloading
            };
            activity.report(phase, downloaded, Some(total));
        };
        tokio::select! {
            biased;
            _ = cancel_rx => Err("cancelled"),
            result = jbots_updates::prepare(url, false, progress, || cancellation.finish()) => result,
        }?
    };
    if package.interactive {
        return Err("changed");
    }
    let path = package.path.clone();
    tokio::task::spawn_blocking(move || {
        crate::api::commands::reveal_local_path_in_explorer(&path, &path.to_string_lossy())
    })
    .await
    .map_err(|_| "reveal")?
    .map_err(|_| "reveal")?;
    package.report.status = "saved";
    Ok((package.report, None))
}

fn jbots_report_json(report: JBotsUpdateReport) -> Value {
    let manual = report.status == "manual" && !report.interactive;
    let mut value = json!(report);
    if manual {
        value["interactive"] = json!(false);
    }
    value
}

fn jbots_reboot_required(status: &JbotsStatus, offer: &JBotsUpdateReport) -> bool {
    status.pending.as_ref().is_some_and(|pending| {
        pending.reboot_required == Some(true)
            && offer.version.as_deref() == Some(pending.version.as_str())
    })
}

async fn jbots_action(host: &NativeHost, args: &Value, install: bool) -> Result<Value, String> {
    let command = if install {
        "install_pending_update"
    } else {
        "download_update"
    };
    let url = args["request"]["jbotsUrl"]
        .as_str()
        .ok_or_else(|| UNSUPPORTED_IN_PLACE_UPDATE.to_string())?;
    if !crate::backend_protocol::ffi::local_shell_command(command) || !host.shell().attached() {
        return Err("JBots updates require the local desktop shell".into());
    }
    let reply = |report| Ok(json!({"jbotsUpdate": jbots_report_json(report)}));
    if !jbots_updates::configured() {
        return reply(JBotsUpdateReport::disabled());
    }
    let Ok(_operation) = UPDATE.get_or_init(Default::default).try_lock() else {
        return reply(JBotsUpdateReport::failed("busy"));
    };
    let status = jbots_status().clone();
    let Some(offer) = status
        .report
        .as_ref()
        .filter(|offer| offer.url.as_deref() == Some(url))
    else {
        return reply(JBotsUpdateReport::failed("changed"));
    };
    // Do not go online or start another download/handoff after an installer
    // reported a pending system reboot. Install also re-reads the receipt.
    if jbots_reboot_required(&status, offer) {
        return reply(JBotsUpdateReport::failed("rebootRequired"));
    }
    if !jbots_confirmation(Some(offer), url, install) {
        return reply(JBotsUpdateReport::failed("changed"));
    }
    let offer = offer.clone();
    let Some(version) = offer.version.clone() else {
        return reply(JBotsUpdateReport::failed("changed"));
    };
    if offer.interactive && !jbots_install_supported(host) {
        return reply(jbots_display_report(offer, false));
    }
    let activity = DownloadActivity {
        host,
        version,
        jbots: true,
    };
    let report = match jbots_transfer(&activity, url, install, offer).await {
        Ok((report, pending)) => {
            *jbots_status() = JbotsStatus {
                report: Some(report.clone()),
                pending: pending.clone(),
                download: None,
            };
            if let Some(pending) = pending {
                let _ = host.emit("openbitfun-update-ready", pending);
            }
            report
        }
        Err(code) => {
            log::warn!("JBots {command} failed: {code}");
            let report = JBotsUpdateReport::failed(code);
            {
                let mut status = jbots_status();
                status.download = None;
                if code == "changed" || (install && matches!(code, "package" | "storage")) {
                    status.report = Some(report.clone());
                    status.pending = None;
                }
            }
            if !install {
                let _ = host.emit(
                    "openbitfun-update-failed",
                    json!({"version": activity.version, "error": code}),
                );
            }
            report
        }
    };
    // The action owns UPDATE until progress/cancellation have been cleared,
    // the snapshot committed, and the terminal events emitted in that order.
    let _ = host.emit("update://availability", Value::Null);
    reply(report)
}

pub(in crate::backend_protocol) fn download_update(
    host: &Arc<NativeHost>,
    args: Value,
) -> DispatchFuture<'_> {
    Box::pin(async move {
        if jbots_build() {
            return jbots_action(host, &args, false).await;
        }
        let request: update_api::DownloadUpdateRequest =
            arg_or_default(&args, "request", "download_update")?;
        let response = download(host, request).await?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    })
}

fn update_shell_operation() -> &'static str {
    if cfg!(target_os = "macos") {
        "app.restart"
    } else {
        "app.quit"
    }
}

async fn install(host: &NativeHost, version: String) -> Result<(), String> {
    let current = current_version()?;
    if !in_place_update_supported() {
        return Err(UNSUPPORTED_IN_PLACE_UPDATE.to_string());
    }
    let operation = update_shell_operation();
    if !host.shell().offers(operation) {
        return Err("The attached desktop shell cannot restart for an update".into());
    }
    let pubkey = release_pubkey().ok_or_else(unavailable_message)?;
    let _operation = UPDATE
        .get_or_init(Default::default)
        .try_lock()
        .map_err(|_| "An update operation is already in progress".to_string())?;
    let kind = package_kind()?;
    let dir = cache_dir(kind)?;
    #[cfg_attr(target_os = "macos", allow(unused_variables))]
    let handoff = tokio::task::spawn_blocking(move || {
        let record =
            update_api::read_record_for_kind(&dir, &current, &update_api::platform(), kind)?
                .ok_or_else(|| "No downloaded update is available".to_string())?;
        if record.version != version {
            return Err("The downloaded update has changed; reopen About before installing".into());
        }
        let path = dir.join(record.package_name()?);
        update_api::verify_package_file(&path, &record, pubkey)?;
        #[cfg(target_os = "macos")]
        {
            crate::update_maintenance::install_native_app_bundle_file(&path)?;
            Ok::<(), String>(())
        }
        #[cfg(any(windows, target_os = "linux"))]
        {
            #[cfg(windows)]
            if kind == WINDOWS_SETUP_KIND {
                return crate::update_maintenance::handoff_windows_setup_update(
                    &path,
                    &record,
                    pubkey,
                    &dir.join(update_api::RECEIPT_NAME),
                );
            }
            crate::update_maintenance::handoff_portable_update(
                &path,
                &version,
                &dir.join(update_api::RECEIPT_NAME),
            )
        }
    })
    .await
    .map_err(|error| error.to_string())??;
    let result = host
        .shell_request(
            operation,
            Value::Null,
            crate::host::shell::SHELL_REQUEST_TIMEOUT,
        )
        .await;
    #[cfg(any(windows, target_os = "linux"))]
    if let Err(error) = &result {
        if let Err(recovery) = handoff.cancel() {
            return Err(format!("{error}; {recovery}"));
        }
    }
    result.map(|_| ())
}

pub(in crate::backend_protocol) fn install_pending_update(
    host: &Arc<NativeHost>,
    args: Value,
) -> DispatchFuture<'_> {
    Box::pin(async move {
        if jbots_build() {
            return jbots_action(host, &args, true).await;
        }
        let request: InstallPendingUpdateRequest =
            super::arg(&args, "request", "install_pending_update")?;
        install(host, request.version).await?;
        Ok(Value::Null)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jbots_pending_needs_exact_version_digest_and_explicit_package_kind() {
        let mut record = PendingUpdateRecord {
            version: "99.0.0".into(),
            platform: update_api::platform(),
            signature: "signature".into(),
            sha256: "digest".into(),
            package_kind: Some("nsh-zip".into()),
        };
        let matches = |record: &PendingUpdateRecord| {
            matches_jbots_record(record, "nsh-zip", "99.0.0", "digest", "signature")
        };
        assert!(matches(&record));
        assert!(!matches_jbots_record(
            &record,
            WINDOWS_SETUP_KIND,
            "99.0.0",
            "digest",
            "signature"
        ));
        assert!(!matches_jbots_record(
            &record,
            "nsh-zip",
            "100.0.0",
            "digest",
            "signature"
        ));
        assert!(!matches_jbots_record(
            &record,
            "nsh-zip",
            "99.0.0",
            "other",
            "signature"
        ));
        assert!(!matches_jbots_record(
            &record, "nsh-zip", "99.0.0", "digest", "other"
        ));
        record.package_kind = None;
        assert!(!matches(&record));
    }

    #[test]
    fn jbots_verified_cache_rejects_inapplicable_pending_metadata_and_wrong_size() {
        let dir = tempfile::tempdir().unwrap();
        let kind = "nsh-app";
        let bytes = b"staged";
        let digest = format!("{:x}", Sha256::digest(bytes));
        let asset = DownloadAsset {
            url: "https://example.test/from-signed-manifest".into(),
            signature: "signed-manifest-signature".into(),
            size: Some(bytes.len() as u64 + 1),
            sha256: Some(digest.clone()),
        };
        let mut record = PendingUpdateRecord {
            version: "99.0.0".into(),
            platform: update_api::platform(),
            signature: asset.signature.clone(),
            sha256: digest,
            package_kind: Some(kind.into()),
        };
        let verify = || verified_jbots_record(dir.path(), kind, "99.0.0", &asset);
        update_api::save_package(dir.path(), &record, bytes).unwrap();
        assert!(matches!(verify(), Err("package")));
        record.signature = "from-pending-only".into();
        update_api::save_package(dir.path(), &record, bytes).unwrap();
        assert!(verify().unwrap().is_none());
        record.signature = asset.signature.clone();
        record.version = crate::VERSION.into();
        update_api::save_package(dir.path(), &record, bytes).unwrap();
        assert!(verify().unwrap().is_none());
        record.version = "99.0.0".into();
        record.platform = "not-this-machine".into();
        update_api::save_package(dir.path(), &record, bytes).unwrap();
        assert!(verify().unwrap().is_none());
    }

    #[test]
    fn jbots_fresh_check_does_not_carry_pending_across_offer_or_authorization_changes() {
        let report = JBotsUpdateReport {
            status: "manual",
            version: Some("99.0.0".into()),
            url: Some("https://example.test/signed".into()),
            interactive: true,
            ..Default::default()
        };
        let recovered = JbotsStatus {
            report: Some(JBotsUpdateReport {
                status: "ready",
                ..report.clone()
            }),
            pending: Some(update_api::PendingUpdateResponse {
                version: "99.0.0".into(),
                install_error: None,
                reboot_required: None,
            }),
            download: None,
        };
        let ready = jbots_checked_status(report.clone(), recovered.clone());
        assert!(ready.pending.is_some());
        assert_eq!(ready.report.unwrap().status, "ready");
        for changed in [
            JBotsUpdateReport {
                interactive: false,
                ..report.clone()
            },
            JBotsUpdateReport {
                url: Some("https://example.test/new".into()),
                ..report.clone()
            },
            JBotsUpdateReport {
                version: Some("99.0.1".into()),
                ..report
            },
        ] {
            let status = jbots_checked_status(changed, recovered.clone());
            assert!(status.pending.is_none());
            assert_eq!(status.report.unwrap().status, "manual");
        }
    }

    #[test]
    fn jbots_reboot_blocks_commands_for_the_receipt_version() {
        let status = JbotsStatus {
            pending: Some(update_api::PendingUpdateResponse {
                version: "99.0.0".into(),
                install_error: Some("rebootRequired".into()),
                reboot_required: Some(true),
            }),
            ..Default::default()
        };
        let mut report = JBotsUpdateReport {
            version: Some("99.0.0".into()),
            ..Default::default()
        };
        assert!(jbots_reboot_required(&status, &report));
        report.version = Some("100.0.0".into());
        assert!(!jbots_reboot_required(&status, &report));
    }

    #[test]
    fn jbots_snapshot_projects_capability_and_preserves_receipt_fields() {
        let url = "https://example.test/signed-offer";
        let status = JbotsStatus {
            report: Some(JBotsUpdateReport {
                status: "ready",
                version: Some("99.0.0".into()),
                url: Some(url.into()),
                interactive: true,
                ..Default::default()
            }),
            pending: Some(update_api::PendingUpdateResponse {
                version: "99.0.0".into(),
                install_error: Some("install".into()),
                reboot_required: Some(true),
            }),
            download: None,
        };
        let in_flight = jbots_snapshot(
            JbotsStatus {
                download: Some(DownloadProgress {
                    version: "99.0.0".into(),
                    phase: DownloadPhase::Verifying,
                    downloaded: 10,
                    total: Some(10),
                    fraction: Some(1.0),
                }),
                ..status.clone()
            },
            true,
        );
        assert!(in_flight["pending"].is_null());
        assert_eq!(in_flight["download"]["phase"], "verifying");
        let ready = jbots_snapshot(status.clone(), true);
        assert_eq!(ready["jbotsUpdate"]["status"], "ready");
        assert_eq!(
            ready["pending"],
            json!({"version":"99.0.0", "installError":"install", "rebootRequired":true})
        );
        assert!(ready["download"].is_null());
        let manual = jbots_snapshot(status, false);
        assert_eq!(manual["jbotsUpdate"]["status"], "manual");
        assert_eq!(manual["jbotsUpdate"]["interactive"], false);
        assert_eq!(manual["jbotsUpdate"]["error"], "manual");
        assert_eq!(manual["jbotsUpdate"]["url"], url);
        let empty = jbots_snapshot(JbotsStatus::default(), false);
        assert_eq!(empty.get("jbotsUpdate"), Some(&Value::Null));
        assert_eq!(empty.get("pending"), Some(&Value::Null));
    }

    #[test]
    fn jbots_native_manifest_is_bound_to_the_confirmed_offer() {
        let digest = "a".repeat(64);
        let asset =
            |name: &str| json!({"url": name, "size": 42, "signature":"sig", "sha256":digest});
        let mut win = asset("portable.zip");
        win["setup"] = asset("setup.exe");
        let manifest = json!({"version":"99.0.0", "platforms": {
            "windows-x86_64-nsh":win, "darwin-aarch64-nsh":asset("arm64.app.tar.gz"),
            "darwin-x86_64-nsh":asset("x64.app.tar.gz"), "linux-x86_64-nsh":asset("linux.AppImage")
        }})
        .to_string();
        for (target, kind, url) in [
            ("windows-x86_64-nsh", "nsh-zip", "portable.zip"),
            ("windows-x86_64-nsh", WINDOWS_SETUP_KIND, "setup.exe"),
            ("darwin-aarch64-nsh", "nsh-app", "arm64.dmg"),
            ("darwin-x86_64-nsh", "nsh-app", "x64.dmg"),
            ("linux-x86_64-nsh", "jbots-appimage", "linux.AppImage"),
        ] {
            let select = |version, url| {
                jbots_asset(manifest.as_bytes(), version, url, &digest, 42, target, kind)
            };
            assert!(select("99.0.0", url).is_ok());
            assert!(select("99.0.1", url).is_err());
            assert!(select("99.0.0", "different.dmg").is_err());
        }
    }

    #[test]
    fn jbots_check_is_not_an_in_place_update_offer() {
        let report = JBotsUpdateReport {
            status: "manual",
            checked_at: Some(42),
            version: Some("3.0.0".into()),
            notes: Some("Release notes".into()),
            url: Some("https://example.test/package".into()),
            ..Default::default()
        };
        let result = jbots_check_response(report).unwrap();
        assert_eq!(
            result["jbotsUpdate"],
            json!({
                "status": "manual", "checkedAt": 42, "version": "3.0.0",
                "build": null, "notes": "Release notes", "url": "https://example.test/package",
                "error": null, "interactive": false,
            })
        );
        assert_eq!(result["currentVersion"], crate::VERSION);
        assert_eq!(result["updateAvailable"], false);
        assert!(result["latestVersion"].is_null());
        assert!(serde_json::to_value(check_response(None))
            .unwrap()
            .get("jbotsUpdate")
            .is_none());
    }

    #[test]
    fn jbots_confirmation_is_bound_to_the_offer_and_action() {
        let url = "https://example.test/package";
        let mut offer = JBotsUpdateReport {
            status: "manual",
            version: Some("3.0.0".into()),
            url: Some(url.into()),
            ..Default::default()
        };
        assert!(!jbots_confirmation(None, url, false));
        assert!(jbots_confirmation(Some(&offer), url, false));
        assert!(!jbots_confirmation(Some(&offer), url, true));
        offer.status = "ready";
        assert!(!jbots_confirmation(Some(&offer), url, true));
        offer.interactive = true;
        assert!(jbots_confirmation(Some(&offer), url, true));
        assert!(!jbots_confirmation(
            Some(&offer),
            "https://example.test/other",
            true
        ));
        assert!(!jbots_confirmation(Some(&offer), url, false));
        for status in ["saved", "submitted", "failed", "disabled"] {
            offer.status = status;
            assert!(!jbots_confirmation(Some(&offer), url, true));
        }
    }

    #[tokio::test]
    async fn jbots_cancel_before_finalization_wins_even_without_polling() {
        use crate::backend_protocol::ffi::SHELL_COMMAND;
        let _operation = UPDATE.get_or_init(Default::default).lock().await;
        let cancel = || {
            SHELL_COMMAND.scope(
                "cancel_app_update_download".into(),
                update_api::cancel_app_update_download(Default::default()),
            )
        };
        let (download, _receiver) = DownloadCancellation::start().unwrap();
        cancel().await.unwrap();
        assert_eq!(download.finish(), Err("cancelled"));
        let (download, _receiver) = DownloadCancellation::start().unwrap();
        download.finish().unwrap();
        assert!(cancel().await.is_err());
    }

    #[tokio::test]
    async fn jbots_actions_require_the_exact_local_shell_command() {
        use crate::backend_protocol::ffi::SHELL_COMMAND;
        let host = NativeHost::new(
            crate::backend_protocol::EventHub::new(16),
            crate::host::NativeHostInfo {
                version: crate::VERSION.into(),
                platform: std::env::consts::OS.into(),
                data_dir: String::new(),
            },
        );
        {
            let activity = DownloadActivity {
                host: &host,
                version: "3.0.0".into(),
                jbots: true,
            };
            activity.report(DownloadPhase::Downloading, 25, Some(100));
            assert!(jbots_status_response(false, true).is_null());
            assert_eq!(
                jbots_status_response(true, true)["download"]["fraction"],
                0.25
            );
            activity.report(DownloadPhase::Verifying, 100, Some(100));
            assert_eq!(
                jbots_status_response(true, true)["download"]["phase"],
                "verifying"
            );
        }
        assert!(jbots_status_response(true, true)["download"].is_null());
        let args = json!({"request":{"jbotsUrl":"https://example.test/package"}});
        let denied = "JBots updates require the local desktop shell";
        assert_eq!(
            SHELL_COMMAND
                .scope("download_update".into(), jbots_action(&host, &args, false))
                .await
                .unwrap_err(),
            denied
        );
        host.shell().attach(["app.quit".into()]);
        for install in [false, true] {
            assert_eq!(
                jbots_action(&host, &args, install).await.unwrap_err(),
                denied
            );
        }
        assert_eq!(
            SHELL_COMMAND
                .scope("download_update".into(), jbots_action(&host, &args, true))
                .await
                .unwrap_err(),
            denied
        );
        if !jbots_updates::configured() {
            let result = SHELL_COMMAND
                .scope("download_update".into(), jbots_action(&host, &args, false))
                .await
                .unwrap();
            assert_eq!(result["jbotsUpdate"]["status"], "disabled");
        }
        assert_eq!(jbots_updates::ensure_idle(&host).await, Err("activity"));
    }

    #[tokio::test]
    async fn jbots_build_keeps_the_legacy_updater_disabled() {
        use crate::fleet::fleet_api::{fleet_check_peer_update, fleet_update_peer};
        use openbitfun_product_domains::fleet::{
            FleetPeerUpdateCheckRequest, FleetPeerUpdateRequest,
        };

        if !jbots_build() {
            return;
        }
        assert!(!in_place_update_supported());
        assert_eq!(release_pubkey(), None);
        assert!(endpoints().is_empty());
        assert!(discover_update().await.is_err());
        let host = NativeHost::new(
            crate::backend_protocol::EventHub::new(16),
            crate::host::NativeHostInfo {
                version: crate::VERSION.into(),
                platform: std::env::consts::OS.into(),
                data_dir: String::new(),
            },
        );
        let empty = json!({ "request": {} });
        assert_eq!(
            download_update(&host, empty.clone()).await.unwrap_err(),
            UNSUPPORTED_IN_PLACE_UPDATE
        );
        let install = json!({ "request": { "version": "3.0.0" } });
        assert_eq!(
            install_pending_update(&host, install).await.unwrap_err(),
            UNSUPPORTED_IN_PLACE_UPDATE
        );
        assert_eq!(
            check_peer_update(&host).await.err().as_deref(),
            Some(UNSUPPORTED_IN_PLACE_UPDATE)
        );
        let peer = FleetPeerUpdateCheckRequest {
            device_id: "another-device".into(),
        };
        assert_eq!(
            fleet_check_peer_update(peer).await.unwrap_err(),
            "JBots update discovery runs on this device only"
        );
        let peer = FleetPeerUpdateRequest {
            device_id: "another-device".into(),
            version: "3.0.0".into(),
        };
        assert_eq!(
            fleet_update_peer(peer).await.unwrap_err(),
            "JBots update discovery runs on this device only"
        );
        assert!(get_pending_update(&host, empty.clone())
            .await
            .unwrap()
            .is_null());
        let snapshot = get_pending_update(&host, json!({ "request": { "includeDownload": true } }))
            .await
            .unwrap();
        for key in ["pending", "download", "available"] {
            assert_eq!(snapshot.get(key), Some(&Value::Null));
        }
        if !jbots_updates::configured() {
            let response = check_for_updates(&host, empty).await.unwrap();
            assert_eq!(response["jbotsUpdate"]["status"], "disabled");
            assert!(response["jbotsUpdate"]["checkedAt"].is_null());
            assert_eq!(snapshot["jbotsUpdate"], response["jbotsUpdate"]);
        }
    }

    fn manifest(version: &str, platforms: Value) -> Manifest {
        serde_json::from_value(json!({
            "version": version,
            "notes": "n",
            "pub_date": "2026-11-20T00:00:00Z",
            "platforms": platforms,
            "futureField": true,
        }))
        .unwrap()
    }

    #[test]
    fn portable_updates_follow_semver_across_release_types() {
        let current = semver::Version::parse("2.0.0-rc.1").unwrap();
        let platforms = json!({
            "windows-x86_64-nsh": { "url": "https://example.test/update.zip", "signature": "s" },
        });
        let check = |version| {
            release_from_manifest(
                manifest(version, platforms.clone()),
                &current,
                "windows-x86_64-nsh",
                "nsh-zip",
            )
        };
        assert!(check("2.0.0-rc.2").unwrap().unwrap().platform.is_some());
        assert!(check("2.0.0").unwrap().unwrap().platform.is_some());
        assert!(check("2.0.0-rc.1").unwrap().is_none());
        assert!(check("1.99.0").unwrap().is_none());
    }

    #[test]
    fn only_the_native_platform_entry_of_a_newer_release_is_offered() {
        let current = semver::Version::parse("1.0.0").unwrap();
        let platforms = json!({
            "darwin-aarch64": { "url": "https://x/tauri.app.tar.gz", "signature": "s" },
            "darwin-aarch64-nsh": { "url": "https://x/nsh.app.tar.gz", "signature": "s2" },
        });
        let release = release_from_manifest(
            manifest("v1.1.0", platforms.clone()),
            &current,
            "darwin-aarch64-nsh",
            "nsh-app",
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            release.platform.as_ref().unwrap().url,
            "https://x/nsh.app.tar.gz"
        );
        let response = check_response(Some(&release));
        assert!(response.update_available);
        assert_eq!(response.latest_version.as_deref(), Some("1.1.0"));
        // A release without a native package is not offered to the native app.
        let tauri_only = release_from_manifest(
            manifest(
                "1.1.0",
                json!({ "darwin-aarch64": platforms["darwin-aarch64"] }),
            ),
            &current,
            "darwin-aarch64-nsh",
            "nsh-app",
        )
        .unwrap();
        assert!(!check_response(tauri_only.as_ref()).update_available);
        // Same or older versions are not updates.
        assert!(release_from_manifest(
            manifest("1.0.0", platforms),
            &current,
            "darwin-aarch64-nsh",
            "nsh-app",
        )
        .unwrap()
        .is_none());
        assert_eq!(
            serde_json::to_value(check_response(None)).unwrap()["updateAvailable"],
            false
        );
    }

    #[test]
    fn a_newer_discovery_takes_precedence_over_a_staged_update() {
        let release = release_from_manifest(
            manifest("2.0.0-beta.10", json!({
                "darwin-aarch64-nsh": { "url": "https://example.test/update.tar.gz", "signature": "s" },
            })),
            &semver::Version::parse("2.0.0-beta.8").unwrap(),
            "darwin-aarch64-nsh",
            "nsh-app",
        ).unwrap().unwrap();
        let available = check_response(Some(&release));
        assert!(available_after(Some(available.clone()), None).is_some());
        assert!(available_after(Some(available.clone()), Some("2.0.0-beta.9")).is_some());
        assert!(available_after(Some(available.clone()), Some("2.0.0-beta.10")).is_none());
        assert!(available_after(Some(available), Some("2.0.0-beta.11")).is_none());
    }

    #[test]
    fn windows_installer_and_portable_updates_use_separately_signed_assets() {
        let current = semver::Version::parse("2.0.0-beta.1").unwrap();
        let key = "windows-x86_64-nsh";
        let mut platforms = json!({
            key: { "url": "https://example.test/update.zip", "signature": "zip-signature" },
        });
        let asset = |platforms: &Value, kind| {
            release_from_manifest(
                manifest("2.0.0-beta.2", platforms.clone()),
                &current,
                key,
                kind,
            )
            .unwrap()
            .unwrap()
            .platform
        };
        assert!(asset(&platforms, WINDOWS_SETUP_KIND).is_none());
        platforms[key]["setup"] = json!({
            "url": "https://example.test/update-windows-installer.exe",
            "signature": "setup-signature",
        });
        assert_eq!(
            asset(&platforms, WINDOWS_SETUP_KIND).unwrap().signature,
            "setup-signature"
        );
        assert_eq!(
            asset(&platforms, "nsh-zip").unwrap().signature,
            "zip-signature"
        );
        platforms[key]["url"] = platforms[key]["setup"]["url"].clone();
        platforms[key]["signature"] = platforms[key]["setup"]["signature"].clone();
        assert_eq!(
            asset(&platforms, WINDOWS_SETUP_KIND).unwrap().signature,
            "setup-signature"
        );
        assert!(asset(&platforms, "nsh-zip").is_none());
    }

    #[test]
    fn platform_keys_name_the_native_format() {
        assert!(platform_key().ends_with("-nsh"));
        if cfg!(target_os = "macos") {
            assert!(platform_key().starts_with("darwin-"));
        }
    }

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(encoder);
        for (name, contents) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, name, *contents).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn only_a_bundle_with_the_running_executable_can_be_staged() {
        let runner = std::env::current_exe()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let own = format!("OpenBitFun.app/Contents/MacOS/{runner}");
        assert!(validate_native_archive(&archive(&[
            ("OpenBitFun.app/Contents/Info.plist", b"p"),
            (own.as_str(), b"x"),
            ("OpenBitFun.app/Contents/Resources/nsh/bundle.nshc", b"b"),
        ]))
        .is_ok());
        // A Tauri bundle whose executable has the same name is refused.
        assert!(validate_native_archive(&archive(&[
            ("OpenBitFun.app/Contents/Info.plist", b"p"),
            (own.as_str(), b"x"),
        ]))
        .is_err());
        assert!(validate_native_archive(&archive(&[(
            "OpenBitFun.app/Contents/MacOS/OpenBitFun",
            b"x"
        )]))
        .is_err());
        assert!(validate_native_archive(&archive(&[
            (own.as_str(), b"x"),
            ("Other.app/Contents/Info.plist", b"p"),
        ]))
        .is_err());
    }

    #[test]
    fn native_records_are_kept_apart_from_tauri_records() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = b"package";
        let record = PendingUpdateRecord {
            version: "2.0.0".into(),
            platform: update_api::platform(),
            signature: "sig".into(),
            sha256: format!("{:x}", Sha256::digest(bytes)),
            package_kind: Some(package_kind().unwrap().into()),
        };
        update_api::save_package(dir.path(), &record, bytes).unwrap();
        let current = semver::Version::parse("1.0.0").unwrap();
        assert!(update_api::read_record_for_kind(
            dir.path(),
            &current,
            &update_api::platform(),
            package_kind().unwrap()
        )
        .unwrap()
        .is_some());
        let error =
            update_api::read_record_for_kind(dir.path(), &current, &update_api::platform(), "app")
                .unwrap_err();
        assert!(error.contains("installation format"), "{error}");
    }
}
