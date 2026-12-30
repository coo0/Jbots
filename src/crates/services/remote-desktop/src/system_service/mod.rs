//! Native system-level Remote Desktop service (`openbitfun-rd-service`), Windows only.
//!
//! It starts the remote desktop host as LocalSystem inside the requesting user's
//! own session, because a user-level process cannot reach administrator windows,
//! UAC prompts or the lock screen. While Windows has disconnected that session, the
//! host runs at the sign-in screen instead (`follow`). Only the copy of the host stored in the
//! protected service directory is started, only for accounts an administrator
//! approved there, and never with a caller-supplied path.
//! macOS and Linux capture and input run in the interactive user's process.

#[cfg(any(target_os = "windows", test))]
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[cfg(any(target_os = "windows", test))]
mod access;
#[cfg(any(target_os = "windows", test))]
mod follow;
#[cfg(any(target_os = "windows", test))]
mod relay;

#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(target_os = "windows")]
pub(crate) use relay::CLOSE_LINE;

pub const SERVICE_BINARY_BASENAME: &str = if cfg!(windows) {
    "openbitfun-rd-service.exe"
} else {
    "openbitfun-rd-service"
};

/// Local-only JSON-line IPC request sent from OpenBitFun host to the privileged system service.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ServiceRequest {
    Ping,
    /// Start the protected host in the caller's session. The reply is
    /// followed by the host's own JSON lines on the same connection.
    HostDesktop {
        /// The caller handles a `hostMoved` line and another `ready`, which let the
        /// host follow the caller to the sign-in screen and back. Applications
        /// from before that keep a host in their own session only.
        #[serde(default)]
        follow_session: bool,
    },
    /// Withdraw the calling account's approval and end its hosts.
    RevokeDesktop,
}

#[cfg(any(target_os = "windows", test))]
fn service_error(code: &str, error: String) -> String {
    if error.starts_with("unlock_") {
        error
    } else {
        format!("{code}: {error}")
    }
}

/// Local-only JSON-line IPC response returned by the privileged system service.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ServiceResponse {
    pub ok: bool,
    pub error: Option<String>,
    pub as_system: bool,
    pub pid: Option<u32>,
    /// Marks a complete service. The name is from when it also unlocked the screen.
    pub session_bound_unlock: bool,
    pub disconnected_session_unlock: bool,
    /// The service holds its own protected copy of the remote desktop host.
    pub desktop_host: bool,
    /// The calling account was approved to use that host.
    pub desktop_authorized: bool,
    /// The host can follow a disconnected login to the sign-in screen and back.
    pub follows_session: bool,
}

#[cfg(any(target_os = "windows", test))]
impl ServiceResponse {
    pub(crate) fn is_service(&self) -> bool {
        self.ok
            && self.as_system
            && self.session_bound_unlock
            && self.pid.is_some_and(|pid| pid > 0)
    }

    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn supports_desktop(&self) -> bool {
        self.is_service() && self.desktop_host && self.desktop_authorized
    }
}

/// Bound request and reply memory before decoding local IPC. Missing newlines
/// and partial frames (including EOF after a valid-looking prefix) are errors.
#[cfg(any(target_os = "windows", test))]
async fn read_frame<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut R) -> Result<String, String> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    const MAX: usize = 8192;
    let mut line = String::new();
    let bytes = reader
        .take((MAX + 1) as u64)
        .read_line(&mut line)
        .await
        .map_err(|_| "service_ipc_read_failed")?;
    if bytes == 0 || bytes > MAX || !line.ends_with('\n') {
        return Err("invalid_service_frame".into());
    }
    Ok(line)
}

/// Installs and starts the service after one administrator prompt, unless a current
/// one is already running.
#[cfg(target_os = "windows")]
pub async fn ensure_service_installed(username: &str) -> Result<(), String> {
    windows::ensure_installed(username).await
}

/// Entrypoint invoked by `src/bin/openbitfun-rd-service.rs`.
pub fn run_service_cli(args: &[String]) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    return windows::run_cli(args);
    #[cfg(not(target_os = "windows"))]
    {
        let _ = args;
        Err("unlock_unsupported_platform: only Windows needs the remote desktop service".into())
    }
}

/// A locally confirmed install may elevate this executable. Only use the
/// helper shipped next to this application. An already installed daemon is
/// never an upgrade source, nor is the repository currently open in the UI.
#[cfg(target_os = "windows")]
pub fn find_service_binary() -> Option<PathBuf> {
    bundled_service_binary(&crate::binaries::package_entrypoint()?)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn same_executable_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let resolved = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let raw = resolved.to_string_lossy().to_string();
        if cfg!(windows) {
            raw.strip_prefix(r"\\?\")
                .unwrap_or(&raw)
                .to_ascii_lowercase()
        } else {
            raw
        }
    };
    norm(a) == norm(b)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn cleanup_stale_service_files(dir: &Path, basename: &str) {
    let old_prefix = format!("{basename}.old.");
    let new_prefix = format!("{basename}.new.");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name.starts_with(&old_prefix) || name.starts_with(&new_prefix) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn is_retryable_replace_error(err: &std::io::Error) -> bool {
    // Windows ERROR_ACCESS_DENIED (5), ERROR_SHARING_VIOLATION (32), ERROR_LOCK_VIOLATION (33)
    matches!(err.raw_os_error(), Some(5 | 32 | 33))
        || err.kind() == std::io::ErrorKind::PermissionDenied
}

/// Replaces `target_exe` with `source_exe` safely on Windows:
/// 1. Copies `source_exe` into a unique sibling staging file (`<basename>.new.<pid>.<nonce>`).
/// 2. Applies caller-supplied preparation (e.g. strict ACLs) to the staged file before swap.
/// 3. Moves any existing `target_exe` aside (`<basename>.old.<pid>.<attempt>`) — which Windows
///    permits even while a lingering process or antivirus still has the old image mapped — then
///    renames the staged binary into place, rolling back if the final rename fails.
/// 4. Removes the old backup immediately or delegates locked-file cleanup (e.g. delete on reboot).
#[cfg(any(target_os = "windows", test))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn replace_service_binary_staged<FPrep, FRename, FLocked>(
    source_exe: &Path,
    target_exe: &Path,
    basename: &str,
    max_attempts: usize,
    retry_delay: std::time::Duration,
    mut prepare_staged: FPrep,
    mut rename_fn: FRename,
    mut on_locked_backup: FLocked,
) -> Result<(), String>
where
    FPrep: FnMut(&Path) -> Result<(), String>,
    FRename: FnMut(&Path, &Path) -> std::io::Result<()>,
    FLocked: FnMut(&Path),
{
    let target_dir = target_exe.parent().ok_or_else(|| {
        format!(
            "service target path has no parent directory: {}",
            target_exe.display()
        )
    })?;
    cleanup_stale_service_files(target_dir, basename);

    let pid = std::process::id();
    let nonce = uuid::Uuid::new_v4().simple();
    let staged_new = target_dir.join(format!("{basename}.new.{pid}.{nonce}"));
    std::fs::copy(source_exe, &staged_new).map_err(|e| {
        let _ = std::fs::remove_file(&staged_new);
        format!(
            "failed to stage service binary to {}: {e}",
            staged_new.display()
        )
    })?;

    if let Err(err) = prepare_staged(&staged_new) {
        let _ = std::fs::remove_file(&staged_new);
        return Err(err);
    }

    let attempts = max_attempts.max(1);
    let mut last_err: Option<std::io::Error> = None;

    for attempt in 0..attempts {
        let mut backup_path: Option<PathBuf> = None;
        if target_exe.exists() {
            let candidate = target_dir.join(format!("{basename}.old.{pid}.{nonce}.{attempt}"));
            match rename_fn(target_exe, &candidate) {
                Ok(()) => backup_path = Some(candidate),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    if is_retryable_replace_error(&err) && attempt + 1 < attempts {
                        last_err = Some(err);
                        if !retry_delay.is_zero() {
                            std::thread::sleep(retry_delay);
                        }
                        continue;
                    }
                    let _ = std::fs::remove_file(&staged_new);
                    return Err(format!(
                        "failed to move existing service binary {} aside: {err}",
                        target_exe.display()
                    ));
                }
            }
        }

        match rename_fn(&staged_new, target_exe) {
            Ok(()) => {
                if let Some(backup) = backup_path {
                    if std::fs::remove_file(&backup).is_err() {
                        on_locked_backup(&backup);
                    }
                }
                return Ok(());
            }
            Err(err) => {
                if let Some(backup) = backup_path {
                    let _ = rename_fn(&backup, target_exe);
                }
                if is_retryable_replace_error(&err) && attempt + 1 < attempts {
                    last_err = Some(err);
                    if !retry_delay.is_zero() {
                        std::thread::sleep(retry_delay);
                    }
                    continue;
                }
                let _ = std::fs::remove_file(&staged_new);
                return Err(format!(
                    "failed to move staged service binary to {}: {err}",
                    target_exe.display()
                ));
            }
        }
    }

    let _ = std::fs::remove_file(&staged_new);
    Err(format!(
        "failed to copy service binary to {}: {}",
        target_exe.display(),
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "file remained locked after retries".to_string())
    ))
}

#[cfg(any(target_os = "windows", test))]
fn bundled_service_binary(executable: &Path) -> Option<PathBuf> {
    let dir = executable.parent()?;
    #[cfg(debug_assertions)]
    let dir = if dir.ends_with("deps") || dir.ends_with("examples") {
        dir.parent()?
    } else {
        dir
    };
    // The desktop app keeps the helper next to itself, the CLI in its media unit.
    [
        dir.to_path_buf(),
        dir.join(crate::binaries::RUSTDESK_UNIT_DIR),
    ]
    .map(|dir| dir.join(SERVICE_BINARY_BASENAME))
    .into_iter()
    // Unlike development media assets, this helper can request elevation.
    .find(|helper| crate::binaries::packaged_executable(helper, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_upgrade_requires_the_packaged_sibling() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("app");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("OpenBitFun");
        let helper = dir.join(SERVICE_BINARY_BASENAME);
        let other = temp.path().join(SERVICE_BINARY_BASENAME);
        std::fs::write(&other, b"older helper").unwrap();
        assert!(bundled_service_binary(&exe).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, &helper).unwrap();
            assert!(bundled_service_binary(&exe).is_none());
            std::fs::remove_file(&helper).unwrap();
        }
        std::fs::write(&helper, b"current helper").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let unit = dir.join(crate::binaries::RUSTDESK_UNIT_DIR);
        std::fs::create_dir_all(&unit).unwrap();
        let cli_helper = unit.join(SERVICE_BINARY_BASENAME);
        std::fs::copy(&helper, &cli_helper).unwrap();
        assert_eq!(bundled_service_binary(&exe), Some(helper.clone()));
        std::fs::remove_file(&helper).unwrap();
        assert_eq!(bundled_service_binary(&exe), Some(cli_helper));
    }

    #[test]
    fn a_known_code_is_kept_and_other_errors_get_one() {
        assert_eq!(
            service_error("unlock_windows_setup_required", "unlock_disabled".into()),
            "unlock_disabled"
        );
        assert_eq!(
            service_error("rustdesk_spawn_failed", "offline".into()),
            "rustdesk_spawn_failed: offline"
        );
    }

    #[test]
    fn an_unlock_request_of_an_older_client_is_unknown() {
        let request = r#"{"op":"unlock","username":"fixture","password":"sample"}"#;
        assert!(serde_json::from_str::<ServiceRequest>(request).is_err());
    }

    #[test]
    fn applications_and_services_of_either_version_understand_each_other() {
        // An application from before the host could follow the login.
        assert!(matches!(
            serde_json::from_str(r#"{"op":"host_desktop"}"#).unwrap(),
            ServiceRequest::HostDesktop {
                follow_session: false
            }
        ));
        let request = ServiceRequest::HostDesktop {
            follow_session: true,
        };
        let line = serde_json::to_string(&request).unwrap();
        assert_eq!(line, r#"{"op":"host_desktop","follow_session":true}"#);
        /// The request as such a service reads it.
        #[derive(Deserialize)]
        #[serde(tag = "op", rename_all = "snake_case")]
        enum Older {
            HostDesktop,
        }
        let Older::HostDesktop = serde_json::from_str(&line).unwrap();
        let service: ServiceResponse =
            serde_json::from_str(r#"{"ok":true,"desktopHost":true}"#).unwrap();
        assert!(!service.follows_session);
    }

    #[test]
    fn older_service_is_updated_before_it_hosts_a_desktop() {
        let mut old: ServiceResponse =
            serde_json::from_str(r#"{"ok":true,"asSystem":true,"pid":78}"#).unwrap();
        assert!(!old.is_service());
        old.session_bound_unlock = true;
        assert!(old.is_service());
        assert!(
            !old.supports_desktop(),
            "a service from before desktop hosting must be updated first"
        );
        old.desktop_host = true;
        assert!(!old.supports_desktop(), "the account was never approved");
        old.desktop_authorized = true;
        assert!(old.supports_desktop());
        old.as_system = false;
        assert!(!old.is_service() && !old.supports_desktop());
    }

    #[tokio::test]
    async fn ipc_rejects_overlong_or_partial_frames() {
        let mut input: &[u8] = b"test\npartial";
        assert_eq!(read_frame(&mut input).await.unwrap(), "test\n");
        assert!(read_frame(&mut input).await.is_err());
        let oversized = "x".repeat(8192) + "\n";
        assert!(read_frame(&mut oversized.as_bytes()).await.is_err());
    }

    #[test]
    fn staged_service_replace_handles_fresh_upgrade_stale_cleanup_retries_and_rollback() {
        let temp = tempfile::tempdir().unwrap();
        let src_dir = temp.path().join("src");
        let dst_dir = temp.path().join("dst");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&dst_dir).unwrap();

        let src = src_dir.join(SERVICE_BINARY_BASENAME);
        let target = dst_dir.join(SERVICE_BINARY_BASENAME);
        std::fs::write(&src, b"v1-binary").unwrap();

        // 1. Fresh install stages, runs prepare_staged, and swaps into target.
        let mut prepared = false;
        replace_service_binary_staged(
            &src,
            &target,
            SERVICE_BINARY_BASENAME,
            3,
            std::time::Duration::ZERO,
            |staged| {
                assert!(staged.exists());
                prepared = true;
                Ok(())
            },
            |from, to| std::fs::rename(from, to),
            |_| panic!("fresh install should not leave locked backup"),
        )
        .unwrap();
        assert!(prepared);
        assert_eq!(std::fs::read(&target).unwrap(), b"v1-binary");

        // 2. Upgrade cleans stale debris and recovers from transient sharing violations.
        let stale_old = dst_dir.join(format!("{SERVICE_BINARY_BASENAME}.old.999"));
        let stale_new = dst_dir.join(format!("{SERVICE_BINARY_BASENAME}.new.999"));
        std::fs::write(&stale_old, b"stale").unwrap();
        std::fs::write(&stale_new, b"stale").unwrap();
        std::fs::write(&src, b"v2-binary").unwrap();

        let mut fail_once = true;
        replace_service_binary_staged(
            &src,
            &target,
            SERVICE_BINARY_BASENAME,
            4,
            std::time::Duration::ZERO,
            |_| Ok(()),
            |from, to| {
                if fail_once && from == target {
                    fail_once = false;
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "simulated sharing violation",
                    ));
                }
                std::fs::rename(from, to)
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"v2-binary");
        assert!(!stale_old.exists());
        assert!(!stale_new.exists());

        // 3. Permanent swap failure rolls back backup to target_exe and removes staged file.
        std::fs::write(&src, b"v3-binary").unwrap();
        let err = replace_service_binary_staged(
            &src,
            &target,
            SERVICE_BINARY_BASENAME,
            2,
            std::time::Duration::ZERO,
            |_| Ok(()),
            |from, to| {
                if to == target && from.to_string_lossy().contains(".new.") {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "simulated permanent lock",
                    ));
                }
                std::fs::rename(from, to)
            },
            |_| {},
        )
        .unwrap_err();
        assert!(err.contains("failed to move staged service binary"));
        assert_eq!(std::fs::read(&target).unwrap(), b"v2-binary");
        assert!(same_executable_path(&target, &target));
        assert!(!same_executable_path(&src, &target));
    }
}
