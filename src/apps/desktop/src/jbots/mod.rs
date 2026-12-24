//! Desktop host adapters. Mesh, Fleet and login internals stay private to their owners.
pub(crate) mod account;
pub(crate) mod devices;

pub(crate) fn enabled() -> bool {
    option_env!("JBOTS_SERVICES") == Some("1")
}

pub(crate) fn configured_feed() -> Option<(&'static str, Option<&'static str>, &'static str)> {
    let primary = option_env!("JBOTS_UPDATE_URL")?.trim();
    let key = option_env!("JBOTS_UPDATE_PUBKEY")?.trim();
    let fallback = option_env!("JBOTS_UPDATE_FALLBACK")
        .map(str::trim)
        .filter(|url| !url.is_empty() && *url != primary);
    (!primary.is_empty() && !key.is_empty()).then_some((primary, fallback, key))
}
