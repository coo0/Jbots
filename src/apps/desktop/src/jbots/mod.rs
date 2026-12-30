//! Desktop host adapters. Mesh, Fleet and login internals stay private to their owners.
pub(crate) mod account;
pub(crate) mod devices;
pub(crate) mod updates;

pub(crate) fn enabled() -> bool {
    option_env!("JBOTS_SERVICES") == Some("1")
}

/// Screen control is separate from JBots' existing OBP account control.
pub(crate) fn remote_desktop_enabled() -> bool {
    !enabled() && openbitfun_services_core::product_identity::product_id() != "jbots"
}

pub(crate) fn command_disabled(command: &str) -> bool {
    command.starts_with("remote_desktop_") && !remote_desktop_enabled()
}
