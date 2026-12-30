//! The Stage ability supplies the window and the system dialogs before
//! loading the NSH scene. Calls in either direction never wait on the UI thread.
use crate::backend_library::{BackendLibrary, ResultCallback, BACKEND_STATUS_OK};
use napi_ohos::{
    bindgen_prelude::{
        register_module_export_hook, spawn, AsyncTask, FromNapiValue, Function, Object, Promise,
    },
    threadsafe_function::ThreadsafeFunction,
    Env, Status, Task,
};
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};

type RequestFn = extern "C" fn(*const u8, usize, ResultCallback, *mut c_void);
pub(crate) type ConfigureFn = unsafe extern "C" fn(i32, bool, RequestFn, *const u8, usize) -> bool;
type Handler = ThreadsafeFunction<String, Promise<String>, String, Status, false>;
static HANDLER: Mutex<Option<Arc<Handler>>> = Mutex::new(None);
static BACKEND: OnceLock<&'static BackendLibrary> = OnceLock::new();

pub(crate) async fn call(request: String) -> Result<String, String> {
    let handler = HANDLER
        .lock()
        .map_err(|e| e.to_string())?
        .clone()
        .ok_or("HarmonyOS window is not available")?;
    let response = handler
        .call_async(request)
        .await
        .map_err(|e| e.to_string())?;
    response.await.map_err(|e| e.to_string())
}

extern "C" fn request(data: *const u8, len: usize, reply: ResultCallback, ctx: *mut c_void) {
    // SAFETY: the backend lends the request bytes for the duration of this call.
    let json =
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(data, len) }).into_owned();
    let address = ctx as usize;
    spawn(async move {
        let (status, result) = match call(json).await {
            Ok(value) => (BACKEND_STATUS_OK, value),
            Err(error) => (1, error),
        };
        reply(
            address as *mut c_void,
            status,
            result.as_ptr(),
            result.len(),
        );
    });
}

// NSH owns the sole N-API module registration for this shared library.
// Using #[napi] in this second crate would register another module under
// the Rust crate name, not the soname loaded by the Stage.
#[napi_derive_ohos::module_init]
fn register_desktop_exports() {
    register_module_export_hook(|raw, exports| {
        let env = Env::from_raw(raw);
        // SAFETY: napi-ohos supplies the export object of the loading module.
        let mut object = unsafe { Object::from_napi_value(raw, exports)? };
        object.set(
            "startDesktop",
            env.create_function_from_closure::<(), _, _>("startDesktop", |ctx| {
                start_desktop(ctx.get(0)?, ctx.get(1)?, ctx.get(2)?, ctx.get(3)?)
            })?,
        )?;
        object.set(
            "updateDesktopWindow",
            env.create_function_from_closure::<(), _, _>("updateDesktopWindow", |ctx| {
                update_desktop_window(ctx.get(0)?, ctx.get(1)?);
                Ok(())
            })?,
        )?;
        object.set(
            "launchShortcut",
            env.create_function_from_closure::<(), _, _>("launchShortcut", |ctx| {
                launch_shortcut(ctx.get(0)?);
                Ok(())
            })?,
        )?;
        object.set(
            "stopDesktop",
            env.create_function_from_closure::<(), _, _>("stopDesktop", |_| {
                Ok(AsyncTask::new(StopDesktop))
            })?,
        )?;
        Ok(exports)
    });
}

fn start_desktop(
    window: i32,
    dark: bool,
    directories: String,
    callback: Function<'_, String, Promise<String>>,
) -> napi_ohos::Result<()> {
    let handler = callback
        .build_threadsafe_function::<String>()
        .callee_handled::<false>()
        .build()?;
    *HANDLER
        .lock()
        .map_err(|e| napi_ohos::Error::from_reason(e.to_string()))? = Some(Arc::new(handler));
    if BACKEND.get().is_none() {
        let backend = BackendLibrary::load().map_err(|error| {
            crate::fail(error.clone());
            napi_ohos::Error::from_reason(error)
        })?;
        // SAFETY: configure and the callback use the same product-private ABI.
        if !unsafe {
            (backend.configure)(
                window,
                dark,
                request,
                directories.as_ptr(),
                directories.len(),
            )
        } {
            crate::fail("Invalid HarmonyOS application directories".into());
            return Err(napi_ohos::Error::from_reason(
                "Invalid HarmonyOS application directories",
            ));
        }
        if BACKEND.set(backend).is_ok() {
            crate::bridge::start(backend);
        }
    } else {
        update_desktop_window(window, dark);
    }
    Ok(())
}

fn launch_shortcut(id: String) {
    if let Some(backend) = BACKEND.get() {
        // SAFETY: the backend copies the ID before returning.
        unsafe { (backend.launch_shortcut)(id.as_ptr(), id.len()) };
    }
}

fn update_desktop_window(window: i32, dark: bool) {
    if let Some(backend) = BACKEND.get() {
        unsafe { (backend.configure)(window, dark, request, std::ptr::null(), 0) };
    }
}

struct StopDesktop;

impl Task for StopDesktop {
    type Output = ();
    type JsValue = ();

    fn compute(&mut self) -> napi_ohos::Result<()> {
        if let Ok(mut handler) = HANDLER.lock() {
            handler.take();
        }
        if let Some(backend) = BACKEND.get() {
            // UIAbility.onDestroy waits for this task off the ArkUI thread.
            backend.shutdown(10_000);
        }
        Ok(())
    }

    fn resolve(&mut self, _env: Env, _: ()) -> napi_ohos::Result<()> {
        Ok(())
    }
}
