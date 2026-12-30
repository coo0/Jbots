//! macOS lock-screen detection, display wake-up and in-process OpenDirectory
//! password verification.

use std::ffi::c_void;
use std::ptr;

use core_foundation::base::{CFAllocatorRef, CFRelease, CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::error::CFErrorRef;
use core_foundation::string::{CFString, CFStringRef};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
}

const OD_NODE_TYPE_LOCAL_NODES: u32 = 0x2200;
const OD_NODE_TYPE_AUTHENTICATION: u32 = 0x2201;

#[link(name = "OpenDirectory", kind = "framework")]
extern "C" {
    static kODSessionDefault: *const c_void;
    static kODRecordTypeUsers: CFStringRef;

    fn ODNodeCreateWithNodeType(
        allocator: CFAllocatorRef,
        session: *const c_void,
        node_type: u32,
        error: *mut CFErrorRef,
    ) -> *const c_void;

    fn ODNodeCopyRecord(
        node: *const c_void,
        record_type: CFStringRef,
        record_name: CFStringRef,
        attributes: *const c_void,
        error: *mut CFErrorRef,
    ) -> *const c_void;

    fn ODRecordVerifyPassword(
        record: *const c_void,
        password: CFStringRef,
        error: *mut CFErrorRef,
    ) -> bool;
}

pub(super) fn is_supported() -> bool {
    true
}

use super::ScreenState;

pub(crate) fn effective_uid() -> libc::uid_t {
    // SAFETY: always succeeds and takes no arguments.
    unsafe { libc::geteuid() }
}

/// # Safety
/// `object` must be a Core Foundation object this code retained, or null.
unsafe fn release(object: *const c_void) {
    if !object.is_null() {
        // SAFETY: guaranteed by the caller.
        unsafe { CFRelease(object) };
    }
}

pub(super) fn current_username() -> String {
    super::username_for_uid(effective_uid()).unwrap_or_default()
}

fn session_state(on_console: Option<bool>, locked: bool) -> ScreenState {
    match (on_console, locked) {
        (Some(true), true) => ScreenState::Locked,
        (Some(true), false) => ScreenState::Available,
        _ => ScreenState::Unavailable,
    }
}

/// A switched-out Aqua session is not visible.
pub(crate) fn screen_state() -> ScreenState {
    // SAFETY: a query without arguments. The result may be null.
    let raw = unsafe { CGSessionCopyCurrentDictionary() };
    if raw.is_null() {
        return ScreenState::Unavailable;
    }
    // SAFETY: CGSessionCopyCurrentDictionary returned a retained dictionary.
    let dict: CFDictionary<CFString, CFType> = unsafe { CFDictionary::wrap_under_create_rule(raw) };
    let boolean = |name| {
        let key = CFString::from_static_string(name);
        dict.find(&key)
            .and_then(|v| v.downcast::<CFBoolean>().map(bool::from))
    };
    session_state(
        boolean("kCGSSessionOnConsoleKey"),
        boolean("CGSSessionScreenIsLocked").unwrap_or(false),
    )
}

/// Verifies `(username, password)` directly against macOS OpenDirectory in-process
/// (`ODNodeCreateWithNodeType` -> `ODNodeCopyRecord` -> `ODRecordVerifyPassword`).
pub(super) fn verify_local_password(username: &str, password: &str) -> Result<(), String> {
    if username.trim().is_empty() {
        return Err("unlock_invalid_username: could not resolve local macOS username".to_string());
    }
    if password.is_empty() {
        return Err(
            "unlock_password_required: please enter this device's login password".to_string(),
        );
    }

    let cf_user = CFString::new(username);
    let cf_pass = CFString::new(password);

    for node_type in [OD_NODE_TYPE_AUTHENTICATION, OD_NODE_TYPE_LOCAL_NODES] {
        let mut node_err: CFErrorRef = ptr::null_mut();
        // SAFETY: a returned node or error is retained and released below.
        let node = unsafe {
            ODNodeCreateWithNodeType(ptr::null(), kODSessionDefault, node_type, &mut node_err)
        };
        // SAFETY: the call above set it to a retained error or left it null.
        unsafe { release(node_err as *const c_void) };
        if node.is_null() {
            continue;
        }

        let mut rec_err: CFErrorRef = ptr::null_mut();
        // SAFETY: `node` is not null, and the user name outlives the call.
        let record = unsafe {
            ODNodeCopyRecord(
                node,
                kODRecordTypeUsers,
                cf_user.as_concrete_TypeRef(),
                ptr::null(),
                &mut rec_err,
            )
        };
        // SAFETY: the call above set it to a retained error or left it null.
        unsafe { release(rec_err as *const c_void) };
        if record.is_null() {
            // SAFETY: created above and not used again.
            unsafe { release(node) };
            continue;
        }

        // Retry lookup on another node only if the record is missing. A second
        // authentication attempt can increment the account lockout counter.
        let mut auth_err: CFErrorRef = ptr::null_mut();
        // SAFETY: `record` is not null, and the password outlives the call.
        let ok =
            unsafe { ODRecordVerifyPassword(record, cf_pass.as_concrete_TypeRef(), &mut auth_err) };
        // SAFETY: the call above set it to a retained error or left it null.
        unsafe { release(auth_err as *const c_void) };
        // SAFETY: both were created above and are not used again.
        unsafe {
            release(record);
            release(node);
        }
        return password_result(ok);
    }
    Err("unlock_invalid_username: could not locate local macOS user record".to_string())
}

fn password_result(verified: bool) -> Result<(), String> {
    if verified {
        Ok(())
    } else {
        Err("unlock_invalid_password: the entered macOS login password is incorrect".to_string())
    }
}

/// The desktop host runs in the user's own session. The lock screen belongs to
/// that session as well, so it can be captured and takes the host's key events.
pub(super) fn lock_screen_reachable() -> bool {
    true
}

/// Nothing to install. The grants in System Settings are guided separately.
pub(super) async fn setup_reason() -> Option<String> {
    None
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPMAssertionDeclareUserActivity(
        name: CFStringRef,
        user_type: u32,
        assertion_id: *mut u32,
    ) -> i32;
}

/// Turns a sleeping display on. The host only keeps an awake one from sleeping,
/// and a sleeping display delivers no picture.
pub(crate) fn wake_display() {
    const LOCAL_USER: u32 = 0;
    let name = CFString::from_static_string("OpenBitFun remote desktop");
    let mut assertion = 0;
    // SAFETY: the name and the out-parameter outlive the call. macOS releases
    // this kind of assertion itself when the display idle time has passed.
    let status = unsafe {
        IOPMAssertionDeclareUserActivity(name.as_concrete_TypeRef(), LOCAL_USER, &mut assertion)
    };
    if status != 0 {
        log::warn!("Could not wake the display for remote desktop: {status}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_current_username_and_queries_lock_state() {
        assert!(!current_username().is_empty());
        let _state = screen_state();
    }

    #[test]
    fn missing_or_switched_out_session_is_never_an_unlock_target() {
        for console in [None, Some(false)] {
            for locked in [false, true] {
                assert_eq!(session_state(console, locked), ScreenState::Unavailable);
            }
        }
        assert_eq!(session_state(Some(true), true), ScreenState::Locked);
        assert_eq!(session_state(Some(true), false), ScreenState::Available);
    }

    #[test]
    fn maps_opendirectory_errors_without_authenticating_the_real_user() {
        assert!(password_result(true).is_ok());
        assert!(password_result(false)
            .unwrap_err()
            .starts_with("unlock_invalid_password"));
        assert!(verify_local_password("fixture", "")
            .unwrap_err()
            .starts_with("unlock_password_required"));
        assert!(verify_local_password("", "fixture")
            .unwrap_err()
            .starts_with("unlock_invalid_username"));
    }
}
