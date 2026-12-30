//! Discovery and packaging verification for the standalone `openbitfun-rustdesk`
//! sidecar (`AGPL-3.0-only`, shipped alongside its `LICENCE` and `NOTICES.txt`
//! pointing to `https://github.com/bobleer/rustdesk`).

use std::path::{Path, PathBuf};

/// Relative directory inside CLI archives holding the sidecar unit.
pub const RUSTDESK_UNIT_DIR: &str = "resources/openbitfun-rustdesk";

/// Platform executable name for the RustDesk sidecar binary.
pub fn rustdesk_binary_name() -> String {
    format!("openbitfun-rustdesk{}", std::env::consts::EXE_SUFFIX)
}

/// Relative path inside the `openbitfun-rustdesk` package pointing to the native
/// OpenBitFun Remote Desktop (`openbitfun-rd`) Flutter desktop client executable.
pub fn rustdesk_client_relpath() -> &'static str {
    if cfg!(target_os = "macos") {
        "client/openbitfun-rd.app/Contents/MacOS/openbitfun-rd"
    } else if cfg!(windows) {
        "client/openbitfun-rd.exe"
    } else {
        "client/openbitfun-rd"
    }
}

fn legacy_rustdesk_client_relpath() -> &'static str {
    if cfg!(target_os = "macos") {
        "client/RustDesk.app/Contents/MacOS/RustDesk"
    } else if cfg!(windows) {
        "client/rustdesk.exe"
    } else {
        "client/rustdesk"
    }
}

/// The sidecar and the notices that accompany every copy of it.
#[cfg(feature = "host")]
pub(crate) fn sidecar_files() -> Vec<PathBuf> {
    vec![
        PathBuf::from(rustdesk_binary_name()),
        PathBuf::from("LICENCE"),
        PathBuf::from("NOTICES.txt"),
    ]
}

/// Files retained as one unit by the CLI archive installer and self-updater.
/// Windows hosts through the service, so the CLI ships its installer as well.
#[cfg(feature = "host")]
pub fn stream_package_files() -> Vec<PathBuf> {
    let mut files = sidecar_files();
    if cfg!(windows) {
        files.push(PathBuf::from(
            crate::system_service::SERVICE_BINARY_BASENAME,
        ));
    }
    files
}

/// Inspect entries below a trusted installation root. A packaged sidecar or
/// notice file cannot redirect via a symlink or Windows reparse point.
#[cfg(feature = "host")]
pub fn stream_package_entry(path: &Path) -> std::io::Result<std::fs::Metadata> {
    let entry = std::fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let redirected = {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        entry.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    };
    #[cfg(not(windows))]
    let redirected = entry.is_symlink();
    if redirected {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "redirected remote desktop package entry",
        ));
    }
    Ok(entry)
}

#[cfg(all(feature = "host", any(windows, test)))]
fn media_entry(path: &Path, development: bool) -> Option<std::fs::Metadata> {
    if development {
        std::fs::metadata(path).ok()
    } else {
        stream_package_entry(path).ok()
    }
}

#[cfg(all(feature = "host", any(windows, test)))]
pub(crate) fn packaged_executable(path: &Path, development: bool) -> bool {
    media_entry(path, development).is_some_and(|entry| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if entry.permissions().mode() & 0o111 == 0 {
                return false;
            }
        }
        entry.is_file() && entry.len() != 0
    })
}

/// Resolve symlinked AppRun or macOS launchers before locating packaged siblings.
pub(crate) fn package_entrypoint() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?;
    if path.is_symlink() {
        path.canonicalize().ok()
    } else {
        Some(path)
    }
}

fn is_executable_file(path: &Path, development: bool) -> bool {
    let meta = if development {
        std::fs::metadata(path).ok()
    } else {
        let entry = std::fs::symlink_metadata(path).ok();
        entry.filter(|m| {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                m.file_attributes() & 0x0400 == 0
            }
            #[cfg(not(windows))]
            {
                !m.is_symlink()
            }
        })
    };
    meta.is_some_and(|entry| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if entry.permissions().mode() & 0o111 == 0 {
                return false;
            }
        }
        entry.is_file() && entry.len() != 0
    })
}

/// Resolved executable and working directory for the RustDesk sidecar binary.
#[derive(Debug, Clone)]
pub struct ResolvedBinary {
    pub executable: PathBuf,
    pub work_dir: PathBuf,
}

fn as_resolved(path: PathBuf, development: bool) -> Option<ResolvedBinary> {
    if is_executable_file(&path, development) {
        let work_dir = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        Some(ResolvedBinary {
            executable: path,
            work_dir,
        })
    } else {
        None
    }
}

/// Locates the `openbitfun-rustdesk` sidecar binary.
///
/// Search order:
/// 1. Explicit developer / test override `OPENBITFUN_RUSTDESK_BIN`
/// 2. Packaged app helpers / resources / CLI unit (`resources/openbitfun-rustdesk/`,
///    `<app-dir>/remote-desktop/rustdesk/`, `Contents/Helpers/openbitfun-rustdesk`,
///    and legacy `Contents/Resources/remote-desktop/rustdesk/`)
/// 3. User-provisioned cache (`OPENBITFUN_REMOTE_DESKTOP_DIR/rustdesk/`,
///    `~/.openbitfun/remote-desktop/rustdesk/`, local app data)
/// 4. In debug builds only, local sibling fork checkout `../rustdesk/target/{release,debug}/`
pub fn find_rustdesk_binary() -> Option<ResolvedBinary> {
    let name = rustdesk_binary_name();

    // 1. Explicit override (e.g. local dev or integration test).
    if let Ok(override_path) = std::env::var("OPENBITFUN_RUSTDESK_BIN") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            if let Some(found) = as_resolved(PathBuf::from(trimmed), true) {
                return Some(found);
            }
        }
    }

    // 2. Packaged siblings (CLI unit & Desktop app bundle).
    if let Some(found) = packaged_sibling(&name) {
        return Some(found);
    }

    // 3. Provisioned user cache (`pnpm run remote-desktop:install`).
    for root in cache_roots() {
        for cand in [
            root.join("rustdesk").join(&name),
            root.join("rustdesk")
                .join("openbitfun-rustdesk")
                .join(&name),
            root.join(&name),
        ] {
            if let Some(found) = as_resolved(cand, true) {
                return Some(found);
            }
        }
    }

    // 4. Local sibling RustDesk fork checkout in debug builds.
    #[cfg(debug_assertions)]
    {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../..");
        for profile in ["release", "debug"] {
            let cand = repo_root
                .join("rustdesk")
                .join("target")
                .join(profile)
                .join(&name);
            if let Some(found) = as_resolved(cand, true) {
                return Some(found);
            }
        }
    }

    None
}

/// The sidecar shipped with this application. Windows copies it to a protected
/// directory and runs it there as LocalSystem, so an environment override or a
/// user's download cache is never a source outside debug builds.
#[cfg(all(windows, feature = "host"))]
pub(crate) fn packaged_rustdesk_binary() -> Option<ResolvedBinary> {
    let found = packaged_sibling(&rustdesk_binary_name());
    #[cfg(debug_assertions)]
    let found = found.or_else(find_rustdesk_binary);
    found
}

fn packaged_sibling(name: &str) -> Option<ResolvedBinary> {
    let dev = cfg!(debug_assertions);
    if let Some(exe) = package_entrypoint() {
        if let Some(dir) = exe.parent() {
            let cli_unit = dir.join(RUSTDESK_UNIT_DIR).join(name);
            if let Some(found) = as_resolved(cli_unit, dev) {
                return Some(found);
            }
            for cand in [
                dir.join("remote-desktop").join("rustdesk").join(name),
                dir.join(name),
            ] {
                if let Some(found) = as_resolved(cand, dev) {
                    return Some(found);
                }
            }
            if let Some(parent) = dir.parent() {
                for cand in [
                    parent.join("Helpers").join(name),
                    parent
                        .join("Resources")
                        .join("remote-desktop")
                        .join("rustdesk")
                        .join(name),
                ] {
                    if let Some(found) = as_resolved(cand, dev) {
                        return Some(found);
                    }
                }
            }
        }
    }
    None
}

/// Locates the native `openbitfun-rd` Flutter desktop client executable (`client/...`)
/// shipped alongside `openbitfun-rustdesk`.
///
/// Search order:
/// 1. Explicit developer / test override `OPENBITFUN_RUSTDESK_CLIENT_BIN`
/// 2. Packaged desktop app helpers / resources (`<app-dir>/remote-desktop/rustdesk/client/...`,
///    `Contents/Helpers/openbitfun-rd.app/Contents/MacOS/openbitfun-rd`, and legacy
///    `Contents/Resources/remote-desktop/rustdesk/client/...`)
/// 3. User-provisioned cache (`OPENBITFUN_REMOTE_DESKTOP_DIR/rustdesk/client/...`,
///    `~/.openbitfun/remote-desktop/rustdesk/client/...`, local app data)
/// 4. In debug builds only, local sibling fork Flutter release output `../rustdesk/flutter/build/...`
pub fn find_rustdesk_client() -> Option<ResolvedBinary> {
    let rels = [rustdesk_client_relpath(), legacy_rustdesk_client_relpath()];
    let dev = cfg!(debug_assertions);

    if let Ok(override_path) = std::env::var("OPENBITFUN_RUSTDESK_CLIENT_BIN") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            if let Some(found) = as_resolved(PathBuf::from(trimmed), true) {
                return Some(found);
            }
        }
    }

    if let Some(exe) = package_entrypoint() {
        if let Some(dir) = exe.parent() {
            for rel in rels {
                for cand in [
                    dir.join("remote-desktop").join("rustdesk").join(rel),
                    dir.join(RUSTDESK_UNIT_DIR).join(rel),
                ] {
                    if let Some(found) = as_resolved(cand, dev) {
                        return Some(found);
                    }
                }
            }
            if let Some(parent) = dir.parent() {
                #[cfg(target_os = "macos")]
                for (bundle, bin) in [
                    ("openbitfun-rd.app", "openbitfun-rd"),
                    ("RustDesk.app", "RustDesk"),
                ] {
                    let mac_helper = parent
                        .join("Helpers")
                        .join(bundle)
                        .join("Contents")
                        .join("MacOS")
                        .join(bin);
                    if let Some(found) = as_resolved(mac_helper, dev) {
                        return Some(found);
                    }
                }
                for rel in rels {
                    let mac_res = parent
                        .join("Resources")
                        .join("remote-desktop")
                        .join("rustdesk")
                        .join(rel);
                    if let Some(found) = as_resolved(mac_res, dev) {
                        return Some(found);
                    }
                }
            }
        }
    }

    for root in cache_roots() {
        for rel in rels {
            for cand in [
                root.join("rustdesk").join(rel),
                root.join("rustdesk").join("openbitfun-rustdesk").join(rel),
                root.join(rel),
            ] {
                if let Some(found) = as_resolved(cand, true) {
                    return Some(found);
                }
            }
        }
    }

    #[cfg(debug_assertions)]
    {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../..");
        let build_root = repo_root.join("rustdesk").join("flutter").join("build");
        #[cfg(target_os = "macos")]
        let candidates = [
            build_root.join(
                "macos/Build/Products/Release/openbitfun-rd.app/Contents/MacOS/openbitfun-rd",
            ),
            build_root.join("macos/Build/Products/Release/RustDesk.app/Contents/MacOS/RustDesk"),
        ];
        #[cfg(windows)]
        let candidates = [
            build_root.join("windows/x64/runner/Release/openbitfun-rd.exe"),
            build_root.join("windows/arm64/runner/Release/openbitfun-rd.exe"),
            build_root.join("windows/x64/runner/Release/rustdesk.exe"),
            build_root.join("windows/arm64/runner/Release/rustdesk.exe"),
        ];
        #[cfg(all(unix, not(target_os = "macos")))]
        let candidates = [
            build_root.join("linux/x64/release/bundle/openbitfun-rd"),
            build_root.join("linux/arm64/release/bundle/openbitfun-rd"),
            build_root.join("linux/x64/release/bundle/rustdesk"),
            build_root.join("linux/arm64/release/bundle/rustdesk"),
        ];
        for cand in candidates {
            if let Some(found) = as_resolved(cand, true) {
                return Some(found);
            }
        }
    }

    None
}

fn cache_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(env_dir) = std::env::var("OPENBITFUN_REMOTE_DESKTOP_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            roots.push(PathBuf::from(trimmed));
        }
    }
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join(".openbitfun").join("remote-desktop"));
    }
    if let Some(data_dir) = dirs::data_local_dir() {
        roots.push(data_dir.join("OpenBitFun").join("remote-desktop"));
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "host")]
    #[test]
    fn packaged_files_include_binary_notices_and_the_windows_service() {
        let mut expected = vec![
            rustdesk_binary_name(),
            "LICENCE".into(),
            "NOTICES.txt".into(),
        ];
        if cfg!(windows) {
            expected.push("openbitfun-rd-service.exe".into());
        }
        let expected: Vec<_> = expected.into_iter().map(PathBuf::from).collect();
        assert_eq!(stream_package_files(), expected);
    }

    #[cfg(all(unix, feature = "host"))]
    #[test]
    fn stream_package_entry_rejects_symlinks() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        let link = tmp.path().join("link");
        std::fs::write(&real, b"bin").unwrap();
        symlink(&real, &link).unwrap();
        assert!(stream_package_entry(&real).is_ok());
        assert!(stream_package_entry(&link).is_err());
    }

    #[test]
    fn client_relpath_matches_target_os() {
        let rel = rustdesk_client_relpath();
        assert!(rel.starts_with("client/"));
        #[cfg(target_os = "macos")]
        assert!(rel.ends_with("openbitfun-rd.app/Contents/MacOS/openbitfun-rd"));
        #[cfg(windows)]
        assert!(rel.ends_with("openbitfun-rd.exe"));
        #[cfg(all(unix, not(target_os = "macos")))]
        assert!(rel.ends_with("openbitfun-rd"));
    }
}
