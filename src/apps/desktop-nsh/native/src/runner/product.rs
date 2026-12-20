//! Compile-time product identity for the native runner, independent of the backend.

fn configured(value: Option<&'static str>) -> Option<&'static str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

#[cfg(any(target_os = "macos", feature = "dev-server"))]
pub(super) fn display_name() -> Option<&'static str> {
    configured(option_env!("OPENBITFUN_PRODUCT_DISPLAY_NAME"))
}

#[cfg(any(windows, feature = "dev-server"))]
pub(super) fn bundle_id() -> Option<&'static str> {
    configured(option_env!("OPENBITFUN_PRODUCT_BUNDLE_ID"))
}

#[cfg(windows)]
pub(super) fn data_namespace() -> Option<&'static str> {
    configured(option_env!("OPENBITFUN_DATA_NAMESPACE"))
        .or_else(|| configured(option_env!("OPENBITFUN_PRODUCT_ID")))
}

#[cfg(target_os = "macos")]
pub(super) fn set_process_name() {
    use objc2_foundation::{NSProcessInfo, NSString};

    if let Some(name) = display_name() {
        NSProcessInfo::processInfo().setProcessName(&NSString::from_str(name));
    }
}

#[cfg(all(target_os = "macos", feature = "dev-server"))]
pub(super) fn icon_png() -> Option<std::path::PathBuf> {
    let path = std::path::PathBuf::from(configured(option_env!("OPENBITFUN_PRODUCT_ICON_PNG"))?);
    if path.is_absolute() && path.is_file() {
        Some(path)
    } else {
        eprintln!("openbitfun-nsh: OPENBITFUN_PRODUCT_ICON_PNG must point to an absolute PNG path");
        None
    }
}
