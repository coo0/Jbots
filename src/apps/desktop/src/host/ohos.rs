//! The Stage ability supplies its sandbox and the window service before
//! starting the desktop runtime. The NSH runner retains the ArkTS callback.
use openbitfun_services_core::ohos::{Directories, SystemAction, DIRECTORIES, SYSTEM_ACTION};
use serde_json::json;
use std::ffi::c_void;
use std::sync::{
    atomic::{AtomicBool, AtomicI32, Ordering},
    mpsc, OnceLock,
};

type Reply = extern "C" fn(*mut c_void, i32, *const u8, usize);
type Request = extern "C" fn(*const u8, usize, Reply, *mut c_void);
type Sender = mpsc::Sender<Result<String, String>>;
static WINDOW: AtomicI32 = AtomicI32::new(0);
static DARK: AtomicBool = AtomicBool::new(false);
static REQUEST: OnceLock<Request> = OnceLock::new();

#[no_mangle]
pub(crate) unsafe extern "C" fn obf_backend_ohos_window(
    id: i32,
    dark: bool,
    request: Request,
    data: *const u8,
    len: usize,
) -> bool {
    if len != 0 {
        // SAFETY: startDesktop lends a JSON tuple of absolute directories until return.
        let Ok((files, resources, temp)) =
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(data, len) })
        else {
            return false;
        };
        let _ = DIRECTORIES.set(Directories {
            files,
            resources,
            temp,
        });
        let _ = REQUEST.set(request);
        let _ = SYSTEM_ACTION.set(|action| {
            let request = match action {
                SystemAction::OpenApp(app) => json!({"op":"openApp", "app":app}),
                SystemAction::OpenUrl(url) => json!({"op":"openUrl", "url":url}),
                SystemAction::OpenFile {
                    path,
                    directory,
                    app,
                } => {
                    json!({"op":"openFile", "path":path, "directory":directory, "app":app})
                }
                SystemAction::ClipboardRead => json!({"op":"readText"}),
                SystemAction::ClipboardWrite(text) => json!({"op":"pasteText", "text":text}),
            };
            call(request.to_string())
        });
        openbitfun_computer_use::register_window_service(call);
    }
    WINDOW.store(id, Ordering::Relaxed);
    DARK.store(dark, Ordering::Relaxed);
    true
}

extern "C" fn reply(ctx: *mut c_void, status: i32, data: *const u8, len: usize) {
    // SAFETY: the runner returns the same sender exactly once, with borrowed UTF-8.
    let sender = unsafe { Box::from_raw(ctx.cast::<Sender>()) };
    let text =
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(data, len) }).into_owned();
    let _ = sender.send(if status == 0 { Ok(text) } else { Err(text) });
}

pub(crate) fn call(json: String) -> Result<String, String> {
    let request = REQUEST.get().ok_or("HarmonyOS window is unavailable")?;
    let (sender, receiver) = mpsc::channel::<Result<String, String>>();
    request(
        json.as_ptr(),
        json.len(),
        reply,
        Box::into_raw(Box::new(sender)).cast(),
    );
    receiver.recv().map_err(|e| e.to_string())?
}

pub(crate) fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

pub(crate) fn window_id() -> i32 {
    WINDOW.load(Ordering::Relaxed)
}
