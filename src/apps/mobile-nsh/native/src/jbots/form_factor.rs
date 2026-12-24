#[cfg(target_os = "android")]
use super::android_property;

/// The Android system's device form factor, when available.
pub(crate) fn form_factor() -> Option<&'static str> {
    #[cfg(target_os = "android")]
    {
        android_form_factor(
            android_property("ro.build.characteristics").as_deref(),
            android_smallest_screen_width_dp,
        )
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

#[cfg(any(target_os = "android", test))]
fn android_form_factor(
    characteristics: Option<&str>,
    smallest_width_dp: impl FnOnce() -> Option<i32>,
) -> Option<&'static str> {
    let mut tablet = false;
    let mut phone = false;
    for characteristic in characteristics
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
    {
        match characteristic {
            "tablet" => tablet = true,
            "phone" => phone = true,
            _ => {}
        }
    }
    match (tablet, phone) {
        (true, false) => Some("tablet"),
        (false, true) => Some("phone"),
        (true, true) => None,
        (false, false) => match smallest_width_dp()? {
            600.. => Some("tablet"),
            1..=599 => Some("phone"),
            _ => None,
        },
    }
}

#[cfg(target_os = "android")]
fn android_smallest_screen_width_dp() -> Option<i32> {
    let android = std::panic::catch_unwind(ndk_context::android_context).ok()?;
    // SAFETY: NSH registers the live process JVM; from_raw rejects a null pointer.
    let vm = unsafe { jni::JavaVM::from_raw(android.vm().cast()) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    // System resources avoid Activity window overrides, and smallest width is
    // independent of rotation. No Java references escape the local frame.
    let width = env.with_local_frame(16, |env| -> jni::errors::Result<Option<i32>> {
        let resources = env
            .call_static_method(
                "android/content/res/Resources",
                "getSystem",
                "()Landroid/content/res/Resources;",
                &[],
            )?
            .l()?;
        if resources.is_null() {
            return Ok(None);
        }
        let configuration = env
            .call_method(
                &resources,
                "getConfiguration",
                "()Landroid/content/res/Configuration;",
                &[],
            )?
            .l()?;
        if configuration.is_null() {
            return Ok(None);
        }
        Ok(Some(
            env.get_field(&configuration, "smallestScreenWidthDp", "I")?
                .i()?,
        ))
    });
    // Check even if a JNI call appeared to succeed or PushLocalFrame failed.
    if env.exception_check().ok()? {
        let _ = env.exception_clear();
        return None;
    }
    width.ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nas_form_factor_prefers_explicit_characteristics() {
        let unused_width = || panic!("explicit characteristics must not query JNI");
        assert_eq!(
            android_form_factor(Some("nosdcard, tablet"), unused_width),
            Some("tablet")
        );
        assert_eq!(
            android_form_factor(Some("phone,nosdcard"), unused_width),
            Some("phone")
        );
        assert_eq!(
            android_form_factor(Some("tablet,phone"), unused_width),
            None
        );
    }

    #[test]
    fn nas_form_factor_uses_valid_system_width_when_unspecified() {
        assert_eq!(android_form_factor(None, || Some(599)), Some("phone"));
        assert_eq!(
            android_form_factor(Some("default"), || Some(600)),
            Some("tablet")
        );
        assert_eq!(android_form_factor(None, || Some(0)), None);
        assert_eq!(android_form_factor(None, || Some(-1)), None);
        assert_eq!(android_form_factor(None, || None), None);
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn nas_form_factor_is_unknown_off_android() {
        assert_eq!(form_factor(), None);
    }
}
