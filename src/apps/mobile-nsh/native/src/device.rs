//! What this phone is called: the name the account's other devices show
//! for it (the directory's device name and Link's display name), from the
//! platform's own model facts. No product rules; nothing the user typed.

/// The phone's name for the account's device lists.
///
/// - Android: the manufacturer and model (`Build.MANUFACTURER`,
///   `Build.MODEL`, read from `ro.product.*`), e.g. `Google Pixel 9`.
/// - iOS: the simulator's device name, else the hardware model
///   (`hw.machine`, e.g. `iPhone (iPhone17,1)`).
pub(crate) fn display_name() -> String {
    platform_name()
        .map(|name| clean(&name))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| fallback_name().to_string())
}

/// The Android system's device form factor, when available.
#[cfg(feature = "jbots")]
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

#[cfg(all(feature = "jbots", any(target_os = "android", test)))]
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

#[cfg(all(feature = "jbots", target_os = "android"))]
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

fn fallback_name() -> &'static str {
    if cfg!(target_os = "ios") {
        "iPhone"
    } else if cfg!(target_os = "android") {
        "Android phone"
    } else {
        "Phone"
    }
}

/// One line, no control characters, at most 64 characters.
fn clean(name: &str) -> String {
    let single: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut words = single.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((index, _)) = words.char_indices().nth(64) {
        words.truncate(index);
    }
    words.trim().to_string()
}

/// `manufacturer model`, without repeating a manufacturer the model already
/// names (`samsung` + `SM-S921B` → `Samsung SM-S921B`; `Google` + `Pixel 9`
/// → `Google Pixel 9`; `OnePlus` + `OnePlus 12` → `OnePlus 12`).
#[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
fn android_name(manufacturer: &str, model: &str) -> Option<String> {
    let manufacturer = manufacturer.trim();
    let model = model.trim();
    if model.is_empty() {
        return None;
    }
    if manufacturer.is_empty()
        || model
            .to_ascii_lowercase()
            .starts_with(&manufacturer.to_ascii_lowercase())
    {
        return Some(model.to_string());
    }
    let mut chars = manufacturer.chars();
    let manufacturer = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
        None => String::new(),
    };
    Some(format!("{manufacturer} {model}"))
}

#[cfg(target_os = "android")]
fn platform_name() -> Option<String> {
    android_name(
        &android_property("ro.product.manufacturer").unwrap_or_default(),
        &android_property("ro.product.model")?,
    )
}

#[cfg(target_os = "ios")]
fn platform_name() -> Option<String> {
    // The simulator names itself (`iPhone 16 Pro`).
    if let Ok(name) = std::env::var("SIMULATOR_DEVICE_NAME") {
        return Some(name);
    }
    let machine = sysctl_string(c"hw.machine")?;
    let family = ["iPhone", "iPad", "iPod"]
        .into_iter()
        .find(|family| machine.starts_with(family))
        .unwrap_or("iPhone");
    Some(format!("{family} ({machine})"))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn platform_name() -> Option<String> {
    None
}

#[cfg(target_os = "ios")]
fn sysctl_string(name: &std::ffi::CStr) -> Option<String> {
    let mut size: libc::size_t = 0;
    // SAFETY: a size query with a valid NUL-terminated name.
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 || size == 0 {
        return None;
    }
    let mut buffer = vec![0u8; size];
    // SAFETY: `buffer` holds `size` bytes.
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return None;
    }
    buffer.truncate(size);
    let text = std::ffi::CStr::from_bytes_until_nul(&buffer).ok()?;
    Some(text.to_string_lossy().into_owned())
}

/// An Android system property (`ro.product.model`, `debug.openbitfun.log`),
/// `None` when unset or empty.
#[cfg(target_os = "android")]
pub(crate) fn android_property(name: &str) -> Option<String> {
    let name = std::ffi::CString::new(name).ok()?;
    // PROP_VALUE_MAX is 92 bytes with the NUL.
    let mut value = [0 as std::ffi::c_char; 92];
    // SAFETY: a valid NUL-terminated name and a PROP_VALUE_MAX buffer.
    let length = unsafe { libc::__system_property_get(name.as_ptr(), value.as_mut_ptr()) };
    if length <= 0 {
        return None;
    }
    // SAFETY: the call wrote a NUL-terminated value into `value`.
    let text = unsafe { std::ffi::CStr::from_ptr(value.as_ptr()) };
    Some(text.to_string_lossy().trim().to_string()).filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "jbots")]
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

    #[cfg(feature = "jbots")]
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

    #[cfg(all(feature = "jbots", not(target_os = "android")))]
    #[test]
    fn nas_form_factor_is_unknown_off_android() {
        assert_eq!(form_factor(), None);
    }

    #[test]
    fn android_names_join_manufacturer_and_model_once() {
        assert_eq!(
            android_name("Google", "Pixel 9").as_deref(),
            Some("Google Pixel 9")
        );
        assert_eq!(
            android_name("samsung", "SM-S921B").as_deref(),
            Some("Samsung SM-S921B")
        );
        assert_eq!(
            android_name("OnePlus", "OnePlus 12").as_deref(),
            Some("OnePlus 12")
        );
        assert_eq!(android_name("", "Pixel").as_deref(), Some("Pixel"));
        assert_eq!(android_name("Google", " "), None);
    }

    #[test]
    fn names_are_one_short_line() {
        assert_eq!(clean("  Pixel\n9\t Pro "), "Pixel 9 Pro");
        assert_eq!(clean(&"x".repeat(100)).chars().count(), 64);
        assert!(!display_name().is_empty());
    }
}
