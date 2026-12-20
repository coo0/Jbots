//! Shared resolution rules for product-owned storage.

use crate::product_identity::{data_namespace, hidden_data_directory, product_id};
use std::ffi::OsString;
use std::path::PathBuf;

pub fn user_root_override() -> Option<PathBuf> {
    resolve_override("OPENBITFUN_USER_ROOT", "OPENBITFUN_E2E_USER_ROOT")
}

pub fn home_override() -> Option<PathBuf> {
    resolve_override("OPENBITFUN_HOME", "OPENBITFUN_E2E_HOME")
}

fn resolve_override(primary: &str, e2e: &str) -> Option<PathBuf> {
    nonempty_path(std::env::var_os(primary)).or_else(|| nonempty_path(std::env::var_os(e2e)))
}

fn nonempty_path(value: Option<OsString>) -> Option<PathBuf> {
    value.filter(|path| !path.is_empty()).map(PathBuf::from)
}

/// Whether this build owns the historical OpenBitFun storage and release channel.
pub fn is_upstream_product() -> bool {
    is_upstream_identity(product_id(), data_namespace(), hidden_data_directory())
}

fn is_upstream_identity(id: &str, namespace: &str, hidden: &str) -> bool {
    (id, namespace, hidden) == ("openbitfun", "openbitfun", ".openbitfun")
}

/// Name of the platform local-data folder for older OpenBitFun storage.
pub fn local_data_directory_name() -> &'static str {
    if is_upstream_product() {
        "OpenBitFun"
    } else {
        data_namespace()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_historical_identity_owns_upstream_storage() {
        assert!(is_upstream_identity(
            "openbitfun",
            "openbitfun",
            ".openbitfun"
        ));
        assert!(!is_upstream_identity("jbots", "jbots", ".jbots"));
        assert!(!is_upstream_identity("jbots", "openbitfun", ".openbitfun"));
        assert!(!is_upstream_identity("openbitfun", "jbots", ".jbots"));
        assert!(!is_upstream_identity("openbitfun", "openbitfun", ".jbots"));
    }

    #[test]
    fn empty_overrides_are_not_paths() {
        assert_eq!(nonempty_path(Some(OsString::new())), None);
        assert_eq!(nonempty_path(None), None);
        assert_eq!(
            nonempty_path(Some("profile".into())),
            Some("profile".into())
        );
    }
}
