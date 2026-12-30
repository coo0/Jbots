//! What a guide needs to know while the user adds a file to a privacy list of
//! macOS System Settings. Nothing here prompts or changes a grant.

use std::ffi::{c_char, c_void, CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use openbitfun_agent_tools::computer_use_host::ComputerUseImageGlobalBounds;
use openbitfun_agent_tools::computer_use_permissions::ComputerPermissionKind as Kind;
use openbitfun_services_core::process_manager::create_tokio_command;

const SETTINGS_BUNDLE_ID: &str = "com.apple.systempreferences";

/// macOS attributes a process's access to the program that started it: the app
/// itself when opened from Finder, a terminal or an editor when it was run
/// there. Only a grant for that program has an effect.
fn responsible_pid(own: i32) -> i32 {
    type ResponsiblePidFn = unsafe extern "C" fn(i32) -> i32;
    // SAFETY: a lookup of a constant, NUL-terminated name in loaded images.
    let symbol: *mut c_void = unsafe {
        libc::dlsym(
            libc::RTLD_DEFAULT,
            c"responsibility_get_pid_responsible_for_pid".as_ptr(),
        )
    };
    if symbol.is_null() {
        return own;
    }
    // SAFETY: the libSystem function takes a pid and returns a pid or -1.
    let responsible = unsafe {
        let query: ResponsiblePidFn = std::mem::transmute(symbol);
        query(own)
    };
    if responsible > 0 {
        responsible
    } else {
        own
    }
}

fn executable_of(pid: i32) -> Option<PathBuf> {
    let mut buffer: Vec<c_char> = vec![0; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer holds the length passed for it.
    let length = unsafe {
        libc::proc_pidpath(
            pid,
            buffer.as_mut_ptr().cast(),
            libc::PROC_PIDPATHINFO_MAXSIZE as u32,
        )
    };
    if length <= 0 {
        return None;
    }
    // SAFETY: proc_pidpath wrote a NUL-terminated path.
    let path = unsafe { CStr::from_ptr(buffer.as_ptr()) };
    Some(PathBuf::from(OsStr::from_bytes(path.to_bytes())))
}

/// The bundle when `executable` is the main program of one, else the file.
fn listed_file(executable: &Path) -> PathBuf {
    let bundle = executable
        .parent()
        .filter(|dir| dir.ends_with("Contents/MacOS"))
        .and_then(|dir| dir.parent()?.parent())
        .filter(|bundle| bundle.extension().is_some_and(|ext| ext == "app"));
    bundle.unwrap_or(executable).to_path_buf()
}

/// The file the user has to add for this process.
pub fn file_to_grant() -> Option<PathBuf> {
    file_to_grant_for(std::process::id()).or_else(|| std::env::current_exe().ok())
}

/// The file the user has to add for another process of this user.
pub fn file_to_grant_for(pid: u32) -> Option<PathBuf> {
    let executable = executable_of(responsible_pid(i32::try_from(pid).ok()?))?;
    Some(listed_file(&executable))
}

/// Whether this process has the access. A passive query.
pub fn is_granted(kind: Kind) -> bool {
    super::permissions::macos::granted(kind)
}

/// Opens the list of `kind` in System Settings.
pub async fn open_settings(kind: Kind) -> Result<(), String> {
    let status = create_tokio_command("/usr/bin/open")
        .arg(super::permissions::macos::settings_url(kind))
        .status()
        .await
        .map_err(|error| format!("system_settings_unavailable: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("system_settings_unavailable: {status}"))
    }
}

/// Where System Settings is on the screen. Needs no permission.
pub fn settings_window() -> Option<ComputerUseImageGlobalBounds> {
    super::macos_list_apps::list_windows()
        .ok()?
        .into_iter()
        .filter(|window| {
            window.bundle_id.as_deref() == Some(SETTINGS_BUNDLE_ID)
                && window.is_on_screen == Some(true)
        })
        .filter_map(|window| window.bounds)
        .max_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_is_listed_only_for_its_main_program() {
        for (executable, listed) in [
            (
                "/Applications/OpenBitFun.app/Contents/MacOS/openbitfun-nsh",
                "/Applications/OpenBitFun.app",
            ),
            (
                "/Applications/Editor.app/Contents/Resources/helpers/node",
                "/Applications/Editor.app/Contents/Resources/helpers/node",
            ),
            (
                "/Applications/A.app/Contents/Helpers/B.app/Contents/MacOS/b",
                "/Applications/A.app/Contents/Helpers/B.app",
            ),
            ("/usr/local/bin/openbitfun", "/usr/local/bin/openbitfun"),
            ("/tmp/x/Contents/MacOS/y", "/tmp/x/Contents/MacOS/y"),
        ] {
            assert_eq!(listed_file(Path::new(executable)), Path::new(listed));
        }
    }

    #[test]
    fn the_file_to_grant_exists() {
        let file = file_to_grant().expect("a running process has an executable");
        assert!(file.exists(), "{}", file.display());
        assert_eq!(file_to_grant_for(std::process::id()), Some(file));
        assert_eq!(file_to_grant_for(u32::MAX), None);
    }
}
