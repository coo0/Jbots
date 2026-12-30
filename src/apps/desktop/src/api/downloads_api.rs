//! "Download" from the explorer: saves a file into this machine's Downloads folder.
//!
//! The command is controller-local: the Downloads folder belongs to the machine
//! showing the UI. A local or SSH workspace file is copied or streamed by the
//! backend itself. For a peer workspace the controller pulls bounded chunks
//! from its owner via Fleet. Neither path loads the file into the UI.
//!
//! With a `transferId`, progress is reported as `download_progress` events
//! (`{transferId, downloaded, total}`) and `cancel_transfer` stops the copy at
//! the next chunk. Bytes are staged in a hidden temp file and published under a
//! free name only when complete, so nothing is ever overwritten or left half
//! written.

use crate::api::path_target::{resolve_desktop_path_target, DesktopPathTarget};
use crate::api::ssh_api::{
    emit_download_progress, remote_declared_size, ActiveTransfer, TRANSFER_CANCELLED,
    TRANSFER_CHUNK_BYTES,
};
use crate::fleet::fleet_api::DesktopFleetControlHost;
use crate::host::{HostHandle, State};
use crate::AppState;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use log::info;
use openbitfun_core::service::fleet::{pull_peer_file, FleetControlHost};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveFileToDownloadsRequest {
    /// Workspace that owns `path`, for a local or SSH workspace file.
    #[serde(default, alias = "workspace_id")]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    /// Name to save under; defaults to the source file's name.
    #[serde(default, alias = "file_name")]
    pub file_name: Option<String>,
    /// Keep the peer path separate: an older controller ignoring this field
    /// must never resolve the same path on its own filesystem.
    #[serde(default, alias = "peer_source")]
    pub peer_source: Option<PeerSource>,
    /// Whole-file bytes from older clients.
    #[serde(default, alias = "content_base64")]
    pub content_base64: Option<String>,
    /// Reports `download_progress` events under this id and accepts `cancel_transfer`.
    #[serde(default, alias = "transfer_id")]
    pub transfer_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSource {
    #[serde(alias = "device_id")]
    device_id: String,
    #[serde(default, alias = "workspace_id")]
    workspace_id: Option<String>,
    path: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveFileToDownloadsResponse {
    pub saved_path: String,
}

// @backend-command
pub async fn save_file_to_downloads(
    app_handle: HostHandle,
    state: State<'_, AppState>,
    request: SaveFileToDownloadsRequest,
) -> Result<SaveFileToDownloadsResponse, String> {
    #[cfg(not(target_env = "ohos"))]
    let directory = downloads_directory()?;
    let source = request
        .path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty());
    let name_hint = request
        .file_name
        .as_deref()
        .or_else(|| request.peer_source.as_ref().map(|peer| peer.path.as_str()))
        .or(source)
        .ok_or("save_file_to_downloads needs a path or a fileName")?;
    let file_name = download_file_name(name_hint);
    let transfer_id = request
        .transfer_id
        .clone()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| format!("save-to-downloads-{}", uuid::Uuid::new_v4().simple()));
    let transfer = ActiveTransfer::register(&state.active_transfers, &transfer_id)?;
    #[cfg(target_env = "ohos")]
    let directory = {
        // The system can prompt here. Keep the transfer cancellable and leave
        // the executor free to handle the user's response.
        let directory = tokio::task::spawn_blocking(downloads_directory)
            .await
            .map_err(|error| error.to_string())??;
        if transfer.is_cancelled() {
            return Err(TRANSFER_CANCELLED.to_string());
        }
        directory
    };
    let progress = Progress {
        app_handle: request.transfer_id.is_some().then_some(&app_handle),
        transfer_id: &transfer_id,
        transfer: &transfer,
    };

    let saved = if let Some(peer) = request.peer_source {
        if request.path.is_some()
            || request.workspace_id.is_some()
            || request.content_base64.is_some()
        {
            return Err("A peer download must specify only one source".into());
        }
        save_peer_file(
            &DesktopFleetControlHost,
            &peer,
            &directory,
            &file_name,
            &progress,
        )
        .await?
    } else if let Some(content) = request.content_base64 {
        let bytes = BASE64
            .decode(content.trim())
            .map_err(|error| format!("Invalid file content: {error}"))?;
        let total = bytes.len() as u64;
        save_stream(&directory, &file_name, bytes.as_slice(), total, &progress).await?
    } else {
        let source = source.ok_or("save_file_to_downloads needs a path or contentBase64")?;
        let target =
            resolve_desktop_path_target(&state, source, None, request.workspace_id.as_deref())
                .await?;
        match target {
            DesktopPathTarget::Local { resolved_path, .. } => {
                let metadata = tokio::fs::metadata(&resolved_path).await.map_err(|error| {
                    format!("Failed to read '{}': {error}", resolved_path.display())
                })?;
                if metadata.is_dir() {
                    return Err("Downloading a folder is not supported".to_string());
                }
                let input = tokio::fs::File::open(&resolved_path)
                    .await
                    .map_err(|error| {
                        format!("Failed to open '{}': {error}", resolved_path.display())
                    })?;
                save_stream(&directory, &file_name, input, metadata.len(), &progress).await?
            }
            DesktopPathTarget::Remote {
                requested_path,
                entry,
            } => {
                let remote_fs = state.get_remote_file_service_async().await?;
                let connection_id = entry.connection_id.as_str();
                if remote_fs
                    .is_dir(connection_id, &requested_path)
                    .await
                    .map_err(|error| error.to_string())?
                {
                    return Err("Downloading a folder is not supported".to_string());
                }
                let total = remote_declared_size(&remote_fs, connection_id, &requested_path).await;
                let input = remote_fs
                    .open_read(connection_id, &requested_path)
                    .await
                    .map_err(|error| {
                        format!("Failed to open remote file '{requested_path}': {error}")
                    })?;
                save_stream(&directory, &file_name, input, total, &progress).await?
            }
        }
    };
    info!("Saved file to downloads: path={}", saved.display());
    Ok(SaveFileToDownloadsResponse {
        saved_path: saved.to_string_lossy().into_owned(),
    })
}

struct Progress<'a> {
    /// `None` when the caller asked for no progress events.
    app_handle: Option<&'a HostHandle>,
    transfer_id: &'a str,
    transfer: &'a ActiveTransfer,
}

impl Progress<'_> {
    fn check_cancelled(&self) -> Result<(), String> {
        if self.transfer.is_cancelled() {
            return Err(TRANSFER_CANCELLED.to_string());
        }
        Ok(())
    }

    // The shared transfer registry exposes an atomic flag. Also observe it
    // while the peer is silent, without starting a separate background task.
    async fn wait_cancelled(&self) {
        while !self.transfer.is_cancelled() {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    }

    fn report(&self, done: u64, total: u64, last_emit: &mut Instant, terminal: bool) {
        if let Some(app_handle) = self.app_handle {
            // A file that grew while it was read must not report over 100%.
            emit_download_progress(
                app_handle,
                self.transfer_id,
                done,
                total.max(done),
                last_emit,
                terminal,
            );
        }
    }
}

/// Peer and direct copies have the same publication and cancellation boundary.
struct StagedDownload {
    output: tokio::fs::File,
    path: tempfile::TempPath,
}

impl StagedDownload {
    fn begin(directory: &Path) -> Result<Self, String> {
        let staged = tempfile::Builder::new()
            .prefix(".openbitfun-download-")
            .tempfile_in(directory)
            .map_err(|error| format!("Failed to stage download: {error}"))?;
        let (file, path) = staged.into_parts();
        Ok(Self {
            output: tokio::fs::File::from_std(file),
            path,
        })
    }

    async fn finish(
        self,
        directory: &Path,
        file_name: &str,
        progress: &Progress<'_>,
    ) -> Result<PathBuf, String> {
        self.output
            .sync_all()
            .await
            .map_err(|error| format!("Failed to flush download: {error}"))?;
        drop(self.output);
        progress.check_cancelled()?;
        let directory = directory.to_path_buf();
        let file_name = file_name.to_string();
        tokio::task::spawn_blocking(move || publish(self.path, &directory, &file_name))
            .await
            .map_err(|error| error.to_string())?
    }
}

async fn save_peer_file(
    host: &dyn FleetControlHost,
    peer: &PeerSource,
    directory: &Path,
    file_name: &str,
    progress: &Progress<'_>,
) -> Result<PathBuf, String> {
    let mut staged = StagedDownload::begin(directory)?;
    let mut last_emit = Instant::now();
    let pull = pull_peer_file(
        host,
        &peer.device_id,
        peer.workspace_id.as_deref(),
        &peer.path,
        &mut staged.output,
        None,
        |done, total| {
            progress.check_cancelled().map_err(anyhow::Error::msg)?;
            progress.report(done, total, &mut last_emit, done == 0);
            Ok(())
        },
    );
    let result = tokio::select! {
        result = pull => result.map_err(|error| format!("{error:#}"))?,
        _ = progress.wait_cancelled() => return Err(TRANSFER_CANCELLED.to_owned()),
    };
    let saved = staged.finish(directory, file_name, progress).await?;
    progress.report(result.size, result.size, &mut last_emit, true);
    Ok(saved)
}

/// Copies `input` into a staged file in `directory` chunk by chunk, reporting
/// progress and stopping on cancel, then publishes it under a free name.
async fn save_stream(
    directory: &Path,
    file_name: &str,
    mut input: impl AsyncRead + Unpin,
    total: u64,
    progress: &Progress<'_>,
) -> Result<PathBuf, String> {
    let mut staged = StagedDownload::begin(directory)?;
    let mut buffer = vec![0_u8; TRANSFER_CHUNK_BYTES];
    let mut done = 0_u64;
    let mut last_emit = Instant::now();
    progress.report(0, total, &mut last_emit, true);
    loop {
        progress.check_cancelled()?;
        let read = input
            .read(&mut buffer)
            .await
            .map_err(|error| format!("Failed to read the file: {error}"))?;
        if read == 0 {
            break;
        }
        staged
            .output
            .write_all(&buffer[..read])
            .await
            .map_err(|error| format!("Failed to write download: {error}"))?;
        done += read as u64;
        progress.report(done, total, &mut last_emit, false);
    }
    let saved = staged.finish(directory, file_name, progress).await?;
    progress.report(done, total, &mut last_emit, true);
    Ok(saved)
}

/// Moves the staged file to `name.ext` or the first free `name (n).ext`,
/// never replacing a file already there.
fn publish(
    mut staged: tempfile::TempPath,
    directory: &Path,
    file_name: &str,
) -> Result<PathBuf, String> {
    for _ in 0..8 {
        let destination = unique_destination(directory, file_name);
        match staged.persist_noclobber(&destination) {
            Ok(()) => return Ok(destination),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                staged = error.path;
            }
            Err(error) => {
                return Err(format!(
                    "Failed to save '{}': {}",
                    destination.display(),
                    error.error
                ))
            }
        }
    }
    Err(format!(
        "Failed to find a free name for '{file_name}' in Downloads"
    ))
}

#[cfg(target_env = "ohos")]
fn downloads_directory() -> Result<PathBuf, String> {
    let path = crate::host::ohos::call(r#"{"op":"downloads"}"#.into())?;
    let directory = PathBuf::from(path);
    if !directory.is_absolute() || !directory.is_dir() {
        return Err("The HarmonyOS Downloads directory is inaccessible".into());
    }
    Ok(directory)
}

#[cfg(not(target_env = "ohos"))]
fn downloads_directory() -> Result<PathBuf, String> {
    let directory = dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
        .ok_or("This machine has no Downloads folder")?;
    std::fs::create_dir_all(&directory).map_err(|error| {
        format!(
            "Failed to prepare Downloads folder '{}': {error}",
            directory.display()
        )
    })?;
    Ok(directory)
}

/// The last path segment (either separator: a remote path is POSIX, a local one
/// may be Windows), made safe as a file name on every desktop OS.
fn download_file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']);
    if cleaned.is_empty() {
        "download".to_string()
    } else {
        cleaned.to_string()
    }
}

/// `name.ext`, or the first free `name (n).ext`, as browsers name repeated downloads.
fn unique_destination(directory: &Path, file_name: &str) -> PathBuf {
    let free = |path: &Path| std::fs::symlink_metadata(path).is_err();
    let first = directory.join(file_name);
    if free(&first) {
        return first;
    }
    let (stem, extension) = match file_name.rfind('.') {
        Some(index) if index > 0 => file_name.split_at(index),
        _ => (file_name, ""),
    };
    (1..10_000)
        .map(|n| directory.join(format!("{stem} ({n}){extension}")))
        .find(|path| free(path))
        .unwrap_or_else(|| {
            directory.join(format!(
                "{stem} ({}){extension}",
                uuid::Uuid::new_v4().simple()
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use openbitfun_core::service::filesystem::path_operations::read_local_chunk;
    use openbitfun_product_domains::fleet::{
        FleetDeviceDetail, FleetModels, FleetNavigator, FleetPromptsResponse,
    };
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    #[test]
    fn local_and_legacy_download_requests_keep_their_sources() {
        for value in [
            json!({"workspaceId":"local", "path":"/repo/a"}),
            json!({"fileName":"a", "contentBase64":"YWJj"}),
        ] {
            let request: SaveFileToDownloadsRequest = serde_json::from_value(value).unwrap();
            assert!(request.peer_source.is_none());
            assert!(request.path.is_some() || request.content_base64.is_some());
        }
    }

    // Stand in for the Fleet transport, using the production range reader on
    // a different path so a controller-local open cannot satisfy this test.
    struct TestPeer {
        source: PathBuf,
        cancel_after_first: Option<Arc<std::sync::atomic::AtomicBool>>,
    }

    #[async_trait::async_trait]
    impl FleetControlHost for TestPeer {
        fn local_device_id(&self) -> Option<String> {
            Some("controller".into())
        }
        async fn navigator(&self) -> anyhow::Result<FleetNavigator> {
            unreachable!()
        }
        async fn device_detail(&self, _: &str) -> anyhow::Result<FleetDeviceDetail> {
            unreachable!()
        }
        async fn models(&self, _: Option<&str>) -> anyhow::Result<FleetModels> {
            unreachable!()
        }
        async fn prompts(&self) -> anyhow::Result<FleetPromptsResponse> {
            unreachable!()
        }
        async fn dispatch_answer(&self, _: &str, _: Value) -> anyhow::Result<Value> {
            unreachable!()
        }

        async fn fleet_call(
            &self,
            device: &str,
            command: &str,
            args: Value,
        ) -> anyhow::Result<Value> {
            assert_eq!(device, "builder");
            let request = &args["request"];
            assert_eq!(request["workspaceId"], "build");
            if command == "get_file_metadata" {
                assert_eq!(request["path"], "/repo/out.dmg");
                return Ok(json!({"isFile":true, "size": self.source.metadata()?.len()}));
            }
            assert_eq!(command, "read_file_chunk");
            assert_eq!(request["filePath"], "/repo/out.dmg");
            let offset = request["offset"].as_u64().unwrap();
            let revision = request["expectedRevision"].as_str();
            assert_eq!(revision.is_some(), offset != 0);
            let chunk = read_local_chunk(
                "/repo/out.dmg",
                &self.source,
                offset,
                request["limit"].as_u64().unwrap(),
                revision,
            )
            .await
            .map_err(anyhow::Error::msg)?;
            if let Some(flag) = &self.cancel_after_first {
                assert_eq!(offset, 0);
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
                // No reply arrives after the user cancels a stalled transfer.
                return std::future::pending().await;
            }
            Ok(serde_json::to_value(chunk)?)
        }
    }

    #[tokio::test]
    async fn peer_download_stages_verified_ranges_and_discards_on_cancel() {
        let directory = tempfile::tempdir().unwrap();
        let registry = Arc::new(Mutex::new(HashMap::new()));
        let transfer = ActiveTransfer::register(&registry, "peer").unwrap();
        let progress = Progress {
            app_handle: None,
            transfer_id: "peer",
            transfer: &transfer,
        };
        let request: SaveFileToDownloadsRequest = serde_json::from_value(json!({
            "peerSource": {"deviceId":"builder", "workspaceId":"build", "path":"/repo/out.dmg"},
            "transferId":"peer"
        }))
        .unwrap();
        assert!(request.path.is_none());
        let peer = request.peer_source.unwrap();
        let name = download_file_name(&peer.path);
        let mut host = TestPeer {
            source: directory.path().join("out.dmg"),
            cancel_after_first: None,
        };
        let mut bytes = vec![7; 2 * 1024 * 1024 + 1];
        *bytes.last_mut().unwrap() = 42;
        std::fs::write(&host.source, &bytes).unwrap();
        let saved = save_peer_file(&host, &peer, directory.path(), &name, &progress)
            .await
            .unwrap();
        assert_eq!(saved.file_name().unwrap(), "out (1).dmg");
        assert_eq!(std::fs::read(saved).unwrap(), bytes);
        host.cancel_after_first = Some(registry.lock().unwrap()["peer"].clone());
        let cancelled = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            save_peer_file(&host, &peer, directory.path(), &name, &progress),
        )
        .await
        .expect("cancelling must not wait for a peer reply");
        assert_eq!(cancelled.unwrap_err(), TRANSFER_CANCELLED);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
    }

    #[test]
    fn file_name_keeps_last_segment_and_strips_unsafe_characters() {
        assert_eq!(
            download_file_name("/srv/app/OpenBitFun.apk"),
            "OpenBitFun.apk"
        );
        assert_eq!(download_file_name(r"C:\work\a?b.txt"), "a_b.txt");
        assert_eq!(download_file_name("dir/"), "download");
        assert_eq!(download_file_name("name. "), "name");
    }

    #[tokio::test]
    async fn repeated_downloads_get_numbered_names_and_cancel_leaves_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let registry = Arc::new(Mutex::new(HashMap::new()));
        let transfer = ActiveTransfer::register(&registry, "t1").unwrap();
        let progress = Progress {
            app_handle: None,
            transfer_id: "t1",
            transfer: &transfer,
        };
        let first = save_stream(directory.path(), "a.apk", &b"1"[..], 1, &progress)
            .await
            .unwrap();
        let second = save_stream(directory.path(), "a.apk", &b"2"[..], 1, &progress)
            .await
            .unwrap();
        assert_eq!(first.file_name().unwrap(), "a.apk");
        assert_eq!(second.file_name().unwrap(), "a (1).apk");
        assert_eq!(std::fs::read(&second).unwrap(), b"2");

        registry.lock().unwrap()["t1"].store(true, std::sync::atomic::Ordering::Relaxed);
        let cancelled = save_stream(directory.path(), "b.apk", &b"3"[..], 1, &progress).await;
        assert_eq!(cancelled.unwrap_err(), TRANSFER_CANCELLED);
        let names: Vec<_> = std::fs::read_dir(directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 2, "cancelled download left files: {names:?}");
    }
}
