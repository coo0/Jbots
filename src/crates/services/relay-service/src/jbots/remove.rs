use super::{is_hex, open_pool, BindingError};
use anyhow::{ensure, Context, Result};
use std::{io::ErrorKind, path::Path};

/// Called by the authenticated management console. `path` is the identity DB;
/// NAS deployments keep the device directory next to it.
pub(crate) async fn delete_account(path: &Path, group: &str) -> Result<()> {
    ensure!(
        group
            .strip_prefix("jbots-")
            .is_some_and(|id| is_hex(id, 32)),
        BindingError::InvalidGroup
    );
    ensure!(
        tokio::fs::try_exists(path).await?,
        BindingError::InvalidGroup
    );
    let directory = std::path::absolute(path)?.with_file_name("directory.sqlite");
    let pool = open_pool(path).await?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let binding = sqlx::query("DELETE FROM main.nas_bindings WHERE group_id = ?")
        .bind(group)
        .execute(&mut *tx)
        .await?;
    ensure!(binding.rows_affected() == 1, BindingError::InvalidGroup);

    for statement in [
        "DELETE FROM main.tickets WHERE group_id = ?",
        "DELETE FROM main.devices WHERE group_id = ?",
    ] {
        sqlx::query(statement).bind(group).execute(&mut *tx).await?;
    }

    if attach_directory(&mut tx, &directory).await? {
        // Identity verification uses the group ID as the directory user ID.
        // Remove authorization rows explicitly: directory bearer auth reads
        // auth_tokens without consulting the JBots identity database.
        for statement in [
            "DELETE FROM directory.auth_tokens WHERE user_id = ?",
            "DELETE FROM directory.devices WHERE user_id = ?",
            "DELETE FROM directory.page_kv WHERE user_id = ?",
            "DELETE FROM directory.page_blobs WHERE user_id = ?",
            "DELETE FROM directory.page_versions WHERE user_id = ?",
            "DELETE FROM directory.pages WHERE user_id = ?",
            "DELETE FROM directory.users WHERE user_id = ?",
        ] {
            sqlx::query(statement).bind(group).execute(&mut *tx).await?;
        }
    }

    let removed = sqlx::query("DELETE FROM main.groups WHERE id = ?")
        .bind(group)
        .execute(&mut *tx)
        .await?;
    ensure!(removed.rows_affected() == 1, BindingError::InvalidGroup);

    // Normal SQL failures roll back both databases. The live directory uses
    // WAL, so SQLite does not guarantee cross-file atomicity on a host crash.
    crate::jbots_router::link::commit_revocation(tx, path, group, None).await
}

async fn attach_directory(tx: &mut sqlx::SqliteConnection, directory: &Path) -> Result<bool> {
    match tokio::fs::symlink_metadata(directory).await {
        Ok(metadata) => {
            ensure!(
                metadata.is_file(),
                "JBots directory database must be a regular file"
            );
            let mut uri = reqwest::Url::from_file_path(directory)
                .ok()
                .context("Invalid JBots directory database path")?;
            // Don't create a new directory database if the file disappeared.
            uri.set_query(Some("mode=rw"));
            sqlx::query("ATTACH DATABASE ? AS directory")
                .bind(uri.as_str())
                .execute(&mut *tx)
                .await
                .context("Attach JBots directory database")?;

            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => return Err(error).context("Inspect JBots directory database"),
    }
}

/// Only a verified enrollment mapping can select a directory device. Older
/// installations without a mapping must never match by name or group alone.
pub(super) async fn revoke_directory(
    tx: &mut sqlx::SqliteConnection,
    path: &Path,
    group: &str,
    enrollment: &str,
) -> Result<()> {
    let directory = std::path::absolute(path)?.with_file_name("directory.sqlite");
    if !attach_directory(tx, &directory).await? {
        return Ok(());
    }
    let mapped: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM directory.sqlite_schema WHERE type='table' AND name='jbots_enrollments')")
        .fetch_one(&mut *tx).await?;
    if mapped {
        // Cascades to auth_tokens, delegated keys and the enrollment mapping.
        let removed: Option<String> = sqlx::query_scalar("DELETE FROM directory.devices WHERE user_id=? AND device_id=(SELECT device_id FROM directory.jbots_enrollments WHERE user_id=? AND enrollment_id=?) RETURNING device_id")
            .bind(group).bind(group).bind(enrollment).fetch_optional(&mut *tx).await?;
        if let Some(device) = removed {
            sqlx::query("INSERT INTO main.nas_revoked_devices(group_id,device_id) VALUES(?,?) ON CONFLICT DO NOTHING")
                .bind(group).bind(device).execute(&mut *tx).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::{self, AuthToken, DeviceRow, UserRow},
        jbots::{
            create_group, save_binding,
            store::{binding_materials, poll, refresh, start, start_bound, AccessKeyStart, Poll},
            verified_group,
        },
    };
    use axum::http::StatusCode;
    use sqlx::SqlitePool;

    async fn bound_ticket(pool: &SqlitePool, group: &str, material: &[u8]) -> (String, String) {
        let AccessKeyStart::Started((id, secret, _)) =
            start_bound(pool, group, material, "Test device")
                .await
                .unwrap()
        else {
            panic!("expected approved enrollment ticket");
        };
        (id, secret)
    }

    async fn directory_records(pool: &SqlitePool, group: &str) -> (String, String) {
        UserRow::create(pool, group, group).await.unwrap();
        DeviceRow::upsert(pool, "shared-id", group, "Desk", None, None)
            .await
            .unwrap();
        let token = AuthToken::create(pool, group, "shared-id").await.unwrap();
        let delegated = AuthToken::create_keyed_delegated(pool, group, "shared-id", "test-key")
            .await
            .unwrap();
        for statement in [
            "INSERT INTO pages(user_id, slug, created_at, updated_at) VALUES (?, 'site', 1, 1)",
            "INSERT INTO page_versions(user_id, slug, version_id, created_at) VALUES (?, 'site', 'v1', 1)",
            "INSERT INTO page_kv(user_id, slug, key, value, updated_at) VALUES (?, 'site', 'k', 'v', 1)",
            "INSERT INTO page_blobs(user_id, slug, blob_id, created_at) VALUES (?, 'site', 'blob', 1)",
        ] {
            sqlx::query(statement).bind(group).execute(pool).await.unwrap();
        }
        (token.token, delegated.token)
    }

    #[tokio::test]
    async fn revokes_only_the_selected_accounts_tickets_tokens_and_directory_records() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("identity.sqlite");
        for password in ["test binding A", "test binding B"] {
            save_binding(&path, None, None, password.into())
                .await
                .unwrap();
        }
        let identity = open_pool(&path).await.unwrap();
        let bindings = binding_materials(&identity).await.unwrap();
        let (a, _, material_a) = &bindings[0];
        let (b, _, material_b) = &bindings[1];
        for group in [a, b] {
            sqlx::query(
                "INSERT INTO nas_secrets(group_id, nonce, ciphertext) VALUES (?, X'00', X'00')",
            )
            .bind(group)
            .execute(&identity)
            .await
            .unwrap();
        }
        let (id, secret) = bound_ticket(&identity, a, material_a).await;
        let Poll::Authorized(tokens) = poll(&identity, &id, &secret).await.unwrap() else {
            panic!("expected identity tokens");
        };
        let tokens = serde_json::to_value(tokens).unwrap();
        let access = tokens["accessToken"].as_str().unwrap();
        let refresh_token = tokens["refreshToken"].as_str().unwrap();
        assert_eq!(verified_group(&identity, access).await.unwrap(), a.as_str());
        let ticket_a = bound_ticket(&identity, a, material_a).await;
        let ticket_b = bound_ticket(&identity, b, material_b).await;
        let (unbound_id, unbound_secret, _) = start(&identity).await.unwrap().unwrap();

        let directory = db::connect(root.path().join("directory.sqlite").to_str().unwrap())
            .await
            .unwrap();
        let tokens_a = directory_records(&directory, a).await;
        let tokens_b = directory_records(&directory, b).await;
        assert!(AuthToken::find(&directory, &tokens_a.0)
            .await
            .unwrap()
            .is_some());

        delete_account(&path, a).await.unwrap();

        assert_eq!(
            verified_group(&identity, access).await,
            Err(StatusCode::UNAUTHORIZED)
        );
        assert!(refresh(&identity, refresh_token).await.unwrap().is_none());
        assert!(matches!(
            poll(&identity, &ticket_a.0, &ticket_a.1).await.unwrap(),
            Poll::Expired
        ));
        assert!(matches!(
            poll(&identity, &ticket_b.0, &ticket_b.1).await.unwrap(),
            Poll::Authorized(_)
        ));
        assert!(matches!(
            poll(&identity, &unbound_id, &unbound_secret).await.unwrap(),
            Poll::Pending
        ));
        assert!(matches!(
            start_bound(&identity, a, material_a, "Old exchange")
                .await
                .unwrap(),
            AccessKeyStart::InvalidKey
        ));
        assert_eq!(
            binding_materials(&identity).await.unwrap(),
            vec![bindings[1].clone()]
        );
        for table in ["nas_accounts", "nas_secrets"] {
            let groups: Vec<String> = sqlx::query_scalar(&format!("SELECT group_id FROM {table}"))
                .fetch_all(&identity)
                .await
                .unwrap();
            assert_eq!(groups.as_slice(), std::slice::from_ref(b), "{table}");
        }

        for token in [&tokens_a.0, &tokens_a.1] {
            assert!(AuthToken::find(&directory, token).await.unwrap().is_none());
        }
        for token in [&tokens_b.0, &tokens_b.1] {
            assert!(AuthToken::find(&directory, token).await.unwrap().is_some());
        }
        for table in [
            "users",
            "devices",
            "auth_tokens",
            "pages",
            "page_versions",
            "page_kv",
            "page_blobs",
        ] {
            let owners: Vec<String> =
                sqlx::query_scalar(&format!("SELECT DISTINCT user_id FROM {table}"))
                    .fetch_all(&directory)
                    .await
                    .unwrap();
            assert_eq!(owners.as_slice(), std::slice::from_ref(b), "{table}");
        }
        let delegated: Vec<String> = sqlx::query_scalar("SELECT token FROM delegated_device_keys")
            .fetch_all(&directory)
            .await
            .unwrap();
        assert_eq!(delegated, vec![tokens_b.1]);
    }

    #[tokio::test]
    async fn rolls_back_both_databases_if_the_final_group_delete_fails() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("identity.sqlite");
        save_binding(&path, None, None, "test binding".into())
            .await
            .unwrap();
        let identity = open_pool(&path).await.unwrap();
        let bindings = binding_materials(&identity).await.unwrap();
        let (group, _, material) = &bindings[0];
        let (ticket, secret) = bound_ticket(&identity, group, material).await;
        let directory = db::connect(root.path().join("directory.sqlite").to_str().unwrap())
            .await
            .unwrap();
        let (token, delegated) = directory_records(&directory, group).await;
        sqlx::query(
            "CREATE TRIGGER reject_delete BEFORE DELETE ON groups
                     BEGIN SELECT RAISE(ABORT, 'test group deletion rejected'); END",
        )
        .execute(&identity)
        .await
        .unwrap();

        let error = delete_account(&path, group).await.unwrap_err();
        assert!(error.to_string().contains("test group deletion rejected"));
        assert_eq!(binding_materials(&identity).await.unwrap(), bindings);
        assert!(AuthToken::find(&directory, &token).await.unwrap().is_some());
        assert!(AuthToken::find(&directory, &delegated)
            .await
            .unwrap()
            .is_some());
        assert!(matches!(
            poll(&identity, &ticket, &secret).await.unwrap(),
            Poll::Authorized(_)
        ));
    }

    #[tokio::test]
    async fn rejects_invalid_or_unbound_targets_and_allows_an_absent_directory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("identity.sqlite");
        let (unbound, _) = create_group(&path).await.unwrap();
        save_binding(&path, None, None, "test binding".into())
            .await
            .unwrap();
        let identity = open_pool(&path).await.unwrap();
        let bindings = binding_materials(&identity).await.unwrap();
        let bound = &bindings[0].0;

        delete_account(&path, bound).await.unwrap();
        for target in ["invalid", bound.as_str(), unbound.as_str()] {
            let error = delete_account(&path, target).await.unwrap_err();
            assert!(matches!(
                error.downcast_ref::<BindingError>(),
                Some(BindingError::InvalidGroup)
            ));
        }
        assert!(!root.path().join("directory.sqlite").exists());
        let remaining: Vec<String> = sqlx::query_scalar("SELECT id FROM groups")
            .fetch_all(&identity)
            .await
            .unwrap();
        assert_eq!(remaining, vec![unbound]);
    }
}
