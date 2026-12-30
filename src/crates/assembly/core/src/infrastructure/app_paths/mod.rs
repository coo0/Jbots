//! Application path infrastructure.
//!
//! Centralizes path policy for user data, caches, sessions, and workspace-adjacent storage.

pub mod path_manager;
mod remote_migration;

#[cfg(target_env = "ohos")]
pub use openbitfun_services_core::ohos;

pub use path_manager::{get_path_manager_arc, try_get_path_manager_arc, PathManager, StorageLevel};
