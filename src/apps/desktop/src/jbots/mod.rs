//! Desktop host adapters. Mesh, Fleet and login internals stay private to their owners.
pub(crate) mod account;
pub(crate) mod devices;
pub(crate) mod updates;

pub(crate) fn enabled() -> bool {
    option_env!("JBOTS_SERVICES") == Some("1")
}
