//! Local maintenance for packages already selected and verified by the JBots catalog.
use std::path::Path;

pub(crate) fn supported() -> bool {
    if !crate::jbots::enabled() {
        return false;
    }
    #[cfg(target_os = "linux")]
    return appimage_installer().is_some();
    #[cfg(windows)]
    return super::windows::jbots_supported();
    #[cfg(target_os = "macos")]
    return super::macos::jbots_supported();
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    false
}

pub(crate) async fn install(path: &Path, version: &str, sha256: &str) -> Result<(), String> {
    if !supported() || version.is_empty() || !path.is_absolute() {
        return Err("Manual JBots installation required".into());
    }
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid JBots update digest".into());
    }
    #[cfg(windows)]
    return super::windows::jbots_install(path, version, sha256).await;
    #[cfg(target_os = "linux")]
    return install_appimage(path, version, sha256).await;
    #[cfg(target_os = "macos")]
    return super::macos::jbots_install(path, version, sha256).await;
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    Err("Manual JBots installation required".into())
}

/// Revoke a pending helper if the desktop shell refused to exit. A published
/// AppImage can only be restored by an administrator; never elevate here.
pub(crate) fn cancel_handoff() -> Result<(), String> {
    #[cfg(windows)]
    return super::windows::jbots_cancel_handoff();
    #[cfg(target_os = "linux")]
    if let Some(handoff) = APPIMAGE_HANDOFF
        .lock()
        .map_err(|_| "JBots handoff state is unavailable")?
        .as_mut()
    {
        if let Some(child) = handoff.child.as_mut() {
            super::stop_helper(child).map_err(|error| error.to_string())?;
            handoff.child = None;
            handoff.restart_required.write(&handoff.cache)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
use crate::api::update_api::{InstallationReceipt, RECEIPT_NAME};

#[cfg(target_os = "linux")]
struct AppImageHandoff {
    child: Option<std::process::Child>,
    cache: std::path::PathBuf,
    restart_required: InstallationReceipt,
}

// Keep this state even after cancellation: the installed image has already
// changed, and repeating the publication would back up the wrong version.
#[cfg(target_os = "linux")]
static APPIMAGE_HANDOFF: std::sync::Mutex<Option<AppImageHandoff>> = std::sync::Mutex::new(None);

#[cfg(target_os = "linux")]
const IMAGE: &str = "/opt/JBots/JBots.AppImage";

#[cfg(target_os = "linux")]
fn appimage_installer() -> Option<std::path::PathBuf> {
    use std::{env, fs, os::unix::fs::MetadataExt};

    if env::var_os("APPIMAGE")?.as_os_str() != IMAGE
        || env::var_os("JBOTS_APPIMAGE_PORTABLE").is_some_and(|v| v == "1")
        || !["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .any(|key| env::var_os(key).is_some_and(|v| !v.is_empty()))
        || !Path::new("/usr/bin/pkexec").is_file()
    {
        return None;
    }
    let image = fs::symlink_metadata(IMAGE).ok()?;
    if !image.is_file() || image.uid() != 0 || image.gid() != 0 || image.mode() & 0o7777 != 0o755 {
        return None;
    }
    // Use the running AppDir, not a helper inside an untrusted download.
    let runner = env::current_exe().ok()?;
    let appdir = runner.parent()?.parent()?;
    let installer = appdir.join("install-appimage.sh");
    (runner.ends_with("JBots/openbitfun-nsh")
        && appdir == Path::new(&env::var_os("APPDIR")?)
        && fs::symlink_metadata(&installer).ok()?.is_file())
    .then_some(installer)
}

#[cfg(target_os = "linux")]
fn appimage_backup(stdout: &[u8]) -> Option<&str> {
    let output = std::str::from_utf8(stdout).ok()?;
    output.lines().find_map(|line| {
        let backup = line.strip_prefix("Previous version: ")?;
        let suffix = backup.strip_prefix("/opt/JBots/previous.")?;
        (suffix.len() == 8 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()))
            .then_some(backup)
    })
}

#[cfg(target_os = "linux")]
async fn install_appimage(path: &Path, version: &str, sha256: &str) -> Result<(), String> {
    use openbitfun_services_core::process_manager::{
        create_detached_command, create_tokio_command,
    };

    let lock_error = "JBots handoff state is unavailable";
    if APPIMAGE_HANDOFF.lock().map_err(|_| lock_error)?.is_some() {
        return Err("JBots was already installed; exit and open it manually".into());
    }
    let cache = path.parent().ok_or("Missing update cache")?;
    let installer = appimage_installer().ok_or("JBots installation changed")?;
    let output = create_tokio_command("/bin/bash")
        .arg("-p")
        .arg(installer)
        .arg("--update")
        .arg(path)
        .arg(sha256.to_ascii_lowercase())
        .env_remove("LD_LIBRARY_PATH")
        .current_dir("/")
        .output()
        .await;
    let receipt =
        |success, failure: Option<(&str, &str)>, backup: Option<&str>| InstallationReceipt {
            version: version.into(),
            success,
            error: failure.map(|(_, message)| message.into()),
            reboot_required: false,
            error_code: failure.map(|(code, _)| code.into()),
            backup: backup.map(str::to_owned),
        };
    let output = match output {
        Ok(output) if output.status.success() => output,
        output => {
            let (code, message) = match output {
                Ok(output) if matches!(output.status.code(), Some(126 | 127)) => {
                    ("installFailed", "JBots installation was not authorized")
                }
                Ok(output) if String::from_utf8_lossy(&output.stderr)
                    .contains("JBots rollback incomplete;") => {
                    ("repair", "JBots rollback was incomplete; ask an administrator to inspect /opt/JBots before retrying")
                }
                _ => ("installFailed", "JBots AppImage installation failed"),
            };
            return Err(
                match receipt(false, Some((code, message)), None).write(cache) {
                    Ok(()) => message.into(),
                    Err(error) => format!("{message}; cannot record the result: {error}"),
                },
            );
        }
    };
    let backup = appimage_backup(&output.stdout);
    let restart_required = receipt(
        false,
        Some((
            "restartFailed",
            "JBots was installed but did not restart; exit and open it manually",
        )),
        backup,
    );
    let recovery = match backup {
        Some(backup) => format!("JBots failed to start. Ask an administrator to restore the previous AppImage from {backup}."),
        None => "JBots failed to start. Ask an administrator to inspect the retained backups in /opt/JBots/previous.*.".into(),
    };
    let mut active = APPIMAGE_HANDOFF.lock().map_err(|_| lock_error)?;
    let handoff = active.insert(AppImageHandoff {
        child: None,
        cache: cache.into(),
        restart_required,
    });
    let success = receipt(true, None, backup);
    let failed = receipt(false, Some(("restoreBackup", &recovery)), backup);
    let encode = |receipt: &InstallationReceipt| {
        serde_json::to_string(receipt).map_err(|error| error.to_string())
    };
    // Only the desktop user may launch the installed image. Do not re-use
    // stale AppDir libraries or replay workspace and deep-link arguments.
    let child = create_detached_command("/bin/sh")
        .args(["-c", include_str!("jbots_relaunch.sh"), "jbots-relaunch"])
        .arg(std::process::id().to_string())
        .arg(IMAGE)
        .arg(cache.join(RECEIPT_NAME))
        .arg(encode(&success)?)
        .arg(encode(&failed)?)
        .arg(encode(&handoff.restart_required)?)
        .arg(recovery)
        .env_remove("APPDIR")
        .env_remove("APPIMAGE")
        .env_remove("WEBKIT_EXEC_PATH")
        .env_remove("LD_LIBRARY_PATH")
        .current_dir("/")
        .spawn();
    match child {
        Ok(child) => {
            handoff.child = Some(child);
            Ok(())
        }
        Err(error) => {
            handoff.restart_required.write(cache)?;
            Err(format!(
                "JBots installed; restart the application manually: {error}"
            ))
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn only_installer_backup_paths_are_used_for_recovery_guidance() {
    assert_eq!(
        appimage_backup(
            b"Installed JBots: /opt/JBots/JBots.AppImage
Previous version: /opt/JBots/previous.abCD0123
"
        ),
        Some("/opt/JBots/previous.abCD0123")
    );
    assert_eq!(
        appimage_backup(
            b"Previous version: /opt/JBots/previous.ab/evil
"
        ),
        None
    );
    assert_eq!(
        appimage_backup(
            b"Previous version: /tmp/previous.abCD0123
"
        ),
        None
    );
}
