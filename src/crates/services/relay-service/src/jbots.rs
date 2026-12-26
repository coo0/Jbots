//! Independent JBots account identity. HTTP routes are relative to the public
//! HTTPS account API base; administrative operations require local DB access.

mod bootstrap;
#[path = "jbots/account/enrollment.rs"]
pub(crate) mod enrollment;
pub use bootstrap::bootstrap;
pub use store::{
    has_gateway_bindings, migrate_bindings, migration_required, save_binding, set_binding,
};
mod http;
#[path = "jbots/devices/management.rs"]
mod management;
pub(crate) use management::management_devices;
#[path = "jbots/devices/remove.rs"]
mod remove;
#[path = "jbots/account/revocations.rs"]
pub(crate) mod revocations;
#[path = "jbots/storage/store.rs"]
mod store;
pub(crate) use remove::delete_account;
pub(crate) use store::{
    list_gateway_accounts, reveal_binding, reveal_gateway_binding, save_gateway_protected,
    save_protected,
};
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use store::{binding_materials, start_bound, AccessKeyStart};

use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};

pub use store::{
    admin_create, admin_list, admin_update, approve_join, create_group, revoke_device, rotate_key,
};
pub(crate) use store::{list_accounts, open_pool, save_remark, verified_group, BindingError};

/// Builds the JBots identity router. The reverse proxy strips the configured
/// base path before forwarding traffic to these routes.
pub async fn router(base: &str, db_path: &std::path::Path) -> anyhow::Result<axum::Router> {
    let origin = http::public_origin(base)?;
    Ok(http::router(base, Some(origin), open_pool(db_path).await?))
}

/// Fresh server signing seed for a new standalone installation.
pub fn new_issuer_seed() -> anyhow::Result<String> {
    random_hex::<32>()
}

fn random_hex<const N: usize>() -> anyhow::Result<String> {
    use std::fmt::Write as _;
    let mut bytes = [0; N];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| anyhow::anyhow!("JBots identity could not obtain OS randomness"))?;
    let mut value = String::with_capacity(N * 2);
    for byte in bytes {
        write!(&mut value, "{byte:02x}")?;
    }
    Ok(value)
}

fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn digest(kind: &'static [u8], value: &str) -> Vec<u8> {
    let mut hash = Sha256::new();
    hash.update(b"jbots-identity-v1\0");
    hash.update(kind);
    hash.update(b"\0");
    hash.update(value.as_bytes());
    hash.finalize().to_vec()
}

pub(crate) fn native_router(pool: sqlx::SqlitePool) -> axum::Router {
    http::router("", None, pool)
}
