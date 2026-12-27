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
    return install_appimage(path, sha256).await;
    #[cfg(target_os = "macos")]
    return super::macos::jbots_install(path, version, sha256).await;
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    Err("Manual JBots installation required".into())
}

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
async fn install_appimage(path: &Path, sha256: &str) -> Result<(), String> {
    use openbitfun_services_core::process_manager::{
        create_detached_command, create_tokio_command,
    };

    let installer = appimage_installer().ok_or("JBots installation changed")?;
    let status = create_tokio_command("/bin/bash")
        .arg("-p")
        .arg(installer)
        .arg("--update")
        .arg(path)
        .arg(sha256.to_ascii_lowercase())
        .env_remove("LD_LIBRARY_PATH")
        .current_dir("/")
        .status()
        .await
        .map_err(|error| error.to_string())?;
    if !status.success() {
        return Err(match status.code() {
            Some(126 | 127) => "JBots installation was not authorized",
            _ => "JBots AppImage installation failed",
        }
        .into());
    }
    // Only the desktop user may launch the installed image. Do not re-use
    // stale AppDir libraries or replay workspace and deep-link arguments.
    create_detached_command("/bin/sh")
        .args(["-c", include_str!("jbots_relaunch.sh"), "jbots-relaunch"])
        .arg(std::process::id().to_string())
        .arg(IMAGE)
        .env_remove("APPDIR")
        .env_remove("APPIMAGE")
        .env_remove("WEBKIT_EXEC_PATH")
        .env_remove("LD_LIBRARY_PATH")
        .current_dir("/")
        .spawn()
        .map_err(|_| "JBots installed; restart the application manually")?;
    Ok(())
}
