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
        ON CONFLICT(user_id,device_id) DO UPDATE SET
            device_form_factor=CASE WHEN jbots_enrollments.enrollment_id=excluded.enrollment_id
                                    THEN jbots_enrollments.device_form_factor END,
            enrollment_id=excluded.enrollment_id",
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
        device_form_factor TEXT,
        PRIMARY KEY(user_id,device_id), UNIQUE(user_id,enrollment_id),
        FOREIGN KEY(user_id,device_id) REFERENCES devices(user_id,device_id) ON DELETE CASCADE)")
        .execute(directory).await?;
    if let Err(error) =
        sqlx::query("ALTER TABLE jbots_enrollments ADD COLUMN device_form_factor TEXT")
            .execute(directory)
            .await
    {
        if !error.to_string().contains("duplicate column name") {
            return Err(error);
        }
    }
    sqlx::query("CREATE TABLE IF NOT EXISTS jbots_control_reports (
        user_id TEXT NOT NULL, device_id TEXT NOT NULL, enrollment_id TEXT NOT NULL,
        allowed INTEGER NOT NULL, reported_at INTEGER NOT NULL,
        PRIMARY KEY(user_id,device_id),
        FOREIGN KEY(user_id,device_id) REFERENCES jbots_enrollments(user_id,device_id) ON DELETE CASCADE)")
        .execute(directory).await?;
    Ok(())
}

pub(crate) const POLL_WINDOW_SECONDS: i64 = 180;

pub(crate) async fn device_statuses(
    directory: &SqlitePool,
    user_id: &str,
) -> Result<std::collections::HashMap<String, (Option<bool>, Option<bool>)>, StatusCode> {
    let rows = sqlx::query_as::<_, (String, Option<bool>, Option<bool>)>(
        "SELECT e.device_id, e.last_poll BETWEEN unixepoch()-? AND unixepoch(),
                CASE WHEN r.reported_at >= e.last_poll-? THEN r.allowed END
         FROM jbots_enrollments e LEFT JOIN jbots_control_reports r
           USING(user_id,device_id,enrollment_id) WHERE e.user_id=?",
    )
    .bind(POLL_WINDOW_SECONDS)
    .bind(POLL_WINDOW_SECONDS)
    .bind(user_id)
    .fetch_all(directory)
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(rows
        .into_iter()
        .map(|(id, online, allowed)| (id, (online, allowed)))
        .collect())
}

pub(crate) fn mobile_form_factor<'a>(
    kind: Option<&str>,
    value: Option<&'a str>,
) -> Option<&'a str> {
    value.filter(|value| {
        kind == Some(crate::db::DEVICE_KIND_MOBILE) && matches!(*value, "phone" | "tablet")
    })
}

/// A management poll may report the shape of its own mobile device. Recheck
/// the current token, binding and device kind in the update, since any could
/// have changed since the inventory was read. Never update host permissions.
pub(crate) async fn observe_management(
    directory: &SqlitePool,
    auth: &crate::db::AuthToken,
    enrollment_id: &str,
    report: Option<&str>,
) -> Result<Option<String>, StatusCode> {
    sqlx::query_scalar(
        "UPDATE jbots_enrollments SET last_poll=unixepoch(),
             device_form_factor=CASE WHEN ?1 IN ('phone', 'tablet') AND EXISTS(
                 SELECT 1 FROM devices WHERE user_id=?2 AND device_id=?3 AND device_kind='mobile'
             ) THEN ?1 ELSE device_form_factor END
         WHERE user_id=?2 AND device_id=?3 AND enrollment_id=?4 AND EXISTS(
             SELECT 1 FROM auth_tokens WHERE token=?5 AND user_id=?2 AND device_id=?3
               AND token_kind='device' AND expires_at>unixepoch()
         )
         RETURNING device_form_factor",
    )
    .bind(report)
    .bind(&auth.user_id)
    .bind(&auth.device_id)
    .bind(enrollment_id)
    .bind(&auth.token)
    .fetch_optional(directory)
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .ok_or(StatusCode::UNAUTHORIZED)
}

/// Native Link uses the directory, not the legacy realtime WebSocket. Record
/// authenticated directory polls only, never delegated controller traffic.
pub(crate) async fn observe(
    directory: &SqlitePool,
    auth: &crate::db::AuthToken,
    remote_control_allowed: Option<bool>,
) -> Result<(), StatusCode> {
    if !auth.is_device_token() {
        return Ok(());
    }
    let unavailable = |_| StatusCode::SERVICE_UNAVAILABLE;
    let mut tx = directory.begin().await.map_err(unavailable)?;
    let seen = sqlx::query(
        "UPDATE jbots_enrollments SET last_poll=unixepoch() WHERE user_id=? AND device_id=?",
    )
    .bind(&auth.user_id)
    .bind(&auth.device_id)
    .execute(&mut *tx)
    .await
    .map_err(unavailable)?;
    if seen.rows_affected() == 0 {
        // The existing client retries directory login once after a 401. This
        // upgrades a cached pre-mapping session without guessing the enrollment.
        return Err(StatusCode::UNAUTHORIZED);
    }
    if let Some(allowed) = remote_control_allowed {
        sqlx::query("INSERT INTO jbots_control_reports(user_id,device_id,enrollment_id,allowed,reported_at)
            SELECT user_id,device_id,enrollment_id,?,last_poll FROM jbots_enrollments WHERE user_id=? AND device_id=?
            ON CONFLICT(user_id,device_id) DO UPDATE SET
                enrollment_id=excluded.enrollment_id, allowed=excluded.allowed, reported_at=excluded.reported_at")
            .bind(allowed).bind(&auth.user_id).bind(&auth.device_id)
            .execute(&mut *tx).await.map_err(unavailable)?;
    }
    tx.commit().await.map_err(unavailable)
}
