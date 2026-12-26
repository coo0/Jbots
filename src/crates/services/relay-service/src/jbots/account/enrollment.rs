//! A binding transaction and a Link device have different IDs. Only associate
//! them on a verified directory login, never by host name or account size.
use axum::http::{HeaderMap, StatusCode};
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
    client_version: Option<&str>,
    client_protocol: Option<u32>,
    version_code: Option<i64>,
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
        "UPDATE devices SET client_protocol=?, client_version=COALESCE(?, CASE WHEN EXISTS(
            SELECT 1 FROM jbots_enrollments WHERE user_id=?3 AND device_id=?4 AND enrollment_id=?5
        ) THEN client_version END) WHERE user_id=?3 AND device_id=?4",
    )
    .bind(client_protocol.map(i64::from))
    .bind(client_version)
    .bind(group)
    .bind(device)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO jbots_enrollments(user_id,device_id,enrollment_id,client_version_code) VALUES(?,?,?,?)
        ON CONFLICT(user_id,device_id) DO UPDATE SET
            device_form_factor=CASE WHEN jbots_enrollments.enrollment_id=excluded.enrollment_id
                                    THEN jbots_enrollments.device_form_factor END,
            client_version_code=COALESCE(excluded.client_version_code,
                CASE WHEN jbots_enrollments.enrollment_id=excluded.enrollment_id
                     THEN jbots_enrollments.client_version_code END),
            enrollment_id=excluded.enrollment_id",
    )
    .bind(group)
    .bind(device)
    .bind(id)
    .bind(version_code)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

pub(crate) async fn initialize(directory: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query("CREATE TABLE IF NOT EXISTS jbots_enrollments (
        user_id TEXT NOT NULL, device_id TEXT NOT NULL, enrollment_id TEXT NOT NULL, last_poll INTEGER,
        device_form_factor TEXT, client_version_code INTEGER,
        PRIMARY KEY(user_id,device_id), UNIQUE(user_id,enrollment_id),
        FOREIGN KEY(user_id,device_id) REFERENCES devices(user_id,device_id) ON DELETE CASCADE)")
        .execute(directory).await?;
    for column in ["device_form_factor TEXT", "client_version_code INTEGER"] {
        if let Err(error) = sqlx::query(&format!(
            "ALTER TABLE jbots_enrollments ADD COLUMN {column}"
        ))
        .execute(directory)
        .await
        {
            if !error.to_string().contains("duplicate column name") {
                return Err(error);
            }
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

fn reported_version(headers: &HeaderMap) -> Option<String> {
    crate::db::normalize_client_version(single_header(headers, "x-jbots-client-version"))
}

fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = std::str::from_utf8(values.next()?.as_bytes()).ok()?;
    values.next().is_none().then_some(value)
}

pub(crate) fn version_code(headers: &HeaderMap) -> Option<i64> {
    let value = single_header(headers, "x-jbots-client-version-code")?;
    if value.is_empty() || value.len() > 19 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse::<i64>().ok().filter(|code| *code > 0)
}

// A report belongs to the device in the authenticated token, never a device
// supplied by the caller. Recheck token and enrollment in the write transaction.
async fn poll(
    tx: &mut Transaction<'_, Sqlite>,
    auth: &crate::db::AuthToken,
    enrollment_id: Option<&str>,
    version_enrollment: Option<&str>,
    headers: &HeaderMap,
) -> Result<(Option<String>, Option<i64>, Option<String>), StatusCode> {
    let factor = enrollment_id.and_then(|_| {
        headers
            .get("x-jbots-device-form-factor")
            .and_then(|value| value.to_str().ok())
    });
    let unavailable = |_| StatusCode::SERVICE_UNAVAILABLE;
    let (factor, code, binding) = sqlx::query_as::<_, (Option<String>, Option<i64>, String)>(
        "UPDATE jbots_enrollments SET last_poll=unixepoch(),
             device_form_factor=CASE WHEN ?1 IN ('phone', 'tablet') AND EXISTS(
                 SELECT 1 FROM devices WHERE user_id=?2 AND device_id=?3 AND device_kind='mobile'
             ) THEN ?1 ELSE device_form_factor END,
             client_version_code=CASE WHEN enrollment_id=?7 AND ?6 IS NOT NULL AND EXISTS(
                 SELECT 1 FROM devices WHERE user_id=?2 AND device_id=?3 AND device_kind='mobile'
             ) THEN ?6 ELSE client_version_code END
         WHERE user_id=?2 AND device_id=?3 AND (?4 IS NULL OR enrollment_id=?4) AND EXISTS(
             SELECT 1 FROM auth_tokens WHERE token=?5 AND user_id=?2 AND device_id=?3
               AND token_kind='device' AND expires_at>unixepoch()
         )
         RETURNING device_form_factor, client_version_code, enrollment_id",
    )
    .bind(factor)
    .bind(&auth.user_id)
    .bind(&auth.device_id)
    .bind(enrollment_id)
    .bind(&auth.token)
    .bind(version_code(headers))
    .bind(version_enrollment)
    .fetch_optional(&mut **tx)
    .await
    .map_err(unavailable)?
    // Existing clients retry directory login once after 401, including when a
    // cached pre-mapping session has no verified enrollment yet.
    .ok_or(StatusCode::UNAUTHORIZED)?;
    let version = (version_enrollment == Some(binding.as_str()))
        .then(|| reported_version(headers))
        .flatten();
    if let Some(version) = &version {
        sqlx::query("UPDATE devices SET client_version=? WHERE user_id=? AND device_id=? AND client_version IS NOT ?")
            .bind(version)
            .bind(&auth.user_id)
            .bind(&auth.device_id)
            .bind(version)
            .execute(&mut **tx)
            .await
            .map_err(unavailable)?;
    }
    Ok((factor, code, version))
}

/// Management polls never change host permissions.
pub(crate) async fn observe_management(
    directory: &SqlitePool,
    auth: &crate::db::AuthToken,
    enrollment_id: &str,
    headers: &HeaderMap,
) -> Result<(Option<String>, Option<i64>, Option<String>), StatusCode> {
    let unavailable = |_| StatusCode::SERVICE_UNAVAILABLE;
    let mut tx = directory.begin().await.map_err(unavailable)?;
    let metadata = poll(
        &mut tx,
        auth,
        Some(enrollment_id),
        Some(enrollment_id),
        headers,
    )
    .await?;
    tx.commit().await.map_err(unavailable)?;
    Ok(metadata)
}

/// Native Link uses the directory, not the legacy realtime WebSocket. Record
/// authenticated directory polls only, never delegated controller traffic.
pub(crate) async fn observe(
    identity: &SqlitePool,
    directory: &SqlitePool,
    auth: &crate::db::AuthToken,
    remote_control_allowed: Option<bool>,
    headers: &HeaderMap,
) -> Result<(), StatusCode> {
    if !auth.is_device_token() {
        return Ok(());
    }
    let unavailable = |_| StatusCode::SERVICE_UNAVAILABLE;
    // A legacy presence poll keeps its existing behavior even when the
    // enrollment expires. Only metadata writes require a live binding.
    let active = if reported_version(headers).is_some() || version_code(headers).is_some() {
        match active_version_enrollment(identity, directory, auth).await {
            Ok(active) => active,
            Err(error) => {
                tracing::warn!(%error, "Unable to validate the version report binding");
                None
            }
        }
    } else {
        None
    };
    let mut tx = directory.begin().await.map_err(unavailable)?;
    poll(&mut tx, auth, None, active.as_deref(), headers).await?;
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

async fn active_version_enrollment(
    identity: &SqlitePool,
    directory: &SqlitePool,
    auth: &crate::db::AuthToken,
) -> Result<Option<String>, sqlx::Error> {
    let mapped: Option<String> = sqlx::query_scalar(
        "SELECT enrollment_id FROM jbots_enrollments WHERE user_id=? AND device_id=?",
    )
    .bind(&auth.user_id)
    .bind(&auth.device_id)
    .fetch_optional(directory)
    .await?;
    let Some(mapped) = mapped else {
        return Ok(None);
    };
    sqlx::query_scalar(
        "SELECT d.id FROM devices d JOIN groups g ON g.id=d.group_id
         WHERE d.group_id=? AND d.id=? AND d.refresh_expires_at>unixepoch() AND g.enabled=1",
    )
    .bind(&auth.user_id)
    .bind(mapped)
    .fetch_optional(identity)
    .await
}
