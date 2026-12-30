//! Windows lock-screen detection and the `OpenBitFunRemoteDesktopService`
//! (`NT AUTHORITY\SYSTEM`, Session 0 Windows Service) that hosts the desktop.

use std::ffi::c_void;
use std::time::Duration;

use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{CheckTokenMembership, IsValidSid, PSID, SECURITY_MAX_SID_SIZE};
use windows::Win32::System::RemoteDesktop::{
    WTSActive, WTSDisconnected, WTSEnumerateProcessesW, WTSFreeMemory,
    WTSGetActiveConsoleSessionId, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW,
    WTSINFOEX_LEVEL1_W, WTS_CURRENT_SESSION, WTS_PROCESS_INFOW, WTS_SESSIONSTATE_LOCK,
    WTS_SESSIONSTATE_UNKNOWN, WTS_SESSIONSTATE_UNLOCK,
};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetProcessWindowStation, GetUserObjectInformationW, OpenInputDesktop,
    DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, UOI_NAME, UOI_USER_SID,
};

use super::ScreenState;
use crate::system_service;

pub(super) fn is_supported() -> bool {
    true
}

/// Session attached to the physical screen, or `u32::MAX` while it changes.
pub(crate) fn active_console() -> u32 {
    // SAFETY: a query without arguments.
    unsafe { WTSGetActiveConsoleSessionId() }
}

pub(crate) fn session_info(id: u32) -> Option<WTSINFOEX_LEVEL1_W> {
    // SAFETY: validate the level and returned byte count before copying the
    // fixed-size WTS record. WTSFreeMemory owns the returned allocation.
    unsafe {
        let mut buf = PWSTR::null();
        let mut bytes = 0;
        WTSQuerySessionInformationW(None, id, WTSSessionInfoEx, &mut buf, &mut bytes).ok()?;
        if buf.is_null() {
            return None;
        }
        let value = if bytes as usize >= std::mem::size_of::<WTSINFOEXW>() {
            let info = &*buf.0.cast::<WTSINFOEXW>();
            (info.Level == 1).then_some(info.Data.WTSInfoExLevel1)
        } else {
            None
        };
        WTSFreeMemory(buf.0.cast::<c_void>());
        value
    }
}

fn name(text: &[u16]) -> String {
    let end = text.iter().position(|&u| u == 0).unwrap_or(text.len());
    String::from_utf16(&text[..end]).unwrap_or_default()
}

/// `domain\\user` signed in to a session, or empty at a sign-in screen.
pub(crate) fn account_of(info: &WTSINFOEX_LEVEL1_W) -> String {
    let user = name(&info.UserName);
    if user.is_empty() {
        return user;
    }
    format!("{}\\{user}", name(&info.DomainName))
}

pub(super) fn current_username() -> String {
    session_info(WTS_CURRENT_SESSION)
        .map(|s| name(&s.UserName))
        .unwrap_or_default()
}

fn default_desktop() -> bool {
    // SAFETY: the buffer and its byte length match. The desktop handle is
    // closed before the name is used.
    unsafe {
        let Ok(desktop) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
        else {
            return false;
        };
        let mut buffer = [0u16; 128];
        let mut bytes = 0;
        let ok = GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(buffer.as_mut_ptr().cast()),
            std::mem::size_of_val(&buffer) as u32,
            Some(&mut bytes),
        )
        .is_ok();
        let _ = CloseDesktop(desktop);
        ok && name(&buffer).eq_ignore_ascii_case("Default")
    }
}

fn session_lock_ui_state(session_id: u32) -> (bool, bool) {
    // SAFETY: WTSEnumerateProcessesW allocates a contiguous array of `count`
    // WTS_PROCESS_INFOW records owned by WTSFreeMemory. Each pProcessName is a
    // NUL-terminated UTF-16 string within that allocation.
    unsafe {
        let mut ptr: *mut WTS_PROCESS_INFOW = std::ptr::null_mut();
        let mut count = 0u32;
        if WTSEnumerateProcessesW(None, 0, 1, &mut ptr, &mut count).is_err() || ptr.is_null() {
            return (false, false);
        }
        let mut has_logon_ui = false;
        let mut has_consent = false;
        let entries = std::slice::from_raw_parts(ptr, count as usize);
        for proc in entries {
            if proc.SessionId != session_id || proc.pProcessName.is_null() {
                continue;
            }
            let Ok(proc_name) = proc.pProcessName.to_string() else {
                continue;
            };
            if proc_name.eq_ignore_ascii_case("LogonUI.exe") {
                has_logon_ui = true;
            } else if proc_name.eq_ignore_ascii_case("consent.exe") {
                has_consent = true;
            }
        }
        WTSFreeMemory(ptr.cast::<c_void>());
        (has_logon_ui, has_consent)
    }
}

/// A disconnected login, for example after its Remote Desktop connection was closed,
/// waits behind the sign-in screen of the console unless another account is
/// signed in there. The service makes the final decision by account ID.
fn classify_disconnected(
    s: &WTSINFOEX_LEVEL1_W,
    console: u32,
    console_info: Option<&WTSINFOEX_LEVEL1_W>,
) -> ScreenState {
    if console == s.SessionId {
        return ScreenState::Locked;
    }
    let Some(info) = console_info.filter(|_| console != u32::MAX) else {
        return ScreenState::Unavailable;
    };
    let occupant = account_of(info);
    if occupant.is_empty() || occupant.eq_ignore_ascii_case(&account_of(s)) {
        ScreenState::Locked
    } else {
        ScreenState::InUse
    }
}

fn classify_detailed(
    s: &WTSINFOEX_LEVEL1_W,
    console: u32,
    console_info: Option<&WTSINFOEX_LEVEL1_W>,
    interactive: impl FnOnce() -> bool,
    logon_ui_locked: impl FnOnce() -> bool,
) -> ScreenState {
    if s.SessionId == 0 || s.UserName[0] == 0 {
        return ScreenState::Unavailable;
    }
    if s.SessionState == WTSDisconnected {
        return classify_disconnected(s, console, console_info);
    }
    if s.SessionState != WTSActive {
        return ScreenState::Unavailable;
    }
    let on_console = s.SessionId == console && console != u32::MAX;
    match s.SessionFlags as u32 {
        WTS_SESSIONSTATE_LOCK if on_console => ScreenState::Locked,
        WTS_SESSIONSTATE_UNLOCK | WTS_SESSIONSTATE_UNKNOWN => {
            if interactive() {
                ScreenState::Available
            } else if on_console && logon_ui_locked() {
                // Windows 10/11 can report WTS_SESSIONSTATE_UNKNOWN (-1) or a stale
                // UNLOCK flag while WinSta0\Winlogon + LogonUI.exe holds the console.
                // `logon_ui_locked` explicitly excludes UAC (`consent.exe`).
                ScreenState::Locked
            } else {
                ScreenState::Unavailable
            }
        }
        _ => ScreenState::Unavailable,
    }
}

#[cfg(test)]
fn classify(
    s: &WTSINFOEX_LEVEL1_W,
    console: u32,
    interactive: impl FnOnce() -> bool,
) -> ScreenState {
    classify_detailed(s, console, None, interactive, || false)
}

/// UAC and access-denied on the input desktop do not establish a session lock.
/// A UAC prompt in an unlocked session is reported as such: the LocalSystem
/// desktop host can show and answer it, but it never receives a credential.
/// An unlocked active RDP session may stream its own default desktop; it
/// cannot authorize a request for a different physical console.
pub(super) fn screen_state() -> ScreenState {
    let Some(info) = session_info(WTS_CURRENT_SESSION) else {
        log::warn!("Windows interactive session unavailable: WTSSessionInfoEx query returned none");
        return ScreenState::Unavailable;
    };
    let console = active_console();
    let console_info =
        (info.SessionState == WTSDisconnected && console != u32::MAX && console != info.SessionId)
            .then(|| session_info(console))
            .flatten();
    let mut default_desk: Option<bool> = None;
    let mut ui_state: Option<(bool, bool)> = None;
    let state = classify_detailed(
        &info,
        console,
        console_info.as_ref(),
        || {
            let v = default_desktop();
            default_desk = Some(v);
            v
        },
        || {
            let s = session_lock_ui_state(info.SessionId);
            ui_state = Some(s);
            s.0 && !s.1
        },
    );
    if state == ScreenState::Unavailable
        && default_desk == Some(false)
        && ui_state
            .unwrap_or_else(|| session_lock_ui_state(info.SessionId))
            .1
    {
        return ScreenState::Consent;
    }
    if state == ScreenState::Unavailable {
        log::warn!(
            "Windows interactive session unavailable: session_id={} console_id={} state={} flags={:#x} default_desktop={:?} logon_ui={:?} uac={:?}",
            info.SessionId,
            console,
            info.SessionState.0,
            info.SessionFlags as u32,
            default_desk,
            ui_state.map(|s| s.0),
            ui_state.map(|s| s.1),
        );
    }
    state
}

// WTS_CURRENT_SESSION also works for a process launched as a different user
// in the same session. Check the effective token against WinSta0's user SID
// before touching the console. No account name or domain lookup is needed.
fn owns_window_station() -> bool {
    // SAFETY: the station handle is borrowed. The DWORD-aligned buffer holds
    // the largest possible SID and remains live until CheckTokenMembership.
    unsafe {
        let Ok(station) = GetProcessWindowStation() else {
            return false;
        };
        let mut sid = [0u32; (SECURITY_MAX_SID_SIZE / 4) as usize];
        let mut len = 0;
        if GetUserObjectInformationW(
            HANDLE(station.0),
            UOI_USER_SID,
            Some(sid.as_mut_ptr().cast()),
            SECURITY_MAX_SID_SIZE,
            Some(&mut len),
        )
        .is_err()
            || len == 0
        {
            return false;
        }
        let sid = PSID(sid.as_mut_ptr().cast());
        let mut member = BOOL::default();
        IsValidSid(sid).as_bool()
            && CheckTokenMembership(None, sid, &mut member).is_ok()
            && member.as_bool()
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ConsoleLogin {
    session_id: u32,
    logon_time: i64,
}

fn lock_target(
    s: &WTSINFOEX_LEVEL1_W,
    console: u32,
    owns_station: impl FnOnce() -> bool,
    interactive: impl FnOnce() -> bool,
) -> Option<(ConsoleLogin, ScreenState)> {
    // In particular an RDP client may be allowed to capture its own session
    // while having no authority over the physical console.
    if s.SessionState != WTSActive
        || s.SessionId != console
        || console == u32::MAX
        || s.LogonTime <= 0
        || !owns_station()
    {
        return None;
    }
    let state = classify_detailed(s, console, None, interactive, || false);
    (state != ScreenState::Unavailable).then_some((
        ConsoleLogin {
            session_id: console,
            logon_time: s.LogonTime,
        },
        state,
    ))
}

fn current_target() -> Option<(ConsoleLogin, ScreenState)> {
    let session = session_info(WTS_CURRENT_SESSION)?;
    lock_target(
        &session,
        active_console(),
        owns_window_station,
        default_desktop,
    )
}

/// The login is disconnected and only its password brings it back. It is locked
/// already, and once signed in to it can be locked like any other.
fn behind_sign_in() -> bool {
    disconnected() && screen_state() == ScreenState::Locked && owns_window_station()
}

pub(super) fn supports_lock() -> bool {
    current_target().is_some() || behind_sign_in()
}

pub(super) async fn lock_current(allowed: &(dyn Fn() -> bool + Send + Sync)) -> Result<(), String> {
    let target = current_target();
    super::require_lock_session(allowed)?;
    if target.is_none() && behind_sign_in() {
        return Ok(());
    }
    let (login, state) = target.ok_or("lock_unsupported")?;
    if state == ScreenState::Locked {
        return Ok(());
    }
    // A successful return only means Windows accepted the asynchronous
    // request. UAC and temporary loss of desktop access are not evidence.
    // SAFETY: a request without arguments.
    let accepted = unsafe { LockWorkStation() }.is_ok();
    for _ in 0..24 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Some((current, state)) = current_target() {
            if current != login {
                break;
            }
            if state == ScreenState::Locked {
                return Ok(());
            }
        }
        if !accepted {
            return Err("lock_failed".into());
        }
    }
    Err("lock_not_confirmed".into())
}

/// No screen shows this login until somebody signs in to it again.
pub(crate) fn disconnected() -> bool {
    session_info(WTS_CURRENT_SESSION).is_some_and(|s| s.SessionState == WTSDisconnected)
}

/// The LocalSystem host captures and types at the lock screen of this login and at the
/// sign-in screen in front of a disconnected one. An older service that cannot do the
/// latter is reported when the host starts.
pub(super) fn lock_screen_reachable() -> bool {
    true
}

pub(super) async fn setup_reason() -> Option<String> {
    if system_service::windows::ping_service()
        .await
        .is_ok_and(|s| s.supports_desktop())
    {
        None
    } else {
        Some("unlock_windows_setup_required".into())
    }
}

/// An installed service or desktop host older than the packaged one keeps working. It
/// is replaced only when the user asks for it, because that needs a UAC prompt.
pub(super) async fn update_available() -> bool {
    if system_service::windows::ping_service()
        .await
        .is_ok_and(|s| !s.follows_session)
    {
        return true;
    }
    tokio::task::spawn_blocking(system_service::windows::desktop::host_outdated)
        .await
        .unwrap_or(false)
}

/// Ends this account's desktop hosts and withdraws its approval, so no other
/// program of the user can ask the service for one while access is off.
pub(super) async fn revoke_access() -> Result<(), String> {
    system_service::windows::desktop::revoke().await
}

/// Installs and starts the service. Windows shows one administrator prompt, which
/// is also the confirmation for turning the switch on.
pub(super) async fn ensure_service(username: &str) -> Result<(), String> {
    system_service::ensure_service_installed(username).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_only_targets_the_active_console_login_of_the_process_user() {
        let mut s = WTSINFOEX_LEVEL1_W {
            SessionId: 3,
            SessionState: WTSActive,
            SessionFlags: WTS_SESSIONSTATE_UNLOCK as i32,
            LogonTime: 100,
            ..Default::default()
        };
        s.UserName[0] = 65;
        assert!(lock_target(&s, 1, || true, || true).is_none());
        assert!(lock_target(&s, 3, || false, || true).is_none());
        assert!(lock_target(&s, 3, || true, || false).is_none());
        let (login, state) = lock_target(&s, 3, || true, || true).unwrap();
        assert_eq!(state, ScreenState::Available);
        s.SessionFlags = WTS_SESSIONSTATE_LOCK as i32;
        assert_eq!(
            lock_target(&s, 3, || true, || false).unwrap().1,
            ScreenState::Locked
        );
        s.LogonTime += 1;
        assert_ne!(login, lock_target(&s, 3, || true, || false).unwrap().0);
        s.LogonTime = 0;
        assert!(lock_target(&s, 3, || true, || true).is_none());
    }

    #[tokio::test]
    #[ignore = "read-only; requires an isolated guest with no interactive WTS session"]
    async fn missing_interactive_session_refuses_both_open_modes() {
        assert!(current_username().is_empty());
        assert_eq!(screen_state(), ScreenState::Unavailable);
        let dir = tempfile::tempdir().unwrap();
        let mgr = super::super::RemoteUnlockManager::with_dir(dir.path().into());
        for view_only in [false, true] {
            assert!(mgr
                .preflight(view_only)
                .await
                .unwrap_err()
                .starts_with("unlock_not_confirmed:"));
        }
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[test]
    fn uac_disconnect_and_other_consoles_are_not_this_logins_lock() {
        let mut s = WTSINFOEX_LEVEL1_W {
            SessionId: 2,
            SessionState: WTSActive,
            SessionFlags: WTS_SESSIONSTATE_UNLOCK as i32,
            ..Default::default()
        };
        s.UserName[0] = 65;
        assert_eq!(classify(&s, 1, || true), ScreenState::Available);
        assert_eq!(classify(&s, 2, || false), ScreenState::Unavailable);
        s.SessionFlags = WTS_SESSIONSTATE_LOCK as i32;
        assert_eq!(classify(&s, 1, || false), ScreenState::Unavailable);
        assert_eq!(classify(&s, 2, || false), ScreenState::Locked);
        s.SessionFlags = WTS_SESSIONSTATE_UNLOCK as i32;
        assert_eq!(classify(&s, 2, || true), ScreenState::Available);
        s.SessionFlags = WTS_SESSIONSTATE_LOCK as i32;
        assert_eq!(classify(&s, 2, || true), ScreenState::Locked);
        s.UserName[0] = 0;
        assert_eq!(classify(&s, 2, || true), ScreenState::Unavailable);
        s.UserName[0] = 65;
        s.SessionState = windows::Win32::System::RemoteDesktop::WTSDisconnected;
        // Without console occupancy info (unknown console owner), disconnected fails closed.
        assert_eq!(classify(&s, 1, || true), ScreenState::Unavailable);
        // Same-session disconnected console is safely unlockable.
        assert_eq!(classify(&s, 2, || true), ScreenState::Locked);
    }

    #[test]
    fn unknown_flag_logon_ui_and_disconnected_rdp_sessions_classify_safely() {
        let mut s = WTSINFOEX_LEVEL1_W {
            SessionId: 1,
            SessionState: WTSActive,
            SessionFlags: WTS_SESSIONSTATE_UNKNOWN as i32,
            ..Default::default()
        };
        s.UserName[0] = b'a' as u16;
        // WTS_SESSIONSTATE_UNKNOWN on an unlocked desktop is Available.
        assert_eq!(
            classify_detailed(&s, 1, None, || true, || false),
            ScreenState::Available
        );
        // WTS_SESSIONSTATE_UNKNOWN on a locked console with LogonUI (no UAC) is Locked.
        assert_eq!(
            classify_detailed(&s, 1, None, || false, || true),
            ScreenState::Locked
        );
        // WTS_SESSIONSTATE_UNKNOWN with UAC / unknown desktop (no LogonUI) stays Unavailable.
        assert_eq!(
            classify_detailed(&s, 1, None, || false, || false),
            ScreenState::Unavailable
        );
        // Stale UNLOCK flag with LogonUI (no UAC) on the active console is Locked.
        s.SessionFlags = WTS_SESSIONSTATE_UNLOCK as i32;
        assert_eq!(
            classify_detailed(&s, 1, None, || false, || true),
            ScreenState::Locked
        );
        // Stale UNLOCK flag with UAC (`logon_ui_locked == false`) stays Unavailable.
        assert_eq!(
            classify_detailed(&s, 1, None, || false, || false),
            ScreenState::Unavailable
        );

        // Disconnected RDP session (session 1) with an empty pre-login console (session 2).
        s.SessionState = WTSDisconnected;
        let empty_console = WTSINFOEX_LEVEL1_W {
            SessionId: 2,
            SessionState: WTSActive,
            ..Default::default()
        };
        assert_eq!(
            classify_detailed(&s, 2, Some(&empty_console), || false, || false),
            ScreenState::Locked
        );
        // Disconnected session must NEVER hijack a console owned by another user, and
        // the controller is told why.
        let mut other_console = empty_console;
        other_console.UserName[0] = b'b' as u16;
        assert_eq!(
            classify_detailed(&s, 2, Some(&other_console), || false, || false),
            ScreenState::InUse
        );
        // Same user on console is allowed.
        other_console.UserName[0] = b'A' as u16;
        assert_eq!(
            classify_detailed(&s, 2, Some(&other_console), || false, || false),
            ScreenState::Locked
        );
        // The same name in another domain is another account.
        other_console.DomainName[0] = b'd' as u16;
        assert_eq!(
            classify_detailed(&s, 2, Some(&other_console), || false, || false),
            ScreenState::InUse
        );
        // While Windows changes the console nobody can tell yet.
        for (console, info) in [(u32::MAX, Some(&empty_console)), (2, None)] {
            assert_eq!(
                classify_detailed(&s, console, info, || false, || false),
                ScreenState::Unavailable
            );
        }
    }
}
