use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::db::AuthToken;

/// JBots inventory is not a target list. Include only verified, active enrollments,
/// never online-only rows, delegated keys, pending bindings or cloud agents.
pub(crate) async fn management_devices(
    identity: &sqlx::SqlitePool,
    directory: &sqlx::SqlitePool,
    auth: &AuthToken,
    headers: &HeaderMap,
) -> Result<Response, StatusCode> {
    use crate::jbots::enrollment;

    if !auth.is_device_token() {
        return Err(StatusCode::FORBIDDEN);
    }
    #[derive(sqlx::FromRow)]
    struct Registered {
        #[sqlx(flatten)]
        device: crate::db::DeviceRow,
        enrollment_id: String,
        last_poll: Option<i64>,
        device_form_factor: Option<String>,
        client_version_code: Option<i64>,
    }
    let unavailable = |_| StatusCode::SERVICE_UNAVAILABLE;
    let mut rows = sqlx::query_as::<_, Registered>(
        "SELECT d.*, e.enrollment_id, e.last_poll, e.device_form_factor, e.client_version_code FROM devices d
         JOIN jbots_enrollments e USING(user_id,device_id)
         JOIN auth_tokens a ON a.user_id=d.user_id AND a.token=? AND a.device_id=?
         WHERE d.user_id=? AND a.expires_at>unixepoch()",
    )
    .bind(&auth.token)
    .bind(&auth.device_id)
    .bind(&auth.user_id)
    .fetch_all(directory)
    .await
    .map_err(unavailable)?;
    let active: std::collections::HashSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT d.id FROM devices d JOIN groups g ON g.id=d.group_id
         WHERE d.group_id=? AND g.enabled=1 AND d.refresh_expires_at>unixepoch()",
    )
    .bind(&auth.user_id)
    .fetch_all(identity)
    .await
    .map_err(unavailable)?
    .into_iter()
    .collect();
    rows.retain(|row| {
        active.contains(&row.enrollment_id)
            && row
                .device
                .device_kind
                .as_deref()
                .is_none_or(crate::db::is_valid_device_kind)
    });
    let caller = rows
        .iter_mut()
        .find(|row| row.device.device_id == auth.device_id)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let caller_protocol = caller.device.client_protocol_u32();
    // Inventory reads count as a directory poll, never as a permission change.
    let (factor, code, version) =
        enrollment::observe_management(directory, auth, &caller.enrollment_id, headers).await?;
    caller.device_form_factor = factor;
    caller.client_version_code = code;
    if version.is_some() {
        caller.device.client_version = version;
    }
    let statuses = enrollment::device_statuses(directory, &auth.user_id).await?;
    let mut devices = Vec::with_capacity(rows.len());
    for row in rows {
        let device = row.device;
        let host = crate::db::device_kind_is_host(device.device_kind.as_deref());
        let protocol = device.client_protocol_u32();
        let (online, allowed) = statuses.get(&device.device_id).copied().unwrap_or_default();
        let form_factor = enrollment::mobile_form_factor(
            device.device_kind.as_deref(),
            row.device_form_factor.as_deref(),
        );
        let mut entry = serde_json::json!({
            "device_id": device.device_id,
            "device_name": device.device_name.unwrap_or_default(),
            "device_alias": device.device_alias,
            "device_kind": device.device_kind,
            "device_model": device.device_model,
            "device_os": device.device_os,
            "device_os_version": device.device_os_version,
            "client_version": device.client_version,
            "client_protocol": protocol,
            "compatible": host && crate::db::client_builds_compatible(caller_protocol, protocol),
            "online": online.unwrap_or(false),
            "directory_online": online,
            "last_seen_at": row.last_poll.max(device.last_seen_at),
            "remote_control_allowed": if host { allowed } else { None },
        });
        if let Some(form_factor) = form_factor {
            entry["device_form_factor"] = serde_json::json!(form_factor);
        }
        if let Some(code) = row
            .client_version_code
            .filter(|_| device.device_kind.as_deref() == Some(crate::db::DEVICE_KIND_MOBILE))
        {
            entry["client_version_code"] = serde_json::json!(code.to_string());
        }
        devices.push(entry);
    }
    Ok((
        [
            ("x-jbots-device-directory", "1"),
            ("cache-control", "no-store"),
        ],
        Json(devices),
    )
        .into_response())
}
