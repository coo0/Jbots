//! NAS-only projection. Only the verified directory registration links an
//! enrollment to its machine. Host names and device IDs alone are not unique.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sqlx::SqliteConnection;
use std::{collections::HashMap, io::ErrorKind, path::Path};

pub(super) async fn devices(
    tx: &mut SqliteConnection,
    path: &Path,
) -> Result<HashMap<String, Value>> {
    let directory = std::path::absolute(path)?.with_file_name("directory.sqlite");
    match tokio::fs::symlink_metadata(&directory).await {
        Ok(metadata) => ensure!(metadata.is_file(), "Expected a regular directory database"),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(error.into()),
    }
    let mut uri = reqwest::Url::from_file_path(&directory)
        .ok()
        .context("Invalid JBots directory database path")?;
    uri.set_query(Some("mode=ro"));
    sqlx::query("ATTACH DATABASE ? AS directory")
        .bind(uri.as_str())
        .execute(&mut *tx)
        .await?;
    let mapped: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM directory.sqlite_schema WHERE type='table' AND name='jbots_enrollments')",
    )
    .fetch_one(&mut *tx)
    .await?;
    if !mapped {
        return Ok(HashMap::new());
    }

    // The identity database has a global primary key on the enrollment id.
    // Scope both joins by account before indexing the resulting rows by id.
    // Recent authenticated directory activity, not a live socket guarantee.
    // Neither a login nor the legacy online flag establishes a fresh poll.
    let has_control_reports: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM directory.sqlite_schema WHERE type='table' AND name='jbots_control_reports')",
    )
    .fetch_one(&mut *tx)
    .await?;
    let (permission, join) = if has_control_reports {
        (
            "CASE WHEN r.reported_at >= e.last_poll-?1 THEN r.allowed END",
            "LEFT JOIN directory.jbots_control_reports r ON r.user_id=e.user_id
                AND r.device_id=e.device_id AND r.enrollment_id=e.enrollment_id",
        )
    } else {
        ("NULL", "")
    };
    // The admin process can read the directory before the relay migrates it.
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('jbots_enrollments', 'directory')")
            .fetch_all(&mut *tx)
            .await?;
    let form_factor = if columns.iter().any(|name| name == "device_form_factor") {
        "e.device_form_factor"
    } else {
        "NULL"
    };
    let version_code = if columns.iter().any(|name| name == "client_version_code") {
        "e.client_version_code"
    } else {
        "NULL"
    };
    type Device = (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<bool>,
        Option<bool>,
        Option<String>,
        Option<String>,
        Option<i64>,
    );
    let sql = format!(
        "SELECT a.id, COALESCE(NULLIF(TRIM(d.device_alias), ''), NULLIF(TRIM(d.device_name), ''), a.name, a.id),
                NULLIF(TRIM(COALESCE(d.device_os, '') || ' ' || COALESCE(d.device_os_version, '')), ''),
                d.client_version,
                CASE WHEN d.last_seen_at IS NULL OR e.last_poll > d.last_seen_at
                     THEN e.last_poll ELSE d.last_seen_at END,
                e.last_poll BETWEEN unixepoch() - ?1 AND unixepoch(), {permission}, d.device_kind,
                {form_factor}, {version_code}
         FROM main.devices a
         JOIN directory.jbots_enrollments e ON e.user_id = a.group_id AND e.enrollment_id = a.id
         JOIN directory.devices d ON d.user_id = e.user_id AND d.device_id = e.device_id
         {join}
         WHERE a.refresh_expires_at > unixepoch()",
    );
    let rows = sqlx::query_as::<_, Device>(&sql)
        .bind(crate::jbots::enrollment::POLL_WINDOW_SECONDS)
        .fetch_all(&mut *tx)
        .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                name,
                os,
                version,
                last_seen,
                online,
                allowed,
                kind,
                form_factor,
                version_code,
            )| {
                let host = crate::db::device_kind_is_host(kind.as_deref());
                let mut device = json!({
                    "id": id, "name": name, "online": online, "deviceKind": kind,
                    "os": os, "version": version, "lastSeenAt": last_seen,
                    "remoteControlAllowed": if host { allowed } else { None },
                });
                if let Some(form_factor) = crate::jbots::enrollment::mobile_form_factor(
                    kind.as_deref(),
                    form_factor.as_deref(),
                ) {
                    device["device_form_factor"] = json!(form_factor);
                }
                if let Some(code) =
                    version_code.filter(|_| kind.as_deref() == Some(crate::db::DEVICE_KIND_MOBILE))
                {
                    device["versionCode"] = json!(code.to_string());
                }
                (id, device)
            },
        )
        .collect())
}

#[cfg(test)]
mod tests {
    use crate::{
        db::{self, AuthToken, DeviceRow, UserRow},
        jbots::{
            admin_create, enrollment, list_accounts, open_pool,
            store::{poll, start_with_key, AccessKeyStart, Poll},
        },
    };
    use serde_json::json;

    #[tokio::test]
    async fn nas_projection_follows_alias_only_for_verified_account_and_enrollment() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("identity.sqlite");
        let dir = temp.path().join("directory.sqlite");
        let identity = open_pool(&path).await.unwrap();
        let directory = db::connect(dir.to_str().unwrap()).await.unwrap();
        let mut ids = Vec::new();
        for alias in ["Office", "Home"] {
            let (group, key) = admin_create(&path, alias, false).await.unwrap();
            let AccessKeyStart::Started((id, secret, _)) =
                start_with_key(&identity, &key, "Original").await.unwrap()
            else {
                panic!("expected enrollment");
            };
            let Poll::Authorized(tokens) = poll(&identity, &id, &secret).await.unwrap() else {
                panic!("expected authorization");
            };
            UserRow::upsert_verified(&directory, &group, alias)
                .await
                .unwrap();
            DeviceRow::upsert(&directory, "same-id", &group, "Host", Some("desktop"), None)
                .await
                .unwrap();
            sqlx::query("UPDATE devices SET device_alias=?, device_os='Linux', device_os_version='6', client_version='2.0', last_seen_at=100, online=1 WHERE user_id=?")
                .bind(alias).bind(&group).execute(&directory).await.unwrap();
            // Existing records have no trusted mapping, even if the hostname matches.
            let list = list_accounts(&path, true).await.unwrap();
            let unlinked = &list["groups"][ids.len()]["devices"][0];
            assert_eq!(unlinked["name"], "Original");
            assert!(unlinked["online"].is_null());
            assert!(unlinked["os"].is_null());
            enrollment::initialize(&directory).await.unwrap();
            let (tx, verified) = enrollment::register(
                &identity,
                &directory,
                &tokens.access_token,
                &group,
                "same-id",
            )
            .await
            .unwrap();
            enrollment::associate(
                &directory,
                &group,
                "same-id",
                &verified,
                Some("2.0"),
                None,
                None,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            ids.push(id);
        }
        let list = list_accounts(&path, true).await.unwrap();
        for (index, alias) in ["Office", "Home"].iter().enumerate() {
            assert_eq!(
                list["groups"][index]["devices"][0],
                json!({
                    "id": ids[index], "name": alias, "online": null, "os": "Linux 6", "version": "2.0", "lastSeenAt": 100,
                    "deviceKind": "desktop", "remoteControlAllowed": null
                })
            );
        }
        let group = list["groups"][0]["id"].as_str().unwrap();
        let auth = AuthToken::create(&directory, group, "same-id")
            .await
            .unwrap();
        enrollment::observe(
            &identity,
            &directory,
            &auth,
            Some(true),
            &Default::default(),
        )
        .await
        .unwrap();
        let enabled = list_accounts(&path, true).await.unwrap();
        assert_eq!(
            enabled["groups"][0]["devices"][0]["remoteControlAllowed"],
            true
        );
        enrollment::observe(
            &identity,
            &directory,
            &auth,
            Some(false),
            &Default::default(),
        )
        .await
        .unwrap();
        enrollment::observe(&identity, &directory, &auth, None, &Default::default())
            .await
            .unwrap();
        let fresh = list_accounts(&path, true).await.unwrap();
        assert_eq!(fresh["groups"][0]["devices"][0]["online"], true);
        assert_eq!(
            fresh["groups"][0]["devices"][0]["remoteControlAllowed"],
            false
        );
        assert!(fresh["groups"][1]["devices"][0]["remoteControlAllowed"].is_null());
        assert!(
            fresh["groups"][0]["devices"][0]["lastSeenAt"]
                .as_i64()
                .unwrap()
                > 100
        );
        assert!(fresh["groups"][1]["devices"][0]["online"].is_null());
        sqlx::query("UPDATE jbots_enrollments SET last_poll=unixepoch()-160 WHERE user_id=?")
            .bind(group)
            .execute(&directory)
            .await
            .unwrap();
        let recent = list_accounts(&path, true).await.unwrap();
        assert_eq!(recent["groups"][0]["devices"][0]["online"], true);
        sqlx::query("UPDATE jbots_enrollments SET last_poll=90 WHERE user_id=?")
            .bind(group)
            .execute(&directory)
            .await
            .unwrap();
        sqlx::query("UPDATE devices SET device_alias=NULL WHERE device_alias='Home'")
            .execute(&directory)
            .await
            .unwrap();
        let changed = list_accounts(&path, true).await.unwrap();
        assert_eq!(changed["groups"][0]["devices"][0]["name"], "Office");
        assert_eq!(changed["groups"][0]["devices"][0]["online"], false);
        assert_eq!(changed["groups"][0]["devices"][0]["lastSeenAt"], 100);
        assert_eq!(changed["groups"][1]["devices"][0]["name"], "Host");
    }
}
