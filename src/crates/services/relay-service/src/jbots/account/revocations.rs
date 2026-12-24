//! Durable, account-scoped enrollment removals, including non-host devices.
use crate::db::AuthToken;
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    routing::get,
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool};
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::{
    sync::{watch, Semaphore},
    time::{timeout_at, Instant},
};

// The signal is only a wake-up hint. Each reader rechecks authorization and
// computes its own account's revision; unrelated mutations are not returned.
static CHANGES: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);

pub(crate) fn changed() {
    CHANGES.send_modify(|version| *version = version.wrapping_add(1));
}

pub(crate) async fn restore(
    db: &mut SqliteConnection,
    group: &str,
    device: &str,
) -> Result<bool, sqlx::Error> {
    Ok(
        sqlx::query("DELETE FROM nas_revoked_devices WHERE group_id=? AND device_id=?")
            .bind(group)
            .bind(device)
            .execute(db)
            .await?
            .rows_affected()
            != 0,
    )
}

#[derive(Clone)]
struct Directory {
    identity: SqlitePool,
    directory: Arc<SqlitePool>,
    waiters: Arc<Semaphore>,
}

pub(crate) fn router(identity: SqlitePool, directory: Arc<SqlitePool>) -> Router {
    Router::new()
        .route("/api/enrollment-revocations", get(list))
        .with_state(Directory {
            identity,
            directory,
            waiters: Arc::new(Semaphore::new(256)),
        })
}

#[derive(Deserialize)]
struct RevisionQuery {
    revision: Option<String>,
}

#[derive(Serialize)]
struct Snapshot {
    revision: String,
    revoked_device_ids: Vec<String>,
}

fn unavailable(_: sqlx::Error) -> StatusCode {
    StatusCode::SERVICE_UNAVAILABLE
}

impl Directory {
    async fn snapshot(&self, token: &str) -> Result<Snapshot, StatusCode> {
        let auth = AuthToken::find(&self.directory, token)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            .filter(AuthToken::is_device_token)
            .ok_or(StatusCode::UNAUTHORIZED)?;
        // Read the exact token and enrollment together so a token invalidated
        // during rebind cannot inherit the replacement enrollment.
        let enrollment: String = sqlx::query_scalar(
            "SELECT e.enrollment_id FROM jbots_enrollments e
            JOIN auth_tokens a USING(user_id,device_id)
            WHERE a.token=? AND a.user_id=? AND a.device_id=? AND a.expires_at>unixepoch()",
        )
        .bind(&auth.token)
        .bind(&auth.user_id)
        .bind(&auth.device_id)
        .fetch_optional(self.directory.as_ref())
        .await
        .map_err(unavailable)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
        let mut tx = self.identity.begin().await.map_err(unavailable)?;
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM devices d JOIN groups g ON g.id=d.group_id
            WHERE d.group_id=? AND d.id=? AND d.refresh_expires_at>unixepoch() AND g.enabled=1)",
        )
        .bind(&auth.user_id)
        .bind(enrollment)
        .fetch_one(&mut *tx)
        .await
        .map_err(unavailable)?;
        if !active {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let revoked_device_ids: Vec<String> = sqlx::query_scalar(
            "SELECT device_id FROM nas_revoked_devices WHERE group_id=? ORDER BY device_id",
        )
        .bind(&auth.user_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        // Stable across process restart; ordering and JSON boundaries make the
        // account and the exact contents unambiguous.
        let contents = serde_json::to_string(&(&auth.user_id, &revoked_device_ids))
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok(Snapshot {
            revision: URL_SAFE_NO_PAD.encode(super::digest(b"nas-revocations", &contents)),
            revoked_device_ids,
        })
    }
}

async fn list(
    State(state): State<Directory>,
    headers: HeaderMap,
    Query(query): Query<RevisionQuery>,
) -> Result<([(header::HeaderName, HeaderValue); 1], Json<Snapshot>), StatusCode> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let mut changes = CHANGES.subscribe();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut waiting = None;
    loop {
        let snapshot = state.snapshot(token).await?;
        if query.revision.as_deref() != Some(snapshot.revision.as_str())
            || Instant::now() >= deadline
        {
            return Ok((
                [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
                Json(snapshot),
            ));
        }
        if waiting.is_none() {
            waiting = Some(
                state
                    .waiters
                    .try_acquire()
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
            );
        }
        // Timeout also returns through snapshot(), rechecking the same bearer.
        let _ = timeout_at(deadline, changes.changed()).await;
    }
}
