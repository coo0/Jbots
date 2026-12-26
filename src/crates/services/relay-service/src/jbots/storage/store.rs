use super::{digest, is_hex, random_hex};
use anyhow::{ensure, Context, Result};
use axum::http::StatusCode;
use rand::{rngs::OsRng, RngCore};
use ring::{
    aead::{Aad, LessSafeKey, Nonce},
    pbkdf2,
};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    ConnectOptions, Connection, SqliteConnection, SqlitePool,
};
use std::{collections::HashMap, io::ErrorKind, num::NonZeroU32, path::Path, time::Duration};

const TICKET_TTL: i64 = 15 * 60;
const ACCESS_TTL: i64 = 15 * 60;
const REFRESH_TTL: i64 = 30 * 24 * 60 * 60;
const MAX_TICKETS: i64 = 4096;
const APPLICATION_ID: i64 = 0x4a42_4f54;
const BINDING_ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const MAX_BINDINGS: i64 = 32;
const IDENTITY_VERSION: i64 = 3;

fn identity_options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5))
        .disable_statement_logging()
}

fn identity_path(path: &Path) -> Result<std::path::PathBuf> {
    ensure!(
        !path.as_os_str().is_empty(),
        "Missing JBots identity database path"
    );
    ensure!(
        path != Path::new(":memory:"),
        "JBots identity requires a persistent database"
    );
    Ok(std::path::absolute(path)?)
}

const BINDING_SCHEMA: &str = r#"
CREATE TABLE nas_binding_salt (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    salt BLOB NOT NULL CHECK (length(salt) = 16)
);
CREATE TABLE nas_bindings (
    group_id TEXT NOT NULL PRIMARY KEY REFERENCES groups(id),
    material BLOB NOT NULL UNIQUE CHECK (length(material) = 32)
);
"#;

const LEGACY_BINDING_MIGRATION: &str = r#"
INSERT INTO nas_binding_salt(singleton, salt) SELECT singleton, salt FROM nas_binding;
INSERT INTO nas_bindings(group_id, material) SELECT group_id, material FROM nas_binding;
DROP TABLE nas_binding;
"#;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS groups (
    id TEXT NOT NULL PRIMARY KEY,
    key_hash BLOB NOT NULL UNIQUE,
    bootstrapped INTEGER NOT NULL DEFAULT 0 CHECK (bootstrapped IN (0, 1))
);
CREATE TABLE IF NOT EXISTS tickets (
    id TEXT NOT NULL PRIMARY KEY,
    secret_hash BLOB NOT NULL,
    expires_at INTEGER NOT NULL,
    group_id TEXT REFERENCES groups(id),
    approved INTEGER NOT NULL DEFAULT 0 CHECK (approved IN (0, 1))
);
CREATE INDEX IF NOT EXISTS ticket_expiry ON tickets(expires_at);
CREATE INDEX IF NOT EXISTS ticket_group ON tickets(group_id);
CREATE TABLE IF NOT EXISTS devices (
    id TEXT NOT NULL PRIMARY KEY,
    group_id TEXT NOT NULL REFERENCES groups(id),
    access_hash BLOB NOT NULL UNIQUE,
    refresh_hash BLOB NOT NULL UNIQUE,
    access_expires_at INTEGER NOT NULL,
    refresh_expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS device_expiry ON devices(refresh_expires_at);
"#;

// Keep the first-enrollment exception only for groups from the original flow.
// Defaults also preserve the meaning of already-issued tickets and devices.
const GROUP_POLICY_MIGRATION: &str = r#"
ALTER TABLE groups ADD COLUMN name TEXT;
ALTER TABLE groups ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1));
ALTER TABLE groups ADD COLUMN approval_required INTEGER NOT NULL DEFAULT 1 CHECK (approval_required IN (0, 1));
ALTER TABLE groups ADD COLUMN legacy_bootstrap INTEGER NOT NULL DEFAULT 1 CHECK (legacy_bootstrap IN (0, 1));
ALTER TABLE tickets ADD COLUMN name TEXT;
ALTER TABLE devices ADD COLUMN name TEXT;
PRAGMA user_version = 1;
"#;

pub(crate) async fn open_pool(db_path: &Path) -> Result<SqlitePool> {
    let path = identity_path(db_path)?;
    match tokio::fs::symlink_metadata(&path).await {
        Ok(metadata) => ensure!(
            metadata.is_file(),
            "JBots identity database must be a regular file"
        ),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let mut options = tokio::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            options.mode(0o600);
            match options.open(&path).await {
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    ensure!(
                        tokio::fs::symlink_metadata(&path).await?.is_file(),
                        "JBots identity database must be a regular file"
                    );
                }
                Err(error) => {
                    return Err(error).context("Could not create JBots identity database")
                }
            }
        }
        Err(error) => return Err(error).context("Could not inspect JBots identity database"),
    }
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(identity_options(&path))
        .await?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let app_id: i64 = sqlx::query_scalar("PRAGMA application_id")
        .fetch_one(&mut *tx)
        .await?;
    if app_id != APPLICATION_ID {
        let empty: bool = sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)")
            .fetch_one(&mut *tx)
            .await?;
        ensure!(
            app_id == 0 && empty,
            "Database does not belong to JBots identity"
        );
        sqlx::query(&format!("PRAGMA application_id = {APPLICATION_ID}"))
            .execute(&mut *tx)
            .await?;
        sqlx::Executor::execute(&mut *tx, SCHEMA).await?;
    }
    let version = identity_version(&mut tx).await?;
    if version == 0 {
        sqlx::Executor::execute(&mut *tx, GROUP_POLICY_MIGRATION).await?;
    }
    if version < 2 {
        sqlx::Executor::execute(&mut *tx, BINDING_SCHEMA).await?;
        // 2.0.2 added the singleton table without changing user_version.
        let legacy: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'nas_binding')",
        )
        .fetch_one(&mut *tx)
        .await?;
        if legacy {
            sqlx::Executor::execute(&mut *tx, LEGACY_BINDING_MIGRATION).await?;
        }
        sqlx::query("PRAGMA user_version = 2")
            .execute(&mut *tx)
            .await?;
    }
    if version < IDENTITY_VERSION {
        sqlx::Executor::execute(&mut *tx, "CREATE TABLE IF NOT EXISTS nas_secrets (group_id TEXT PRIMARY KEY REFERENCES groups(id) ON DELETE CASCADE, nonce BLOB NOT NULL, ciphertext BLOB NOT NULL);
        CREATE TABLE IF NOT EXISTS nas_gateway_secrets (group_id TEXT PRIMARY KEY REFERENCES groups(id) ON DELETE CASCADE, nonce BLOB NOT NULL, ciphertext BLOB NOT NULL);").await?;
    }
    // Additive metadata keeps older databases readable. Do not invent dates for existing accounts.
    sqlx::Executor::execute(&mut *tx, "CREATE TABLE IF NOT EXISTS nas_accounts (
        number INTEGER PRIMARY KEY, group_id TEXT UNIQUE NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
        created_at INTEGER
    );
    INSERT INTO nas_accounts(group_id) SELECT id FROM groups
        WHERE NOT EXISTS (SELECT 1 FROM nas_accounts WHERE group_id = groups.id) ORDER BY rowid;
    CREATE TRIGGER IF NOT EXISTS nas_account_created AFTER INSERT ON groups BEGIN
        INSERT INTO nas_accounts(group_id, created_at) VALUES (NEW.id, unixepoch());
    END;
    CREATE TABLE IF NOT EXISTS nas_link_tickets (
        id TEXT PRIMARY KEY, enrollment_id TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
        device_id TEXT NOT NULL, expires_at INTEGER NOT NULL, redeemed INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX IF NOT EXISTS nas_link_ticket_enrollment ON nas_link_tickets(enrollment_id);
    CREATE INDEX IF NOT EXISTS nas_link_ticket_expiry ON nas_link_tickets(expires_at);
    CREATE TABLE IF NOT EXISTS nas_revoked_devices (
        group_id TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
        device_id TEXT NOT NULL,
        PRIMARY KEY(group_id,device_id)
    );").await?;
    tx.commit().await?;
    Ok(pool)
}

async fn identity_version(db: &mut SqliteConnection) -> Result<i64> {
    let version = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(db)
        .await?;
    ensure!(
        (0..=IDENTITY_VERSION).contains(&version),
        "Unsupported JBots identity database version"
    );
    Ok(version)
}

async fn probe_bindings(path: &Path, protection: SecretFormat) -> Result<bool> {
    let path = identity_path(path)?;
    match tokio::fs::symlink_metadata(&path).await {
        Ok(metadata) => ensure!(
            metadata.is_file(),
            "JBots identity database must be a regular file"
        ),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).context("Could not inspect JBots identity database"),
    }
    let mut db = identity_options(&path).read_only(true).connect().await?;
    let mut tx = db.begin().await?;
    let app_id: i64 = sqlx::query_scalar("PRAGMA application_id")
        .fetch_one(&mut *tx)
        .await?;
    if app_id != APPLICATION_ID {
        let empty: bool = sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)")
            .fetch_one(&mut *tx)
            .await?;
        ensure!(
            app_id == 0 && empty,
            "Database does not belong to JBots identity"
        );
        return Ok(false);
    }
    let version = identity_version(&mut tx).await?;
    let table = protection.table();
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?)",
    )
    .bind(table)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(
        version < IDENTITY_VERSION || exists,
        "JBots binding protection table is missing"
    );
    if !exists {
        return Ok(false);
    }
    Ok(
        sqlx::query_scalar(&format!("SELECT EXISTS (SELECT 1 FROM {table})"))
            .fetch_one(&mut *tx)
            .await?,
    )
}

/// Checks whether any old recoverable passwords still need to be migrated.
/// Hash-only bindings do not require migration.
pub async fn migration_required(path: &Path) -> Result<bool> {
    probe_bindings(path, SecretFormat::Legacy).await
}

/// Checks for passwords already protected by the gateway key, without creating
/// or migrating the identity database. A probe error must prevent key creation.
pub async fn has_gateway_bindings(path: &Path) -> Result<bool> {
    probe_bindings(path, SecretFormat::Gateway).await
}

#[derive(Debug)]
pub(crate) enum BindingError {
    Duplicate,
    Limit,
    InvalidName,
    InvalidGroup,
}
impl std::fmt::Display for BindingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Duplicate => "JBots NAS binding password is already in use",
            Self::Limit => "Too many JBots NAS bindings",
            Self::InvalidName => "Invalid JBots group name",
            Self::InvalidGroup => "Invalid or ambiguous JBots group",
        })
    }
}
impl std::error::Error for BindingError {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SecretFormat {
    Legacy,
    Gateway,
}

impl SecretFormat {
    fn table(self) -> &'static str {
        match self {
            Self::Legacy => "nas_secrets",
            Self::Gateway => "nas_gateway_secrets",
        }
    }

    fn aad(self, group: &str) -> Vec<u8> {
        match self {
            Self::Legacy => group.as_bytes().to_vec(),
            Self::Gateway => [b"jbots-gateway-binding-v1\0".as_slice(), group.as_bytes()].concat(),
        }
    }
}

enum BindingTarget<'a> {
    New(Option<&'a str>),
    Existing(&'a str),
    Legacy,
}

/// Creates a binding group, or rotates an existing group's binding password.
pub async fn save_binding(
    path: &Path,
    group: Option<String>,
    name: Option<String>,
    password: String,
) -> anyhow::Result<()> {
    save_protected(path, group, name, password, None).await
}

pub(crate) async fn save_protected(
    path: &Path,
    group: Option<String>,
    name: Option<String>,
    password: String,
    key: Option<&LessSafeKey>,
) -> Result<()> {
    save_binding_with_format(path, group, name, password, key, SecretFormat::Legacy).await
}

/// Creates or rotates a binding with the gateway key, even before migration.
/// A missing key is an error, never a hash-only write.
pub(crate) async fn save_gateway_protected(
    path: &Path,
    group: Option<String>,
    name: Option<String>,
    password: String,
    key: Option<&LessSafeKey>,
) -> Result<()> {
    ensure!(key.is_some(), "Missing JBots gateway binding key");
    save_binding_with_format(path, group, name, password, key, SecretFormat::Gateway).await
}

async fn save_binding_with_format(
    path: &Path,
    group: Option<String>,
    name: Option<String>,
    password: String,
    key: Option<&LessSafeKey>,
    format: SecretFormat,
) -> Result<()> {
    let target = match group.as_deref() {
        Some(group) => {
            check_group(group).context(BindingError::InvalidGroup)?;
            BindingTarget::Existing(group)
        }
        None => BindingTarget::New(
            name.as_deref()
                .map(|name| display_name(name).context(BindingError::InvalidName))
                .transpose()?,
        ),
    };
    write_binding(path, target, password, key, format).await
}

/// Compatibility entry point for empty databases and single-group installations.
pub async fn set_binding(path: &Path, password: String) -> anyhow::Result<()> {
    write_binding(
        path,
        BindingTarget::Legacy,
        password,
        None,
        SecretFormat::Legacy,
    )
    .await
}

async fn write_binding(
    path: &Path,
    target: BindingTarget<'_>,
    password: String,
    key: Option<&LessSafeKey>,
    format: SecretFormat,
) -> Result<()> {
    ensure!(
        (6..=256).contains(&password.chars().count()) && !password.contains(['\r', '\n']),
        "Expected a JBots binding password of 6–256 characters without CR or LF"
    );
    let pool = open_pool(path).await?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if format == SecretFormat::Legacy {
        ensure!(
            identity_version(&mut tx).await? < IDENTITY_VERSION,
            "JBots gateway bindings require the gateway write interface"
        );
    } else if let Some(key) = key {
        verify_gateway_key(&mut tx, key).await?;
    }
    let (group, name) = match target {
        BindingTarget::New(name) => (None, name),
        BindingTarget::Existing(group) => (Some(group.to_owned()), None),
        BindingTarget::Legacy => {
            let groups: Vec<String> = sqlx::query_scalar("SELECT id FROM groups LIMIT 2")
                .fetch_all(&mut *tx)
                .await?;
            ensure!(groups.len() <= 1, BindingError::InvalidGroup);
            (groups.into_iter().next(), None)
        }
    };
    let bound: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM nas_bindings WHERE group_id = ?)")
            .bind(group.as_deref())
            .fetch_one(&mut *tx)
            .await?;
    if !bound {
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM nas_bindings")
            .fetch_one(&mut *tx)
            .await?;
        ensure!(count < MAX_BINDINGS, BindingError::Limit);
    }

    // The write transaction serializes salt initialization and duplicate checks.
    let salt: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT salt FROM nas_binding_salt WHERE singleton = 1")
            .fetch_optional(&mut *tx)
            .await?;
    let salt = match salt {
        Some(salt) => salt,
        None => {
            let mut salt = vec![0; 16];
            OsRng.try_fill_bytes(&mut salt)?;
            sqlx::query("INSERT INTO nas_binding_salt(singleton, salt) VALUES (1, ?)")
                .bind(&salt)
                .execute(&mut *tx)
                .await?;
            salt
        }
    };
    let (material, password) = tokio::task::spawn_blocking(move || {
        let mut material = [0; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            BINDING_ROUNDS,
            &salt,
            password.as_bytes(),
            &mut material,
        );
        (material, password)
    })
    .await?;
    let duplicate: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM nas_bindings WHERE material = ?)")
            .bind(material.as_slice())
            .fetch_one(&mut *tx)
            .await?;
    ensure!(!duplicate, BindingError::Duplicate);

    let group = match group {
        None => {
            let group = format!("jbots-{}", random_hex::<16>()?);
            sqlx::query(
                "INSERT INTO groups(id, key_hash, name, approval_required, legacy_bootstrap)
                 VALUES (?, ?, ?, 0, 0)",
            )
            .bind(&group)
            .bind(digest(b"join", &random_hex::<32>()?))
            .bind(name)
            .execute(&mut *tx)
            .await?;
            group
        }
        Some(group) => {
            if !bound {
                let updated = sqlx::query(
                    "UPDATE groups SET key_hash = ?, approval_required = 0, legacy_bootstrap = 0 WHERE id = ?",
                )
                .bind(digest(b"join", &random_hex::<32>()?))
                .bind(&group)
                .execute(&mut *tx)
                .await?;
                ensure!(updated.rows_affected() == 1, BindingError::InvalidGroup);
            }
            group
        }
    };
    sqlx::query(
        "INSERT INTO nas_bindings(group_id, material) VALUES (?, ?)
         ON CONFLICT(group_id) DO UPDATE SET material = excluded.material",
    )
    .bind(&group)
    .bind(material.as_slice())
    .execute(&mut *tx)
    .await?;
    // A password change invalidates the old recoverable copy, including when
    // a gateway rotation replaces a legacy password before migration.
    sqlx::query("DELETE FROM nas_secrets WHERE group_id = ?")
        .bind(&group)
        .execute(&mut *tx)
        .await?;
    if let Some(key) = key {
        store_secret(&mut tx, &group, password.into_bytes(), key, format).await?;
    }
    if format == SecretFormat::Gateway {
        mark_gateway_format(&mut tx).await?;
    }
    sqlx::query("DELETE FROM tickets WHERE group_id = ?")
        .bind(&group)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "DELETE FROM nas_link_tickets WHERE redeemed = 0 AND enrollment_id IN
        (SELECT id FROM devices WHERE group_id = ?)",
    )
    .bind(&group)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn mark_gateway_format(db: &mut SqliteConnection) -> Result<()> {
    // Old binaries must not rotate a binding while unaware of its gateway copy.
    sqlx::query("PRAGMA user_version = 3").execute(db).await?;
    Ok(())
}

async fn store_secret(
    db: &mut SqliteConnection,
    group: &str,
    mut data: Vec<u8>,
    key: &LessSafeKey,
    format: SecretFormat,
) -> Result<()> {
    let mut nonce = [0u8; 12];
    OsRng.try_fill_bytes(&mut nonce)?;
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(format.aad(group)),
        &mut data,
    )
    .map_err(|_| anyhow::anyhow!("Cannot protect binding"))?;
    let table = format.table();
    sqlx::query(&format!(
        "INSERT INTO {table}(group_id, nonce, ciphertext) VALUES (?, ?, ?)
         ON CONFLICT(group_id) DO UPDATE SET nonce = excluded.nonce, ciphertext = excluded.ciphertext"
    ))
    .bind(group)
    .bind(nonce.as_slice())
    .bind(data)
    .execute(db)
    .await?;
    Ok(())
}

fn open_secret(
    group: &str,
    nonce: &[u8],
    mut data: Vec<u8>,
    key: &LessSafeKey,
    format: SecretFormat,
) -> Result<Vec<u8>> {
    let nonce = Nonce::try_assume_unique_for_key(nonce)
        .map_err(|_| anyhow::anyhow!("Invalid binding record"))?;
    let len = key
        .open_in_place(nonce, Aad::from(format.aad(group)), &mut data)
        .map_err(|_| anyhow::anyhow!("Cannot read binding"))?
        .len();
    data.truncate(len);
    Ok(data)
}

async fn verify_gateway_key(db: &mut SqliteConnection, key: &LessSafeKey) -> Result<()> {
    let rows: Vec<(String, Vec<u8>, Vec<u8>)> =
        sqlx::query_as("SELECT group_id, nonce, ciphertext FROM nas_gateway_secrets")
            .fetch_all(db)
            .await?;
    for (group, nonce, data) in rows {
        open_secret(&group, &nonce, data, key, SecretFormat::Gateway)
            .context("Cannot verify existing JBots gateway bindings with supplied key")?;
    }
    Ok(())
}

/// Reprotects all remaining legacy passwords in one transaction. Existing
/// gateway passwords and hash-only bindings are unchanged.
pub async fn migrate_bindings(path: &Path, old: &LessSafeKey, new: &LessSafeKey) -> Result<()> {
    let pool = open_pool(path).await?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let rows: Vec<(String, Vec<u8>, Vec<u8>)> =
        sqlx::query_as("SELECT group_id, nonce, ciphertext FROM nas_secrets ORDER BY group_id")
            .fetch_all(&mut *tx)
            .await?;
    if !rows.is_empty() {
        let overlap: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM nas_secrets JOIN nas_gateway_secrets USING (group_id))",
        )
        .fetch_one(&mut *tx)
        .await?;
        ensure!(!overlap, "Conflicting JBots binding protection records");
        verify_gateway_key(&mut tx, new).await?;
        for (group, nonce, data) in rows {
            let clear = open_secret(&group, &nonce, data, old, SecretFormat::Legacy)
                .context("Cannot migrate JBots legacy binding")?;
            store_secret(&mut tx, &group, clear, new, SecretFormat::Gateway).await?;
        }
        sqlx::query("DELETE FROM nas_secrets")
            .execute(&mut *tx)
            .await?;
        mark_gateway_format(&mut tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Reads the recorded format using only the supplied key. No recoverable copy
/// returns `None`; a key that cannot open the recorded format returns an error.
pub(crate) async fn reveal_binding(
    path: &Path,
    group: &str,
    key: &LessSafeKey,
) -> Result<Option<String>> {
    check_group(group).context(BindingError::InvalidGroup)?;
    let pool = open_pool(path).await?;
    let mut rows: Vec<(bool, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT 0, nonce, ciphertext FROM nas_secrets WHERE group_id = ?1
         UNION ALL
         SELECT 1, nonce, ciphertext FROM nas_gateway_secrets WHERE group_id = ?1",
    )
    .bind(group)
    .fetch_all(&pool)
    .await?;
    ensure!(
        rows.len() <= 1,
        "Conflicting JBots binding protection records"
    );
    let Some((gateway, nonce, data)) = rows.pop() else {
        return Ok(None);
    };
    let format = if gateway {
        SecretFormat::Gateway
    } else {
        SecretFormat::Legacy
    };
    Ok(Some(String::from_utf8(open_secret(
        group, &nonce, data, key, format,
    )?)?))
}

/// Reads only the gateway format. Unmigrated bindings return `None`.
pub(crate) async fn reveal_gateway_binding(
    path: &Path,
    group: &str,
    key: &LessSafeKey,
) -> Result<Option<String>> {
    reveal_with_format(path, group, key, SecretFormat::Gateway).await
}

async fn reveal_with_format(
    path: &Path,
    group: &str,
    key: &LessSafeKey,
    format: SecretFormat,
) -> Result<Option<String>> {
    check_group(group).context(BindingError::InvalidGroup)?;
    let pool = open_pool(path).await?;
    let table = format.table();
    let row: Option<(Vec<u8>, Vec<u8>)> = sqlx::query_as(&format!(
        "SELECT nonce, ciphertext FROM {table} WHERE group_id = ?"
    ))
    .bind(group)
    .fetch_optional(&pool)
    .await?;
    let Some((nonce, data)) = row else {
        return Ok(None);
    };
    Ok(Some(String::from_utf8(open_secret(
        group, &nonce, data, key, format,
    )?)?))
}

const ACTIVE_BINDING: &str = "FROM nas_bindings b JOIN groups g ON g.id = b.group_id
    JOIN nas_binding_salt s ON s.singleton = 1
    WHERE g.enabled = 1 AND g.approval_required = 0";

/// Returns server-only PAKE inputs. Never send the derived material to a client.
pub(crate) async fn binding_materials(
    pool: &SqlitePool,
) -> anyhow::Result<Vec<(String, Vec<u8>, Vec<u8>)>> {
    Ok(sqlx::query_as(&format!(
        "SELECT b.group_id, s.salt, b.material {ACTIVE_BINDING} ORDER BY b.group_id"
    ))
    .fetch_all(pool)
    .await?)
}

fn check_group(group_id: &str) -> Result<()> {
    ensure!(
        group_id
            .strip_prefix("jbots-")
            .is_some_and(|id| is_hex(id, 32)),
        "Invalid JBots group ID"
    );
    Ok(())
}

pub(super) fn display_name(name: &str) -> Option<&str> {
    let name = name.trim();
    (!name.is_empty() && name.chars().count() <= 80 && !name.chars().any(char::is_control))
        .then_some(name)
}

/// Creates a group with the original CLI policy: auto-approve the first join only.
pub async fn create_group(db_path: &Path) -> Result<(String, String)> {
    insert_group(db_path, None, true, true).await
}

/// Creates a named group and returns its ID and its one-time enrollment key.
pub async fn admin_create(
    path: &Path,
    name: &str,
    approval_required: bool,
) -> Result<(String, String)> {
    let name = display_name(name).context("Invalid JBots group name")?;
    insert_group(path, Some(name), approval_required, false).await
}

async fn insert_group(
    path: &Path,
    name: Option<&str>,
    approval_required: bool,
    legacy_bootstrap: bool,
) -> Result<(String, String)> {
    let pool = open_pool(path).await?;
    let id = format!("jbots-{}", random_hex::<16>()?);
    let key = random_hex::<32>()?;
    let changed = sqlx::query(
        "INSERT INTO groups(id, key_hash, name, approval_required, legacy_bootstrap)
         SELECT ?, ?, ?, ?, ? WHERE NOT EXISTS (SELECT 1 FROM nas_bindings)",
    )
    .bind(&id)
    .bind(digest(b"join", &key))
    .bind(name)
    .bind(approval_required)
    .bind(legacy_bootstrap)
    .execute(&pool)
    .await?;
    ensure!(
        changed.rows_affected() == 1,
        "Cannot create an enrollment-key group after configuring NAS bindings"
    );
    Ok((id, key))
}

/// Lists current enrollments without returning keys, token digests or poll secrets.
pub async fn admin_list(path: &Path) -> Result<Value> {
    list_accounts(path, false).await
}

pub(crate) async fn save_remark(path: &Path, group: &str, name: &str) -> Result<()> {
    check_group(group).context(BindingError::InvalidGroup)?;
    let name = if name.trim().is_empty() {
        None
    } else {
        Some(display_name(name).context(BindingError::InvalidName)?)
    };
    let pool = open_pool(path).await?;
    let result = sqlx::query("UPDATE groups SET name = ? WHERE id = ?")
        .bind(name)
        .bind(group)
        .execute(&pool)
        .await?;
    ensure!(result.rows_affected() == 1, BindingError::InvalidGroup);
    Ok(())
}

#[path = "../devices/projection.rs"]
mod projection;

pub(crate) async fn list_accounts(path: &Path, nas: bool) -> Result<Value> {
    list_accounts_with_format(path, nas, SecretFormat::Legacy).await
}

/// The gateway only advertises password reveal for gateway-protected rows.
pub(crate) async fn list_gateway_accounts(path: &Path) -> Result<Value> {
    list_accounts_with_format(path, true, SecretFormat::Gateway).await
}

async fn list_accounts_with_format(path: &Path, nas: bool, format: SecretFormat) -> Result<Value> {
    let pool = open_pool(path).await?;
    let mut tx = pool.begin().await?;
    let table = format.table();
    let groups: Vec<(String, String, bool, bool, bool, i64, Option<i64>, bool)> =
        sqlx::query_as(&format!(
            "SELECT id, COALESCE(name, id), enabled, approval_required,
                EXISTS (SELECT 1 FROM nas_bindings WHERE group_id = groups.id),
                a.number, a.created_at, EXISTS (SELECT 1 FROM {table} WHERE group_id = groups.id)
             FROM groups JOIN nas_accounts a ON a.group_id = groups.id ORDER BY CASE WHEN ? THEN a.number END, id"
        ))
        .bind(nas)
        .fetch_all(&mut *tx)
        .await?;
    let members: Vec<(String, String, String, bool)> = sqlx::query_as(
        "SELECT group_id, id, COALESCE(name, id), 0 FROM devices WHERE refresh_expires_at > unixepoch()
         UNION ALL
         SELECT group_id, id, COALESCE(name, id), 1 FROM tickets
         WHERE group_id IS NOT NULL AND approved = 0 AND expires_at > unixepoch()
         ORDER BY group_id, id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut details = if nas && members.iter().any(|member| !member.3) {
        projection::devices(&mut tx, path).await?
    } else {
        HashMap::new()
    };
    tx.commit().await?;

    let mut by_group: HashMap<String, (Vec<Value>, Vec<Value>)> = HashMap::new();
    for (group_id, id, name, pending) in members {
        let (devices, requests) = by_group.entry(group_id).or_default();
        if pending {
            requests.push(json!({"id": id, "name": name}));
        } else if nas {
            devices.push(details.remove(&id).unwrap_or_else(|| json!({
                "id": id, "name": name, "online": null, "os": null, "version": null, "lastSeenAt": null
            })));
        } else {
            devices.push(json!({"id": id, "name": name}));
        }
    }
    let groups: Vec<_> = groups
        .into_iter()
        .map(|(id, name, enabled, approval_required, has_binding,number,created_at,can_reveal)| {
            let (devices, pending) = by_group.remove(&id).unwrap_or_default();
            let mut row=json!({
                "id": id, "name": name, "enabled": enabled, "approvalRequired": approval_required,
                "hasBinding": has_binding, "devices": devices, "pending": pending
            });
            if nas {row["canReveal"]=json!(can_reveal);row["number"]=json!(number);row["createdAt"]=json!(created_at);if name==id {row["name"]=json!("");}}
            row
        })
        .collect();
    Ok(json!({"groups": groups}))
}

/// A disabled group cannot enroll or authenticate. Cancel even approved but
/// unredeemed tickets so they cannot come back when the group is re-enabled.
pub async fn admin_update(
    path: &Path,
    group: &str,
    enabled: bool,
    approval_required: bool,
) -> Result<()> {
    check_group(group)?;
    let pool = open_pool(path).await?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if !enabled {
        sqlx::query("DELETE FROM tickets WHERE group_id = ?")
            .bind(group)
            .execute(&mut *tx)
            .await?;
    } else if approval_required {
        // Do not honor unredeemed approvals from the previous automatic policy.
        sqlx::query(
            "DELETE FROM tickets WHERE group_id = ? AND approved = 1
             AND EXISTS (SELECT 1 FROM groups WHERE id = tickets.group_id AND approval_required = 0)",
        )
        .bind(group)
        .execute(&mut *tx)
        .await?;
    }
    let changed = sqlx::query(
        "UPDATE groups SET enabled = ?, approval_required = ? WHERE id = ?
         AND (NOT ? OR NOT EXISTS (SELECT 1 FROM nas_bindings WHERE group_id = groups.id))",
    )
    .bind(enabled)
    .bind(approval_required)
    .bind(group)
    .bind(approval_required)
    .execute(&mut *tx)
    .await?;
    ensure!(
        changed.rows_affected() == 1,
        "JBots group was not found or NAS binding disallows manual approval"
    );
    tx.commit().await?;
    Ok(())
}

/// Replaces the enrollment key and cancels all unredeemed joins in this group.
/// Already issued device sessions are unchanged; use `revoke_device` for them.
pub async fn rotate_key(db_path: &Path, group_id: &str) -> Result<String> {
    check_group(group_id)?;
    let pool = open_pool(db_path).await?;
    let key = random_hex::<32>()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let changed = sqlx::query(
        "UPDATE groups SET key_hash = ? WHERE id = ?
         AND NOT EXISTS (SELECT 1 FROM nas_bindings WHERE group_id = groups.id)",
    )
    .bind(digest(b"join", &key))
    .bind(group_id)
    .execute(&mut *tx)
    .await?;
    ensure!(
        changed.rows_affected() == 1,
        "JBots group was not found or NAS binding disallows enrollment keys"
    );
    sqlx::query("DELETE FROM tickets WHERE group_id = ?")
        .bind(group_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(key)
}

/// Approves an unexpired request already bound to this group by its key.
pub async fn approve_join(db_path: &Path, group_id: &str, transaction_id: &str) -> Result<()> {
    check_group(group_id)?;
    ensure!(is_hex(transaction_id, 64), "Invalid JBots transaction ID");
    let pool = open_pool(db_path).await?;
    let changed = sqlx::query(
        "UPDATE tickets SET approved = 1 WHERE group_id = ? AND id = ? AND expires_at > unixepoch()
         AND EXISTS (SELECT 1 FROM groups WHERE id = tickets.group_id AND enabled = 1)",
    )
    .bind(group_id)
    .bind(transaction_id)
    .execute(&pool)
    .await?;
    ensure!(
        changed.rows_affected() == 1,
        "No unexpired JBots join request in this group"
    );
    Ok(())
}

/// Revokes a device session or cancels its unredeemed request. The device ID
/// here is the enrollment transaction ID, not the Link device ID.
pub async fn revoke_device(db_path: &Path, group_id: &str, device_id: &str) -> Result<()> {
    check_group(group_id)?;
    ensure!(
        is_hex(device_id, 64),
        "Invalid JBots device authorization ID"
    );
    let pool = open_pool(db_path).await?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let tickets = sqlx::query("DELETE FROM tickets WHERE group_id = ? AND id = ?")
        .bind(group_id)
        .bind(device_id)
        .execute(&mut *tx)
        .await?;
    let devices = sqlx::query("DELETE FROM devices WHERE group_id = ? AND id = ?")
        .bind(group_id)
        .bind(device_id)
        .execute(&mut *tx)
        .await?;
    ensure!(
        tickets.rows_affected() + devices.rows_affected() == 1,
        "JBots device authorization was not found in this group"
    );
    if devices.rows_affected() == 1 {
        super::remove::revoke_directory(&mut tx, db_path, group_id, device_id).await?;
    }
    crate::jbots_router::link::commit_revocation(tx, db_path, group_id, Some(device_id)).await
}

pub(crate) async fn verified_group(pool: &SqlitePool, token: &str) -> Result<String, StatusCode> {
    if !is_hex(token, 64) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    sqlx::query_scalar(
        "SELECT group_id FROM devices JOIN groups ON groups.id = devices.group_id
         WHERE access_hash = ? AND access_expires_at > unixepoch() AND groups.enabled = 1",
    )
    .bind(digest(b"access", token))
    .fetch_optional(pool)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .ok_or(StatusCode::UNAUTHORIZED)
}

pub(crate) type Ticket = (String, String, i64);

pub(super) async fn start(pool: &SqlitePool) -> Result<Option<Ticket>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let ticket = insert_ticket(&mut tx, None).await?;
    tx.commit().await?;
    Ok(ticket)
}

pub(crate) enum AccessKeyStart {
    InvalidKey,
    AtCapacity,
    Started(Ticket),
}

pub(super) async fn start_with_key(
    pool: &SqlitePool,
    key: &str,
    name: &str,
) -> Result<AccessKeyStart> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let Some((group, approved)) = enrollment_group(&mut tx, key).await? else {
        return Ok(AccessKeyStart::InvalidKey);
    };
    let ticket = insert_ticket(&mut tx, Some((&group, approved, name))).await?;
    tx.commit().await?;
    Ok(enrollment_start(ticket))
}

/// Call only after PAKE succeeds, with the server snapshot used for that exchange.
pub(crate) async fn start_bound(
    pool: &SqlitePool,
    group: &str,
    expected_material: &[u8],
    name: &str,
) -> Result<AccessKeyStart> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let current: Option<i64> = sqlx::query_scalar(&format!(
        "SELECT 1 {ACTIVE_BINDING} AND b.group_id = ? AND b.material = ?"
    ))
    .bind(group)
    .bind(expected_material)
    .fetch_optional(&mut *tx)
    .await?;
    if current.is_none() {
        return Ok(AccessKeyStart::InvalidKey);
    }
    let ticket = insert_ticket(&mut tx, Some((group, true, name))).await?;
    tx.commit().await?;
    Ok(enrollment_start(ticket))
}

fn enrollment_start(ticket: Option<Ticket>) -> AccessKeyStart {
    match ticket {
        Some(ticket) => AccessKeyStart::Started(ticket),
        None => AccessKeyStart::AtCapacity,
    }
}

async fn insert_ticket(
    db: &mut SqliteConnection,
    enrollment: Option<(&str, bool, &str)>,
) -> Result<Option<Ticket>> {
    let id = random_hex::<32>()?;
    let secret = random_hex::<32>()?;
    sqlx::query("DELETE FROM tickets WHERE expires_at <= unixepoch()")
        .execute(&mut *db)
        .await?;
    sqlx::query("DELETE FROM devices WHERE refresh_expires_at <= unixepoch()")
        .execute(&mut *db)
        .await?;
    let expiry = sqlx::query_scalar(
        "INSERT INTO tickets(id, secret_hash, expires_at, group_id, approved, name)
         SELECT ?, ?, unixepoch() + ?, ?, ?, ? WHERE (SELECT count(*) FROM tickets) < ?
         RETURNING expires_at",
    )
    .bind(&id)
    .bind(digest(b"poll", &secret))
    .bind(TICKET_TTL)
    .bind(enrollment.map(|(group, _, _)| group))
    .bind(enrollment.is_some_and(|(_, approved, _)| approved))
    .bind(enrollment.map(|(_, _, name)| name))
    .bind(MAX_TICKETS)
    .fetch_optional(db)
    .await?;
    Ok(expiry.map(|expires_at| (id, secret, expires_at)))
}

pub(super) async fn join_available(pool: &SqlitePool, id: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM tickets WHERE id = ? AND group_id IS NULL AND expires_at > unixepoch())",
    )
    .bind(id)
    .fetch_one(pool)
    .await?)
}

pub(super) enum Join {
    InvalidKey,
    Unavailable,
    Pending,
    Approved,
}

// Call under a write transaction so neither entry point can race a policy
// update or let two tickets both claim the legacy bootstrap exception.
async fn enrollment_group(db: &mut SqliteConnection, key: &str) -> Result<Option<(String, bool)>> {
    Ok(sqlx::query_as(
        "SELECT id, NOT approval_required OR (legacy_bootstrap AND NOT bootstrapped AND NOT EXISTS (
             SELECT 1 FROM tickets WHERE group_id = groups.id AND approved = 1 AND expires_at > unixepoch()
         )) FROM groups WHERE key_hash = ? AND enabled = 1
         AND NOT EXISTS (SELECT 1 FROM nas_bindings WHERE group_id = groups.id)",
    )
    .bind(digest(b"join", key))
    .fetch_optional(db)
    .await?)
}

pub(super) async fn join(pool: &SqlitePool, id: &str, key: &str) -> Result<Join> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let Some((group_id, approved)) = enrollment_group(&mut tx, key).await? else {
        return Ok(Join::InvalidKey);
    };
    let changed = sqlx::query(
        "UPDATE tickets SET group_id = ?, approved = ? WHERE id = ? AND group_id IS NULL AND expires_at > unixepoch()",
    )
    .bind(&group_id)
    .bind(approved)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(if changed.rows_affected() == 0 {
        Join::Unavailable
    } else if approved {
        Join::Approved
    } else {
        Join::Pending
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Tokens {
    access_token: String,
    access_expires_at: i64,
    refresh_token: String,
    refresh_expires_at: i64,
}

pub(super) enum Poll {
    Expired,
    Pending,
    Authorized(Tokens),
}

pub(super) async fn poll(pool: &SqlitePool, id: &str, secret: &str) -> Result<Poll> {
    let secret_hash = digest(b"poll", secret);
    // Pending clients poll frequently; don't take a write lock until redemption.
    let approved: Option<bool> = sqlx::query_scalar(
        "SELECT approved FROM tickets WHERE id = ? AND secret_hash = ? AND expires_at > unixepoch()
         AND (group_id IS NULL OR EXISTS (SELECT 1 FROM groups WHERE id = tickets.group_id AND enabled = 1))",
    )
    .bind(id)
    .bind(&secret_hash)
    .fetch_optional(pool)
    .await?;
    match approved {
        None => return Ok(Poll::Expired),
        Some(false) => return Ok(Poll::Pending),
        Some(true) => {}
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let enrollment: Option<(String, Option<String>)> = sqlx::query_as(
        "DELETE FROM tickets WHERE id = ? AND secret_hash = ? AND approved = 1 AND expires_at > unixepoch()
         AND EXISTS (SELECT 1 FROM groups WHERE id = tickets.group_id AND enabled = 1)
         RETURNING group_id, name",
    )
    .bind(id)
    .bind(secret_hash)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((group, name)) = enrollment else {
        return Ok(Poll::Expired);
    };
    let access = random_hex::<32>()?;
    let refresh = random_hex::<32>()?;
    let expires = sqlx::query_as(
        "INSERT INTO devices(id, group_id, name, access_hash, refresh_hash, access_expires_at, refresh_expires_at)
         VALUES (?, ?, ?, ?, ?, unixepoch() + ?, unixepoch() + ?)
         RETURNING access_expires_at, refresh_expires_at",
    )
    .bind(id)
    .bind(&group)
    .bind(name)
    .bind(digest(b"access", &access))
    .bind(digest(b"refresh", &refresh))
    .bind(ACCESS_TTL)
    .bind(REFRESH_TTL)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("UPDATE groups SET bootstrapped = 1 WHERE id = ? AND bootstrapped = 0")
        .bind(&group)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Poll::Authorized(tokens(access, refresh, expires)))
}

fn tokens(access: String, refresh: String, expires: (i64, i64)) -> Tokens {
    Tokens {
        access_token: access,
        access_expires_at: expires.0,
        refresh_token: refresh,
        refresh_expires_at: expires.1,
    }
}

pub(super) async fn refresh(pool: &SqlitePool, current: &str) -> Result<Option<Tokens>> {
    let access = random_hex::<32>()?;
    let refresh = random_hex::<32>()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let expires = sqlx::query_as(
        "UPDATE devices SET access_hash = ?, refresh_hash = ?, access_expires_at = unixepoch() + ?,
         refresh_expires_at = unixepoch() + ? WHERE refresh_hash = ? AND refresh_expires_at > unixepoch()
         AND EXISTS (SELECT 1 FROM groups WHERE id = devices.group_id AND enabled = 1)
         RETURNING access_expires_at, refresh_expires_at",
    )
    .bind(digest(b"access", &access))
    .bind(digest(b"refresh", &refresh))
    .bind(ACCESS_TTL)
    .bind(REFRESH_TTL)
    .bind(digest(b"refresh", current))
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(expires.map(|expires| tokens(access, refresh, expires)))
}

pub(super) async fn logout(pool: &SqlitePool, token: &str) -> Result<bool> {
    // Allow the last access token to sign out even after its access period,
    // since the desktop logout request sends no refresh token.
    let result = sqlx::query(
        "DELETE FROM devices WHERE access_hash = ? AND refresh_expires_at > unixepoch()",
    )
    .bind(digest(b"access", token))
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}
