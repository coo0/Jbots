//! Bounded peer reads shared by Fleet transfer-file and controller downloads.
//! The caller owns staging, cancellation policy and final publication.

use super::agent_control::{call_chunk_with_retry, FleetControlHost};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use openbitfun_product_domains::fleet_control::HARD_MAX_FLEET_PULL_FILE_BYTES;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

const PULL_FILE_CHUNK_BYTES: u64 = 2 * 1024 * 1024;
// 10 MiB raw stays below the legacy 16 MiB OBP frame limit after base64 encoding.
const LEGACY_SINGLE_RPC_PULL_MAX_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug)]
pub struct PeerFilePull {
    pub size: u64,
    pub sha256: String,
    pub transport: &'static str,
    pub chunks: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PeerChunk {
    offset: u64,
    chunk_size: u64,
    total_size: u64,
    #[serde(default)]
    target_size_verified: bool,
    revision: String,
    content_base64: String,
    eof: bool,
}

// Old OBP servers report an unknown verb under forbidden_for_scope. Match that
// specific version mismatch, never a permission failure or an unsupported path.
fn missing_command(error: &anyhow::Error, command: &str) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    let message = message
        .strip_prefix("forbidden_for_scope: ")
        .unwrap_or(&message);
    message.starts_with(&format!(
        "command '{command}' is unknown to this openbitfun "
    )) || message.starts_with(&format!(
        "command '{command}' is not supported on cli peer host:"
    )) || message == format!("unsupported_in_native_host: {command}")
        || message == format!("unknown command: {command}")
        || message == format!("command not found: {command}")
        || message == format!("unknown command '{command}'")
}

fn check_size(size: u64, max_bytes: Option<u64>) -> Result<()> {
    if let Some(limit) = max_bytes {
        ensure!(
            size <= limit,
            "Remote file ({size} bytes) exceeds maxBytes ({limit} bytes); pass a larger maxBytes (up to {HARD_MAX_FLEET_PULL_FILE_BYTES}) if intentional"
        );
    }
    Ok(())
}

fn decode_bytes(encoded: &str, size: u64) -> Result<Vec<u8>> {
    // The caller already bounded size to one chunk or a known-small legacy file.
    ensure!(
        encoded.len() as u64 == size.div_ceil(3) * 4,
        "Peer file payload does not match the declared size ({size} bytes)"
    );
    let decoded = BASE64.decode(encoded).context("Invalid peer file base64")?;
    ensure!(decoded.len() as u64 == size, "Peer file size mismatch");
    Ok(decoded)
}

/// Stream an owner-scoped file into an empty staging file. Unscoped paths refer
/// to the named device's own filesystem. An Agent supplies its size budget,
/// while an explicit desktop download only needs the per-message bounds.
/// Returning an error from `progress` stops the transfer before the next read.
pub async fn pull_peer_file(
    host: &dyn FleetControlHost,
    device_id: &str,
    workspace_id: Option<&str>,
    path: &str,
    output: &mut tokio::fs::File,
    max_bytes: Option<u64>,
    mut progress: impl FnMut(u64, u64) -> Result<()> + Send,
) -> Result<PeerFilePull> {
    ensure!(
        !device_id.is_empty()
            && device_id.trim() == device_id
            && !device_id.eq_ignore_ascii_case("local")
            && !device_id.eq_ignore_ascii_case("self")
            && host.local_device_id().as_deref() != Some(device_id),
        "A peer device is required for this download"
    );
    ensure!(!path.trim().is_empty(), "A source file path is required");
    let mut source = match workspace_id {
        Some(id) => {
            ensure!(!id.trim().is_empty(), "A workspace ID cannot be empty");
            json!({ "workspaceId": id })
        }
        None => json!({ "remoteConnectionId": "" }),
    };

    progress(0, 0)?;
    // Preflight both the Agent's budget and the legacy single-reply bound.
    let mut stat = source.clone();
    stat["path"] = json!(path);
    let (mut total, require_target_size) = match host
        .fleet_call(device_id, "get_file_metadata", json!({ "request": stat }))
        .await
    {
        Ok(meta) => {
            if meta["isDir"] == true || meta["isDirectory"] == true {
                bail!("Remote path '{path}' on '{device_id}' is a directory; pass a file path");
            }
            if meta["isFile"] == false && meta["isSymlink"] == false {
                bail!("Remote file '{path}' does not exist on '{device_id}'");
            }
            // Shell workspaces can report lstat here. Only the bounded read
            // knows the target size, so never use a link length as its budget.
            if meta["isSymlink"] == true && meta["isFile"] != true {
                (None, true)
            } else {
                (meta["size"].as_u64(), false)
            }
        }
        Err(err) if missing_command(&err, "get_file_metadata") => (None, false),
        Err(err) => return Err(err),
    };
    if let Some(size) = total {
        check_size(size, max_bytes)?;
        progress(0, size)?;
    }

    source["filePath"] = json!(path);
    let mut offset = 0u64;
    let mut chunks = 0;
    let mut hasher = Sha256::new();
    let mut revision: Option<String> = None;
    let transport = loop {
        let mut request = source.clone();
        request["offset"] = json!(offset);
        request["limit"] = json!(PULL_FILE_CHUNK_BYTES);
        if let Some(expected) = &revision {
            request["expectedRevision"] = json!(expected);
        }
        // The first bounded read doubles as a file_chunk_read_v1 probe. Never
        // switch transport after writing a prefix, even across a reconnect.
        let chunk: PeerChunk = match call_chunk_with_retry(
            host,
            device_id,
            "read_file_chunk",
            &json!({ "request": request }),
        )
        .await
        {
            Ok(value) => serde_json::from_value(value).context("Invalid read_file_chunk reply")?,
            Err(err) if chunks == 0 && missing_command(&err, "read_file_chunk") => {
                let Some(size) = total.filter(|&size| size <= LEGACY_SINGLE_RPC_PULL_MAX_BYTES)
                else {
                    bail!(
                        "peer_file_chunk_read_unsupported: Remote peer '{device_id}' does not support chunked read_file_chunk. Upgrade OpenBitFun on the source device to download files larger than 10 MiB or of unknown size."
                    );
                };
                progress(0, size)?;
                source["encoding"] = json!("base64");
                let encoded = host
                    .fleet_call(device_id, "read_file_content", json!({ "request": source }))
                    .await?;
                let bytes = decode_bytes(
                    encoded
                        .as_str()
                        .context("Invalid read_file_content reply")?,
                    size,
                )?;
                output.write_all(&bytes).await?;
                hasher.update(&bytes);
                offset = size;
                chunks = 1;
                progress(offset, size)?;
                break "read_file_content";
            }
            Err(err) => return Err(err),
        };

        // Older container peers can return a consistent but truncated EOF at
        // the link length. Do not publish that prefix as a complete download.
        ensure!(
            !require_target_size || chunk.target_size_verified,
            "peer_file_chunk_read_unsupported: Remote peer '{device_id}' cannot verify the symbolic link target size. Upgrade OpenBitFun on the source device to download this file."
        );
        ensure!(
            chunk.offset == offset,
            "Unexpected peer file offset at {offset}"
        );
        ensure!(
            chunk.chunk_size <= PULL_FILE_CHUNK_BYTES,
            "Peer file chunk exceeds the requested limit"
        );
        match &revision {
            Some(expected) => ensure!(
                expected == &chunk.revision,
                "Remote file revision changed during transfer"
            ),
            None => {
                ensure!(
                    !chunk.revision.trim().is_empty(),
                    "Missing peer file revision"
                );
                revision = Some(chunk.revision);
            }
        }
        check_size(chunk.total_size, max_bytes)?;
        let size = *total.get_or_insert(chunk.total_size);
        ensure!(
            size == chunk.total_size,
            "Remote file size changed during transfer"
        );
        let next = offset
            .checked_add(chunk.chunk_size)
            .context("Peer file offset overflow")?;
        ensure!(
            next <= size && chunk.eof == (next == size),
            "Inconsistent end of peer file at {next} of {size}"
        );
        ensure!(
            next > offset || chunk.eof,
            "Peer file transfer stalled at offset {offset}"
        );
        let bytes = decode_bytes(&chunk.content_base64, chunk.chunk_size)?;
        output.write_all(&bytes).await?;
        hasher.update(&bytes);
        offset = next;
        chunks += 1;
        progress(offset, size)?;
        if chunk.eof {
            break "read_file_chunk";
        }
    };
    output.flush().await?;
    Ok(PeerFilePull {
        size: offset,
        sha256: format!("{:x}", hasher.finalize()),
        transport,
        chunks,
    })
}
