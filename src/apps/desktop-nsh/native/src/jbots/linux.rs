use super::{backend_library::BackendLibrary, bridge};

pub(super) fn start_bridge(
    native_registry: &mut nsh_core::element::Registry,
    backend: &'static BackendLibrary,
) {
    // GTK forwards secondary launches before creating an NSH engine. Only
    // the primary engine may open the profile, even during concurrent starts.
    if option_env!("OPENBITFUN_PRODUCT_ID") == Some("jbots") {
        let start = std::sync::Once::new();
        native_registry.setup(move || start.call_once(|| bridge::start(backend)));
    } else {
        bridge::start(backend);
    }
}
