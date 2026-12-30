//! Host-local remote desktop access ("允许被远程桌面控制").
//!
//! One local switch decides whether other devices can open this desktop. It
//! covers viewing, input and the lock screen and, on Windows, the LocalSystem
//! host that reaches administrator windows, UAC prompts and the lock screen.
//! The file names below predate this scope and stay unchanged for upgrades.
//!
//! Security & privacy invariants:
//! - Off by default. Turning it on is an explicit action on THIS device. macOS and
//!   Linux check the password of the signed-in OS account. Windows asks an
//!   administrator, because it cannot check a Windows Hello PIN.
//! - The password is checked once and never stored, logged or sent anywhere.
//! - A locked screen is never unlocked for the controller. The person there types
//!   the password at the lock screen, like at the device itself.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use openbitfun_product_domains::remote_desktop::{
    RemoteDesktopSetUnlockRequest, RemoteDesktopUnlockStatusResponse,
};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "macos")]
use macos as platform;

#[cfg(target_os = "windows")]
pub(crate) mod windows;
#[cfg(target_os = "windows")]
use windows as platform;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod platform {
    pub fn is_supported() -> bool {
        false
    }
    pub fn current_username() -> String {
        String::new()
    }
    pub(super) fn screen_state() -> super::ScreenState {
        super::ScreenState::Unavailable
    }
    pub fn verify_local_password(_username: &str, _password: &str) -> Result<(), String> {
        Err(
            "unlock_unsupported_platform: remote desktop access is not supported on this OS"
                .to_string(),
        )
    }
    pub async fn setup_reason() -> Option<String> {
        Some("unlock_unsupported_platform".to_string())
    }
    pub(super) fn lock_screen_reachable() -> bool {
        false
    }
}

const ENABLED_MARKER_FILE: &str = "device_identity.remote-unlock-enabled";

/// Earlier versions kept the login password for automatic unlock.
const SAVED_PASSWORD_FILES: [&str; 3] = [
    "remote_unlock.vault",
    "remote_unlock.key",
    "device_identity.remote-unlock-paused",
];

pub(crate) const ACCESS_DISABLED: &str = "remote_desktop_access_disabled";

/// Another account is signed in at the screen of a Windows host.
pub(crate) const SCREEN_IN_USE: &str = "remote_desktop_screen_in_use";

/// Only a confirmed lock of this account counts as one. An inactive session or
/// an unknown desktop belongs to nobody the switch could speak for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScreenState {
    Available,
    Locked,
    /// The user's own session shows a UAC prompt. Windows only.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    Consent,
    /// The login is disconnected and the screen belongs to another account.
    /// Windows only.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    InUse,
    Unavailable,
}

impl ScreenState {
    fn is_locked(self) -> Result<bool, String> {
        match self {
            Self::Available | Self::Consent => Ok(false),
            Self::Locked => Ok(true),
            Self::InUse => Err(SCREEN_IN_USE.into()),
            Self::Unavailable => {
                Err("unlock_not_confirmed: interactive session unavailable".into())
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn username_for_uid(uid: libc::uid_t) -> Option<String> {
    // getpwuid shares storage across threads. The login name comes from the OS
    // account database, not a caller-controlled USER or LOGNAME environment.
    let mut storage = vec![0u8; 16384];
    let mut record = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    // SAFETY: getpwuid_r populates record with pointers into storage. Both
    // remain alive until the name has been copied.
    unsafe {
        if libc::getpwuid_r(
            uid,
            record.as_mut_ptr(),
            storage.as_mut_ptr().cast(),
            storage.len(),
            &mut result,
        ) != 0
            || result.is_null()
            || (*result).pw_name.is_null()
        {
            return None;
        }
        std::ffi::CStr::from_ptr((*result).pw_name)
            .to_str()
            .ok()
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
    }
}

fn check_account(username: &str, current: &str) -> Result<(), String> {
    if current.is_empty()
        || !(username == current || (cfg!(windows) && username.eq_ignore_ascii_case(current)))
    {
        return Err("unlock_invalid_username: only the current OS account can opt in".into());
    }
    Ok(())
}

pub(crate) fn check_password(password: &str) -> Result<(), String> {
    // Never hand a truncated password or control characters to the OS.
    if password.is_empty() || password.len() > 1024 || password.contains(['\0', '\r', '\n']) {
        return Err("unlock_password_required: enter a valid local login password".into());
    }
    Ok(())
}

/// Revalidate the original controller immediately before issuing an OS lock.
/// A successful lock can itself retire that session while awaiting confirmation.
fn require_lock_session(allowed: &(dyn Fn() -> bool + Send + Sync)) -> Result<(), String> {
    if allowed() {
        Ok(())
    } else {
        Err("lock_session_changed".into())
    }
}

/// The local opt-in, its password check, and the lock state of this desktop.
pub struct RemoteUnlockManager {
    home: Option<PathBuf>,
    revision: AtomicU64,
    commit: Mutex<()>,
    #[cfg(test)]
    pub(crate) screen_override: Option<std::sync::Arc<dyn Fn() -> ScreenState + Send + Sync>>,
    #[cfg(test)]
    pub(crate) lock_screen_hidden: bool,
}

impl Default for RemoteUnlockManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Held for one change of the switch or the lock. Released explicitly: a child process that is just
/// starting can briefly share the open file, and closing it here would not suffice.
struct AttemptLock(std::fs::File);

impl Drop for AttemptLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

impl RemoteUnlockManager {
    pub fn new() -> Self {
        Self::with_home(resolve_unlock_home_dir(
            std::env::var("OPENBITFUN_DEVICE_IDENTITY_PATH")
                .ok()
                .as_deref(),
            std::env::var_os("OPENBITFUN_HOME").map(PathBuf::from),
            std::env::var_os("OPENBITFUN_E2E_HOME").map(PathBuf::from),
            dirs::home_dir(),
        ))
    }

    pub fn with_dir(root_dir: PathBuf) -> Self {
        Self::with_home(Some(root_dir))
    }

    fn with_home(home: Option<PathBuf>) -> Self {
        Self {
            home,
            revision: AtomicU64::new(0),
            commit: Mutex::new(()),
            #[cfg(test)]
            screen_override: None,
            #[cfg(test)]
            lock_screen_hidden: false,
        }
    }

    fn dir(&self) -> Result<&Path, String> {
        self.home
            .as_deref()
            .ok_or_else(|| "unlock_auth_failed: device home unavailable".into())
    }

    fn marker_path(&self) -> Result<PathBuf, String> {
        Ok(self.dir()?.join(ENABLED_MARKER_FILE))
    }

    /// Deletes what an earlier version saved for automatic unlock. The switch
    /// itself stays as the user left it.
    fn forget_saved_password(&self) {
        let Ok(dir) = self.dir() else { return };
        for name in SAVED_PASSWORD_FILES {
            if let Err(error) = remove_marker(&dir.join(name)) {
                log::warn!("Could not delete {name} of an earlier version: {error}");
            }
        }
    }

    /// Returns `true` when the user allowed remote desktop locally on this device
    /// (default: `false`). Read from disk because a CLI and a desktop host share it.
    pub fn is_enabled(&self) -> bool {
        self.marker_path().is_ok_and(|path| marker_set(&path))
    }

    /// Whether a session opened now shows the lock screen and can type there.
    pub(crate) fn lock_screen_reachable(&self) -> bool {
        #[cfg(test)]
        if self.screen_override.is_some() {
            return !self.lock_screen_hidden;
        }
        platform::lock_screen_reachable()
    }

    fn current_username(&self) -> String {
        // An injected session must not depend on who is logged into the
        // test runner, or on any interactive user being present at all.
        #[cfg(test)]
        if self.screen_override.is_some() {
            return "remote-qa".into();
        }
        platform::current_username()
    }

    async fn setup_reason(&self) -> Option<String> {
        #[cfg(test)]
        if self.screen_override.is_some() {
            return None;
        }
        platform::setup_reason().await
    }

    async fn update_available(&self) -> bool {
        #[cfg(target_os = "windows")]
        let available = !self.is_fixture() && platform::update_available().await;
        #[cfg(not(target_os = "windows"))]
        let available = false;
        available
    }

    /// Best effort: the local marker is already gone, so this application no
    /// longer opens sessions whatever the service answers.
    async fn revoke_access(&self) {
        #[cfg(target_os = "windows")]
        if !self.is_fixture() {
            if let Err(error) = platform::revoke_access().await {
                log::warn!("The remote desktop service kept this account's approval: {error}");
            }
        }
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn is_fixture(&self) -> bool {
        #[cfg(test)]
        return self.screen_override.is_some();
        #[cfg(not(test))]
        false
    }

    fn screen_state(&self) -> ScreenState {
        #[cfg(test)]
        if let Some(state) = &self.screen_override {
            return state();
        }
        platform::screen_state()
    }

    /// Refresh the Linux logind snapshot once for concurrent controllers.
    /// File and clipboard requests only consult the bounded, cached snapshot.
    pub(crate) async fn refresh(&self) {
        #[cfg(target_os = "linux")]
        if !self.is_fixture() {
            linux::refresh().await;
        }
    }

    /// Returns `true` when the OS currently reports an active lock screen / secure desktop.
    pub fn is_screen_locked(&self) -> bool {
        matches!(
            self.screen_state(),
            ScreenState::Locked | ScreenState::InUse | ScreenState::Unavailable
        )
    }

    /// Availability for the current interactive login. Refresh the Linux
    /// snapshot before advertising it.
    pub(crate) fn supports_lock(&self) -> bool {
        #[cfg(test)]
        if self.screen_override.is_some() {
            return self.screen_state() != ScreenState::Unavailable;
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        return platform::supports_lock();
        // macOS display sleep and the screensaver do not guarantee a lock.
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        false
    }

    /// Lock only this process's active graphical login. The caller owns
    /// control authorization. Never use a credential, service or hotkey.
    pub(crate) async fn lock_current(
        &self,
        allowed: impl Fn() -> bool + Send + Sync,
    ) -> Result<(), String> {
        require_lock_session(&allowed)?;
        #[cfg(test)]
        {
            if let Some(screen) = &self.screen_override {
                let state = screen();
                require_lock_session(&allowed)?;
                return match state {
                    ScreenState::Locked => Ok(()),
                    ScreenState::Available | ScreenState::Consent => {
                        Err("lock_not_confirmed".into())
                    }
                    ScreenState::InUse | ScreenState::Unavailable => Err("lock_unsupported".into()),
                };
            }
            // Ordinary unit tests must not lock the developer's machine.
            if !cfg!(target_os = "linux")
                || std::env::var("OPENBITFUN_RD_LOCK_TEST").as_deref() != Ok("disposable-vm")
                || self.current_username() != "deskfixture"
            {
                return Err("lock_unsupported".into());
            }
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            // The desktop app and the CLI share this login.
            let _attempt = self.exclusive_attempt().map_err(|_| "lock_failed")?;
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                platform::lock_current(&allowed),
            )
            .await
            .map_err(|_| "lock_not_confirmed")?
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        Err("lock_unsupported".into())
    }

    /// A headless daemon cannot capture a desktop, even when another process
    /// belonging to this account has an active graphical login.
    pub(crate) fn display_error(&self) -> Option<&'static str> {
        #[cfg(target_os = "linux")]
        {
            #[cfg(test)]
            if self.screen_override.is_some() {
                return None;
            }
            if linux::headless() {
                return Some("linux_headless_no_display");
            }
        }
        None
    }

    /// Refuse a host without access, a display or a usable session before
    /// creating media endpoints. At a locked screen the controller has to type the
    /// password, which a view-only session cannot.
    pub(crate) async fn preflight(&self, view_only: bool) -> Result<(), String> {
        if !self.is_enabled() {
            return Err(ACCESS_DISABLED.into());
        }
        if let Some(code) = self.display_error() {
            return Err(code.into());
        }
        self.refresh().await;
        if !self.screen_state().is_locked()? {
            return Ok(());
        }
        if view_only {
            return Err("remote_desktop_locked_view_only".into());
        }
        if !self.lock_screen_reachable() {
            return Err("remote_desktop_lock_screen_unreachable".into());
        }
        Ok(())
    }

    pub async fn status(&self) -> RemoteDesktopUnlockStatusResponse {
        self.forget_saved_password();
        self.refresh().await;
        let enabled = self.is_enabled();
        let setup_reason = self.setup_reason().await;
        let helper_ready = setup_reason.is_none();
        RemoteDesktopUnlockStatusResponse {
            enabled,
            supported: platform::is_supported(),
            helper_ready,
            update_available: enabled && helper_ready && self.update_available().await,
            setup_reason,
            username: self.current_username(),
            platform: std::env::consts::OS.to_string(),
            screen_locked: self.is_screen_locked(),
        }
    }

    /// Turns "Allow remote desktop control" on or off for this device.
    ///
    /// Turning it on needs a confirmation at this device: the login password on macOS
    /// and Linux, the administrator prompt of the service on Windows. Repeating it
    /// while it is on repairs or updates that service.
    pub async fn configure(
        &self,
        request: RemoteDesktopSetUnlockRequest,
    ) -> Result<RemoteDesktopUnlockStatusResponse, String> {
        let password = Zeroizing::new(request.password.unwrap_or_default());
        if !request.enabled {
            self.disable().await?;
            return Ok(self.status().await);
        }

        self.dir()?;
        if !platform::is_supported() {
            return Err(
                "unlock_unsupported_platform: remote desktop control is not supported on this OS"
                    .to_string(),
            );
        }

        let revision = self.revision.load(Ordering::Acquire);
        let username = self.current_username();
        if let Some(name) = request
            .username
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            check_account(name, &username)?;
        }
        if username.is_empty() {
            return Err("unlock_invalid_username".into());
        }
        if !cfg!(target_os = "windows") {
            check_password(&password)?;
        }
        self.refresh().await;
        if self.is_screen_locked() {
            return Err("unlock_not_confirmed".into());
        }

        #[cfg(test)]
        if self.screen_override.is_some() {
            return Err("fixture refused access to real OS authentication".into());
        }

        #[cfg(target_os = "windows")]
        let confirmed = platform::ensure_service(&username).await;
        #[cfg(not(target_os = "windows"))]
        let confirmed = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio::task::spawn_blocking(move || {
                platform::verify_local_password(&username, &password)
            }),
        )
        .await
        .map_err(|_| "unlock_auth_failed: password verification timed out")?
        .map_err(|_| "unlock_auth_failed: password verification worker failed")?;

        let granted = match confirmed {
            Ok(()) => self.grant(revision).await,
            Err(error) => Err(error),
        };
        if let Err(error) = granted {
            if !self.is_enabled() {
                self.revoke_access().await;
            }
            return Err(error);
        }
        log::info!("Local remote desktop access enabled");
        Ok(self.status().await)
    }

    /// Turning the switch off while the OS was still asking always wins.
    async fn grant(&self, revision: u64) -> Result<(), String> {
        self.refresh().await;
        if self.is_screen_locked() {
            return Err("unlock_not_confirmed".into());
        }
        let _commit = self.commit.lock().await;
        let _attempt = self.exclusive_attempt()?;
        self.require_revision(revision)?;
        self.write_marker()?;
        self.revision.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    fn exclusive_attempt(&self) -> Result<AttemptLock, String> {
        // The desktop app and the CLI share this switch.
        let dir = self.dir()?;
        std::fs::create_dir_all(dir).map_err(|_| "unlock_auth_failed: device home unavailable")?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let lock = options
            .open(dir.join("remote_unlock.attempt.lock"))
            .map_err(|_| "unlock_not_confirmed: coordination unavailable")?;
        fs2::FileExt::try_lock_exclusive(&lock)
            .map_err(|_| "unlock_not_confirmed: another change is in progress")?;
        Ok(AttemptLock(lock))
    }

    fn require_revision(&self, expected: u64) -> Result<(), String> {
        if self.revision.load(Ordering::Acquire) == expected {
            Ok(())
        } else {
            Err(ACCESS_DISABLED.into())
        }
    }

    /// Immediately ends remote desktop access.
    pub async fn disable(&self) -> Result<(), String> {
        self.revision.fetch_add(1, Ordering::AcqRel);
        let _commit = self.commit.lock().await;
        let marker = remove_marker(&self.marker_path()?);
        self.revoke_access().await;
        self.forget_saved_password();
        marker.map_err(|err| format!("failed to clear remote desktop marker: {err}"))?;
        log::info!("Local remote desktop access disabled");
        Ok(())
    }

    fn write_marker(&self) -> Result<(), String> {
        let marker = self.marker_path()?;
        if let Some(parent) = marker.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create unlock config dir: {e}"))?;
        }
        write_private_marker(&marker)
    }
}

fn marker_set(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == 1)
        && std::fs::read(path).is_ok_and(|bytes| bytes == b"1")
}

fn remove_marker(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn write_private_marker(path: &Path) -> Result<(), String> {
    use std::io::Write;
    let mut staged = tempfile::NamedTempFile::new_in(path.parent().ok_or("invalid unlock path")?)
        .map_err(|e| format!("failed to stage remote unlock marker: {e}"))?;
    staged
        .write_all(b"1")
        .map_err(|e| format!("failed to write remote unlock marker: {e}"))?;
    staged
        .persist(path)
        .map_err(|e| format!("failed to commit remote unlock marker: {e}"))?;
    Ok(())
}

/// Match the device identity's product namespace and explicit profile paths.
/// A profile without a user home cannot borrow another user's temp directory
/// or the default product's saved login. Existing default paths are unchanged.
fn resolve_unlock_home_dir(
    identity: Option<&str>,
    home: Option<PathBuf>,
    e2e_home: Option<PathBuf>,
    user_home: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(path) = identity.map(str::trim).filter(|s| !s.is_empty()) {
        return Path::new(path).parent().map(Path::to_path_buf);
    }
    home.filter(|p| !p.as_os_str().is_empty())
        .or_else(|| e2e_home.filter(|p| !p.as_os_str().is_empty()))
        .or_else(|| {
            user_home.map(|p| {
                p.join(openbitfun_services_core::product_identity::hidden_data_directory())
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lock_needs_a_confirmed_session_lock() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = RemoteUnlockManager::with_dir(dir.path().into());
        for (state, supported, expected) in [
            (ScreenState::Available, true, Err("lock_not_confirmed")),
            (ScreenState::Locked, true, Ok(())),
            (ScreenState::Unavailable, false, Err("lock_unsupported")),
        ] {
            mgr.screen_override = Some(std::sync::Arc::new(move || state));
            assert_eq!(mgr.supports_lock(), supported);
            assert_eq!(
                mgr.lock_current(|| true).await,
                expected.map_err(str::to_owned)
            );
        }
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn lock_rechecks_the_same_controller_after_the_os_probe() {
        use std::sync::{atomic::AtomicBool, Arc};

        let dir = tempfile::tempdir().unwrap();
        let mut mgr = RemoteUnlockManager::with_dir(dir.path().into());
        mgr.screen_override = Some(Arc::new(|| panic!("revoked before probing the desktop")));
        assert_eq!(
            mgr.lock_current(|| false).await.unwrap_err(),
            "lock_session_changed"
        );

        let active = Arc::new(AtomicBool::new(true));
        let during_probe = active.clone();
        mgr.screen_override = Some(Arc::new(move || {
            during_probe.store(false, Ordering::Release);
            ScreenState::Locked
        }));
        assert_eq!(
            mgr.lock_current(|| active.load(Ordering::Acquire))
                .await
                .unwrap_err(),
            "lock_session_changed"
        );
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    fn interactive_session(dir: &std::path::Path) -> RemoteUnlockManager {
        let mut mgr = RemoteUnlockManager::with_dir(dir.to_owned());
        mgr.screen_override = Some(std::sync::Arc::new(|| ScreenState::Available));
        mgr
    }

    #[tokio::test]
    async fn isolated_profile_never_inherits_the_default_profiles_consent() {
        let root = tempfile::tempdir().unwrap();
        let user = root.path().to_owned();
        let default = resolve_unlock_home_dir(None, None, None, Some(user.clone())).unwrap();
        assert_eq!(
            default,
            user.join(openbitfun_services_core::product_identity::hidden_data_directory())
        );
        let source = RemoteUnlockManager::with_dir(default);
        source.write_marker().unwrap();
        let isolated = user.join("isolated");
        let e2e = resolve_unlock_home_dir(None, None, Some(isolated.clone()), Some(user.clone()));
        assert_eq!(e2e.as_ref(), Some(&isolated));
        let mgr = RemoteUnlockManager::with_home(e2e);
        assert!(!mgr.is_enabled());
        assert!(mgr.exclusive_attempt().is_ok());
        assert!(!mgr.is_enabled());
        assert!(source.is_enabled());
        assert_eq!(
            resolve_unlock_home_dir(None, Some(user.clone()), Some(isolated.clone()), None),
            Some(user.clone())
        );
        assert_eq!(
            resolve_unlock_home_dir(
                isolated.join("device_identity.json").to_str(),
                Some(user),
                None,
                None
            ),
            Some(isolated)
        );
        let missing =
            RemoteUnlockManager::with_home(resolve_unlock_home_dir(None, None, None, None));
        assert!(!missing.is_enabled());
        assert!(missing.disable().await.is_err());
        assert!(missing.write_marker().is_err());
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[tokio::test]
    #[ignore = "requires a logged-in foreground desktop; read-only, no credentials"]
    async fn foreground_session_preflight_is_passive() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = RemoteUnlockManager::with_dir(dir.path().into());
        assert_eq!(mgr.screen_state(), ScreenState::Available);
        assert_eq!(mgr.preflight(false).await.unwrap_err(), ACCESS_DISABLED);
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
        mgr.write_marker().unwrap();
        mgr.preflight(false).await.unwrap();
        mgr.preflight(true).await.unwrap();
    }

    #[tokio::test]
    async fn an_upgrade_keeps_the_switch_and_deletes_the_saved_password() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = interactive_session(dir.path());
        assert!(!mgr.status().await.enabled);

        let leave_password = || {
            for name in SAVED_PASSWORD_FILES {
                std::fs::write(dir.path().join(name), b"earlier version").unwrap();
            }
        };
        let is_gone = || {
            SAVED_PASSWORD_FILES
                .iter()
                .all(|name| !dir.path().join(name).exists())
        };
        // The file name earlier versions wrote.
        let marker = dir.path().join("device_identity.remote-unlock-enabled");
        std::fs::write(&marker, b"1").unwrap();
        leave_password();
        let status = mgr.status().await;
        assert!(status.enabled);
        assert_eq!(status.setup_reason, None);
        assert!(is_gone());

        leave_password();
        let status = mgr
            .configure(RemoteDesktopSetUnlockRequest::default())
            .await
            .unwrap();
        assert!(!status.enabled);
        assert!(is_gone() && !marker.exists());
    }

    #[tokio::test]
    async fn turning_on_needs_this_account_an_open_screen_and_a_password() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = interactive_session(dir.path());
        let request =
            |username: Option<&str>, password: Option<&str>| RemoteDesktopSetUnlockRequest {
                enabled: true,
                username: username.map(str::to_owned),
                password: password.map(str::to_owned),
            };
        let refused = |result: Result<_, String>| result.map(drop).unwrap_err();
        let error = refused(mgr.configure(request(Some("other"), Some("fixture"))).await);
        assert!(error.starts_with("unlock_invalid_username"), "{error}");
        // Windows asks an administrator instead.
        if !cfg!(windows) {
            for password in [None, Some(""), Some("one\ntwo")] {
                let error = refused(mgr.configure(request(None, password)).await);
                assert!(error.starts_with("unlock_password_required"), "{error}");
            }
        }
        let error = refused(mgr.configure(request(None, Some("fixture"))).await);
        assert!(error.starts_with("fixture refused"), "{error}");
        mgr.screen_override = Some(std::sync::Arc::new(|| ScreenState::Locked));
        let error = refused(mgr.configure(request(None, Some("fixture"))).await);
        assert_eq!(error, "unlock_not_confirmed");
        assert!(!mgr.is_enabled());
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn turning_off_wins_over_a_confirmation_that_is_still_open() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = interactive_session(dir.path());
        let revision = mgr.revision.load(Ordering::Acquire);
        mgr.disable().await.unwrap();
        assert_eq!(mgr.grant(revision).await.unwrap_err(), ACCESS_DISABLED);
        assert!(!mgr.is_enabled());
        let revision = mgr.revision.load(Ordering::Acquire);
        mgr.grant(revision).await.unwrap();
        assert!(mgr.is_enabled());
    }

    #[test]
    fn desktop_and_cli_take_turns() {
        let dir = tempfile::tempdir().unwrap();
        let desktop = RemoteUnlockManager::with_dir(dir.path().into());
        let cli = RemoteUnlockManager::with_dir(dir.path().into());
        let active = desktop.exclusive_attempt().unwrap();
        assert!(cli.exclusive_attempt().is_err());
        drop(active);
        assert!(cli.exclusive_attempt().is_ok());
    }

    #[tokio::test]
    async fn a_locked_screen_opens_only_where_the_controller_can_type_there() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = interactive_session(dir.path());
        for view_only in [false, true] {
            assert_eq!(mgr.preflight(view_only).await.unwrap_err(), ACCESS_DISABLED);
        }
        mgr.write_marker().unwrap();
        for view_only in [false, true] {
            mgr.preflight(view_only).await.unwrap();
        }
        // A UAC prompt can be shown and answered. It is not a lock.
        mgr.screen_override = Some(std::sync::Arc::new(|| ScreenState::Consent));
        mgr.preflight(false).await.unwrap();
        assert!(!mgr.is_screen_locked());

        mgr.screen_override = Some(std::sync::Arc::new(|| ScreenState::Locked));
        mgr.preflight(false).await.unwrap();
        let error = mgr.preflight(true).await.unwrap_err();
        assert!(error.starts_with("remote_desktop_locked_view_only"));
        mgr.lock_screen_hidden = true;
        let error = mgr.preflight(false).await.unwrap_err();
        assert!(error.starts_with("remote_desktop_lock_screen_unreachable"));

        mgr.screen_override = Some(std::sync::Arc::new(|| ScreenState::Unavailable));
        let error = mgr.preflight(false).await.unwrap_err();
        assert!(error.starts_with("unlock_not_confirmed"));
        mgr.screen_override = Some(std::sync::Arc::new(|| ScreenState::InUse));
        assert_eq!(mgr.preflight(false).await.unwrap_err(), SCREEN_IN_USE);
        assert!(mgr.is_screen_locked());
    }

    #[tokio::test]
    async fn invalid_markers_never_allow_access() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = interactive_session(dir.path());
        for bytes in [b"".as_slice(), b"0", b"true", b"1\n"] {
            std::fs::write(mgr.marker_path().unwrap(), bytes).unwrap();
            assert!(!mgr.is_enabled());
            assert_eq!(mgr.preflight(false).await.unwrap_err(), ACCESS_DISABLED);
        }
        for malformed in ["", "one\ntwo", "one\rtwo", "left\0right"] {
            assert!(check_password(malformed).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn marker_never_follows_a_link_to_another_file() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = RemoteUnlockManager::with_dir(dir.path().into());
        let unrelated = dir.path().join("other");
        std::fs::write(&unrelated, b"1").unwrap();
        std::os::unix::fs::symlink(&unrelated, mgr.marker_path().unwrap()).unwrap();
        assert!(!mgr.is_enabled());
        mgr.write_marker().unwrap();
        assert!(mgr.is_enabled());
        assert!(!mgr.marker_path().unwrap().is_symlink());
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"1");
    }
}
