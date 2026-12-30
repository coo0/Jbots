//! HarmonyOS PC screen sharing. The Stage ability handles permission prompts,
//! screenshot and OCR. Input uses the system's revocable foreground grant.
use super::{
    control_session,
    displays::{DisplayInfo, Screen},
    ocr_context,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use openbitfun_agent_tools::computer_use_host::{
    error::{OpenBitFunError, OpenBitFunResult},
    AppInputSettle, AppInputSettlePolicy, ComputerScreenshot, OcrTextMatch,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    ffi::{c_char, CString},
    sync::{Arc, Mutex, OnceLock},
};
use tokio::sync::oneshot;

type WindowService = fn(String) -> Result<String, String>;
static WINDOW: OnceLock<WindowService> = OnceLock::new();
static SESSION: Mutex<Option<Arc<SurfaceSession>>> = Mutex::new(None);
static AUTH: Mutex<Option<oneshot::Sender<bool>>> = Mutex::new(None);

pub fn register_window_service(service: WindowService) {
    let _ = WINDOW.set(service);
}

fn system(request: Value) -> Result<String, String> {
    WINDOW
        .get()
        .ok_or("[CONTROL_UNAVAILABLE] No HarmonyOS window")?(request.to_string())
}

async fn call(request: Value) -> Result<String, String> {
    control_session::spawn_blocking(move || system(request))
        .await
        .map_err(|e| e.to_string())?
}

unsafe extern "C" {
    fn obf_request_input() -> i32;
    fn obf_input_allowed() -> bool;
    fn OH_Input_CancelInjection();
    fn obf_pointer_location(display: *mut i32, x: *mut f64, y: *mut f64) -> i32;
    fn obf_display_matches(id: u32, x: i32, y: i32, width: u32, height: u32) -> bool;
    fn obf_mouse_event(
        display: i32,
        x: i32,
        y: i32,
        button: i32,
        down: bool,
        dx: f32,
        dy: f32,
    ) -> i32;
    fn obf_key_code(name: *const c_char, shift: *mut bool) -> i32;
    fn obf_key_event(key: i32, down: bool) -> i32;
}

#[no_mangle]
extern "C" fn obf_ohos_authorized(granted: bool) {
    if let Some(reply) = AUTH.lock().unwrap().take() {
        let _ = reply.send(granted);
    }
}

fn input_result(status: i32) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("[INPUT_FAILED] HarmonyOS input error {status}"))
    }
}

pub(super) fn display_target(id: u32) -> String {
    format!("portal:/harmonyos/{id}")
}

pub(super) struct SurfaceSession {
    generation: u64,
    pub(super) display: DisplayInfo,
    input: bool,
}

pub(super) async fn start_on_display(input: bool, selected: Option<&str>) -> Result<(), String> {
    let token = control_session::capture_token()?;
    let generation = control_session::snapshot().generation;
    call(json!({"op": "authorizeScreen"})).await?;
    control_session::with_token(token, control_session::capture_allowed)?;
    // Re-resolve the selected display after permission prompts. Never fall
    // back to another screen if a monitor was unplugged while waiting.
    let display = Screen::all()?
        .into_iter()
        .map(|screen| screen.display_info)
        .find(|d| selected.map_or(d.is_primary, |target| display_target(d.id) == target))
        .ok_or("[DISPLAY_UNAVAILABLE] The selected HarmonyOS display is no longer attached")?;
    if input {
        let (send, rx) = oneshot::channel();
        *AUTH.lock().unwrap() = Some(send);
        if let Err(error) = input_result(unsafe { obf_request_input() }) {
            AUTH.lock().unwrap().take();
            return Err(error);
        }
        if !rx.await.unwrap_or(false) {
            return Err(
                "[AUTHORIZATION_CANCELLED] HarmonyOS did not authorize foreground input".into(),
            );
        }
    }
    let surface = Arc::new(SurfaceSession {
        generation,
        display,
        input,
    });
    let mut session = SESSION.lock().unwrap();
    control_session::with_token(token, || {
        control_session::capture_allowed()?;
        control_session::bind_target(surface.target_identity())
    })?;
    *session = Some(surface);
    Ok(())
}

pub(super) fn stop_session() {
    let pending = AUTH.lock().unwrap().take().is_some();
    let session = SESSION.lock().unwrap().take();
    if pending || session.is_some_and(|s| s.input) {
        unsafe { OH_Input_CancelInjection() };
    }
}

pub(super) fn session_is_active() -> bool {
    SESSION.lock().unwrap().is_some()
}

pub(super) fn active_display() -> Option<u32> {
    SESSION
        .lock()
        .unwrap()
        .as_ref()
        .map(|surface| surface.display.id)
}

pub(super) fn session_has_input_consent() -> bool {
    SESSION.lock().unwrap().as_ref().is_some_and(|s| s.input) && unsafe { obf_input_allowed() }
}

pub(super) fn session() -> Result<Option<Arc<SurfaceSession>>, String> {
    let surface = SESSION
        .lock()
        .unwrap()
        .clone()
        .ok_or("[CONTROL_REQUIRED] Share the HarmonyOS desktop first")?;
    surface.check()?;
    Ok(Some(surface))
}

pub(super) fn require_legacy_x11() -> Result<(), String> {
    Err("[CONTROL_REQUIRED] HarmonyOS requires an authorized desktop session".into())
}

pub(super) fn button_code(button: &str) -> Result<i32, String> {
    match button.to_ascii_lowercase().as_str() {
        "left" => Ok(0),
        "middle" => Ok(1),
        "right" => Ok(2),
        _ => Err(format!("[INVALID_BUTTON] Unknown pointer button {button}")),
    }
}

pub(super) fn pointer() -> Result<(i32, f64, f64), String> {
    let (mut id, mut x, mut y) = (0, 0., 0.);
    input_result(unsafe { obf_pointer_location(&mut id, &mut x, &mut y) })?;
    let display = Screen::all()?
        .into_iter()
        .map(|screen| screen.display_info)
        .find(|d| d.id == id as u32)
        .ok_or("[DISPLAY_UNAVAILABLE] Pointer display disappeared")?;
    Ok((id, x + f64::from(display.x), y + f64::from(display.y)))
}

impl SurfaceSession {
    pub(super) fn target_identity(&self) -> String {
        display_target(self.display.id)
    }

    pub(super) fn logical_size(&self) -> Option<(i32, i32)> {
        Some((self.display.width as i32, self.display.height as i32))
    }

    fn check(&self) -> Result<(), String> {
        control_session::capture_allowed()?;
        let current = control_session::snapshot();
        if current.generation != self.generation
            || current.target.as_deref() != Some(&self.target_identity())
        {
            return Err("[CONTROL_SESSION_STOPPED] The shared display changed".into());
        }
        let d = &self.display;
        if !unsafe { obf_display_matches(d.id, d.x, d.y, d.width, d.height) } {
            return Err("[STALE_CAPTURE] Display geometry changed. Restart desktop sharing before continuing.".into());
        }
        Ok(())
    }

    fn input_allowed(&self) -> Result<(), String> {
        self.check()?;
        control_session::foreground_allowed()?;
        if !self.input || !unsafe { obf_input_allowed() } {
            return Err("[INPUT_DENIED] HarmonyOS foreground input is not authorized".into());
        }
        Ok(())
    }

    pub(super) async fn capture(&self) -> Result<Vec<u8>, String> {
        self.check()?;
        let jpeg = call(json!({"op":"capture", "id":self.display.id})).await?;
        self.check()?;
        STANDARD.decode(jpeg).map_err(|e| e.to_string())
    }

    pub(super) async fn wait_settled(
        &self,
        _: AppInputSettlePolicy,
    ) -> Result<AppInputSettle, String> {
        self.check()?;
        Ok(AppInputSettle::unavailable(
            "HarmonyOS captures individual frames without a repaint stream",
        ))
    }

    fn location(&self) -> Result<(i32, i32), String> {
        // The user can move the physical pointer between actions. Always
        // query its display-local position instead of replaying our last move.
        let (mut id, mut x, mut y) = (0, 0., 0.);
        input_result(unsafe { obf_pointer_location(&mut id, &mut x, &mut y) })?;
        if id as u32 != self.display.id {
            return Err("[CAPTURE_TARGET_MISMATCH] Move the pointer to the shared display".into());
        }
        Ok((x.round() as i32, y.round() as i32))
    }

    pub(super) async fn move_pointer(&self, x: f64, y: f64) -> Result<(), String> {
        self.input_allowed()?;
        let x = (x - f64::from(self.display.x)).round();
        let y = (y - f64::from(self.display.y)).round();
        if !(0.0..f64::from(self.display.width)).contains(&x)
            || !(0.0..f64::from(self.display.height)).contains(&y)
        {
            return Err("[INPUT_OUT_OF_BOUNDS] Pointer is outside the shared display".into());
        }
        input_result(unsafe {
            obf_mouse_event(
                self.display.id as i32,
                x as i32,
                y as i32,
                -1,
                false,
                0.,
                0.,
            )
        })
    }

    pub(super) async fn move_relative(&self, dx: i32, dy: i32) -> Result<(), String> {
        let (x, y) = self.location()?;
        self.move_pointer(
            f64::from(self.display.x) + f64::from(x) + f64::from(dx),
            f64::from(self.display.y) + f64::from(y) + f64::from(dy),
        )
        .await
    }

    pub(super) async fn button(&self, button: i32, down: bool) -> Result<(), String> {
        self.input_allowed()?;
        let (x, y) = self.location()?;
        input_result(unsafe { obf_mouse_event(self.display.id as i32, x, y, button, down, 0., 0.) })
    }

    pub(super) async fn scroll(&self, dx: f64, dy: f64) -> Result<(), String> {
        self.input_allowed()?;
        let (x, y) = self.location()?;
        input_result(unsafe {
            obf_mouse_event(
                self.display.id as i32,
                x,
                y,
                -1,
                false,
                dx as f32,
                dy as f32,
            )
        })
    }

    pub(super) async fn key_chord(&self, keys: &[String]) -> Result<(), String> {
        self.with_keys(keys, || Ok(()))
    }

    pub(super) fn modified_click(
        &self,
        modifiers: &[String],
        button: &str,
        count: u8,
    ) -> Result<(), String> {
        for key in modifiers {
            if !matches!(
                key.to_ascii_lowercase().as_str(),
                "ctrl"
                    | "control"
                    | "shift"
                    | "alt"
                    | "option"
                    | "meta"
                    | "super"
                    | "cmd"
                    | "command"
                    | "win"
            ) {
                return Err(format!("[INVALID_KEY] Unknown click modifier {key}"));
            }
        }
        let code = button_code(button)?;
        let (x, y) = self.location()?;
        self.with_keys(modifiers, || {
            for _ in 0..count {
                self.input_allowed()?;
                for down in [true, false] {
                    input_result(unsafe {
                        obf_mouse_event(self.display.id as i32, x, y, code, down, 0., 0.)
                    })?;
                }
            }
            Ok(())
        })
    }

    // Keep the down/action/up sequence synchronous so cancellation or a
    // rejected input cannot abandon modifiers before the release pass.
    fn with_keys(
        &self,
        keys: &[String],
        action: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        self.input_allowed()?;
        let mut codes = Vec::with_capacity(keys.len());
        for key in keys {
            let mut name = key.to_ascii_lowercase();
            if name.len() > 1 {
                name.retain(|ch| ch != '_');
                if matches!(
                    name.as_str(),
                    "arrowup" | "arrowdown" | "arrowleft" | "arrowright"
                ) {
                    name.drain(.."arrow".len());
                }
            }
            let name = CString::new(name).map_err(|e| e.to_string())?;
            let mut shifted = false;
            let code = unsafe { obf_key_code(name.as_ptr(), &mut shifted) };
            if code < 0 {
                return Err(format!("[INVALID_KEY] Unknown key {key}"));
            }
            if shifted {
                let shift = unsafe { obf_key_code(c"shift".as_ptr(), &mut shifted) };
                if !codes.contains(&shift) {
                    codes.push(shift);
                }
            }
            codes.push(code);
        }
        let mut result = Ok(());
        let mut pressed = 0;
        for code in &codes {
            result = input_result(unsafe { obf_key_event(*code, true) });
            if result.is_err() {
                break;
            }
            pressed += 1;
        }
        result = result.and_then(|()| action());
        for code in codes[..pressed].iter().rev() {
            result = result.and(input_result(unsafe { obf_key_event(*code, false) }));
        }
        result
    }

    pub(super) async fn type_text(&self, text: &str) -> Result<(), String> {
        self.input_allowed()?;
        call(json!({"op": "pasteText", "text": text})).await?;
        self.key_chord(&["ctrl".into(), "v".into()]).await
    }
}

pub(super) fn ocr(
    shot: &ComputerScreenshot,
    query: Option<&str>,
) -> OpenBitFunResult<Vec<OcrTextMatch>> {
    #[derive(Deserialize)]
    struct Line {
        text: String,
        left: f64,
        top: f64,
        width: f64,
        height: f64,
    }
    let result = system(json!({"op":"recognize", "image": STANDARD.encode(&shot.bytes)}))
        .map_err(OpenBitFunError::tool)?;
    let lines: Vec<Line> =
        serde_json::from_str(&result).map_err(|e| OpenBitFunError::tool(e.to_string()))?;
    let hits = lines
        .into_iter()
        .filter_map(|line| {
            ocr_context::image_box_to_global_match(
                // Core Vision provides rectangles without scores. Use the same rank weight as Windows OCR.
                shot,
                line.text,
                0.8,
                line.left,
                line.top,
                line.width,
                line.height,
            )
        })
        .collect();
    Ok(match query {
        Some(query) => ocr_context::filter_and_rank(query, hits),
        None => hits,
    })
}
