//! A binding transaction and a Link device have different IDs. Only associate
//! them on a verified directory login, never by host name or account size.
use axum::http::StatusCode;
use sqlx::{Sqlite, SqlitePool, Transaction};

pub(crate) async fn register(
    identity: &SqlitePool,
    directory: &SqlitePool,
    access: &str,
    group: &str,
    device: &str,
) -> Result<(Transaction<'static, Sqlite>, String), StatusCode> {
    let unavailable = |_| StatusCode::SERVICE_UNAVAILABLE;
    let mut tx = identity
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(unavailable)?;
    let id: String = sqlx::query_scalar(
        "SELECT d.id FROM devices d JOIN groups g ON g.id=d.group_id
        WHERE d.group_id=? AND d.access_hash=? AND d.access_expires_at>unixepoch() AND g.enabled=1",
    )
    .bind(group)
    .bind(super::digest(b"access", access))
    .fetch_optional(&mut *tx)
    .await
    .map_err(unavailable)?
    .ok_or(StatusCode::UNAUTHORIZED)?;
    let previous: Option<String> = sqlx::query_scalar(
        "SELECT enrollment_id FROM jbots_enrollments WHERE user_id=? AND device_id=?",
    )
    .bind(group)
    .bind(device)
    .fetch_optional(directory)
    .await
    .map_err(unavailable)?;
    if let Some(previous) = previous.filter(|old| old != &id) {
        let active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM devices WHERE group_id=? AND id=? AND refresh_expires_at>unixepoch())")
            .bind(group).bind(previous).fetch_one(&mut *tx).await.map_err(unavailable)?;
        if active {
            return Err(StatusCode::CONFLICT);
        }
    }
    let different: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM jbots_enrollments WHERE user_id=? AND enrollment_id=? AND device_id<>?)")
        .bind(group).bind(&id).bind(device).fetch_one(directory).await.map_err(unavailable)?;
    if different {
        return Err(StatusCode::CONFLICT);
    }
    Ok((tx, id))
}

pub(crate) async fn associate(
    directory: &SqlitePool,
    group: &str,
    device: &str,
    id: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = directory.begin().await?;
    sqlx::query(
        "DELETE FROM auth_tokens WHERE user_id=? AND device_id=? AND EXISTS(
        SELECT 1 FROM jbots_enrollments WHERE user_id=? AND device_id=? AND enrollment_id<>?)",
    )
    .bind(group)
    .bind(device)
    .bind(group)
    .bind(device)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO jbots_enrollments(user_id,device_id,enrollment_id) VALUES(?,?,?)
        ON CONFLICT(user_id,device_id) DO UPDATE SET enrollment_id=excluded.enrollment_id",
    )
    .bind(group)
    .bind(device)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

pub(crate) async fn initialize(directory: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query("CREATE TABLE IF NOT EXISTS jbots_enrollments (
        user_id TEXT NOT NULL, device_id TEXT NOT NULL, enrollment_id TEXT NOT NULL, last_poll INTEGER,
        PRIMARY KEY(user_id,device_id), UNIQUE(user_id,enrollment_id),
        FOREIGN KEY(user_id,device_id) REFERENCES devices(user_id,device_id) ON DELETE CASCADE)")
        .execute(directory).await?;
    Ok(())
}

/// Native Link uses the directory, not the legacy realtime WebSocket. Record
/// authenticated directory polls only, never delegated controller traffic.
pub(crate) async fn observe(
    directory: &SqlitePool,
    auth: &crate::db::AuthToken,
) -> Result<(), StatusCode> {
    if !auth.is_device_token() {
        return Ok(());
    }
    let seen = sqlx::query(
        "UPDATE jbots_enrollments SET last_poll=unixepoch() WHERE user_id=? AND device_id=?",
    )
    .bind(&auth.user_id)
    .bind(&auth.device_id)
    .execute(directory)
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if seen.rows_affected() == 0 {
        // The existing client retries directory login once after a 401. This
        // upgrades a cached pre-mapping session without guessing the enrollment.
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(())
}
